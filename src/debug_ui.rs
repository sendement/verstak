//! The debugger in the window: the panel below, the places to stop at by
//! the line numbers, the values by the lines and under the pointer.

use super::*;
use crate::dap::{self, Ask as For, Break, Go, News, Run, Say, Stop, Var, Why};
use crate::icons::Ic;
use crate::proc::Step;
use crate::view::{AMBER, Dot, Note};

const ROW: f32 = 21.0;

/// What the window keeps for the panel.
#[derive(Default)]
pub struct Shown {
    /// Variables unfolded, by the way to them.
    open: HashSet<String>,
    /// The values as they're now shown, and as they were at the last stop.
    seen: HashMap<String, String>,
    old: HashMap<String, String>,
    /// A value being written over: the way to it, how it's called, the text.
    edit: Option<(String, String, String, bool)>,
    watch: String,
    line: String,
    past: Vec<String>,
    back: usize,
    /// A place's condition asked: where, and where on the screen.
    asked: Option<(PathBuf, usize, egui::Pos2, bool)>,
    /// The texts' states that the places are fitted to.
    revs: HashMap<u64, u64>,
}

/// What a row of a variable was asked for.
enum Hit {
    Fold(String, i64),
    Edit(String, String, String),
    Set(String, String),
    Watch(String),
    Forget(String),
    Quit,
}

impl App {
    pub(super) fn load_breaks(&mut self) {
        self.debug.breaks = load("breaks.json");
    }
    pub(super) fn save_breaks(&self) {
        save("breaks.json", &self.debug.breaks);
    }

    pub(super) fn stop_debugging(&mut self) {
        self.debug.over(Run::Site);
        self.debug.over(Run::Tests);
    }

    /// Whether the open text can be stopped in.
    pub(super) fn can_stop(&self) -> bool {
        self.ide.project.manage.is_some() && self.docs.get(self.active).is_some_and(|d| d.nb.is_none() && d.cmp.is_none() && d.path.is_some() && matches!(d.s.lang, Lang::Python | Lang::Html))
    }

    /// Each frame: what has come, where the places have gone.
    pub(super) fn debug_news(&mut self, ctx: &egui::Context) {
        let mut moved = false;
        for d in &mut self.docs {
            let all = std::mem::take(&mut d.b.shifts);
            let Some(v) = d.path.as_ref().and_then(|p| self.debug.breaks.get_mut(p)) else { continue };
            match self.debugged.revs.insert(d.id, d.b.rev) {
                None => dap::settle(v, &d.b),
                Some(r) if r != d.b.rev => {
                    dap::shift(v, &d.b, &all);
                    moved = true;
                }
                _ => {}
            }
        }
        if moved {
            self.debug.breaks.retain(|_, v| !v.is_empty());
        }
        for (run, on) in [(Run::Site, self.ide.running()), (Run::Tests, self.tests.running())] {
            if !on && self.debug.on(run) {
                // (It never began: why, is in what it has said.)
                if !self.debug.begun(run) && self.ide.tab == Some(ide::Tab::Debug) {
                    self.ide.tab = Some(if run == Run::Site { ide::Tab::Server } else { ide::Tab::Tests });
                }
                self.debug.over(run);
            }
        }
        for n in self.debug.poll(ctx) {
            match n {
                News::Stopped => {
                    self.debugged.old = std::mem::take(&mut self.debugged.seen);
                    self.debugged.edit = None;
                    self.ide.tab = Some(ide::Tab::Debug);
                    self.show_frame();
                    if !ctx.input(|i| i.focused) {
                        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
                    }
                    if let Some(Why::Error(name, said)) = self.debug.stop().map(|s| s.why.clone()) {
                        self.debug.say(Say::Wrong, if said.is_empty() { name } else { format!("{name}: {said}") });
                    }
                }
                News::Wrong(s) => self.say(s),
                News::Hover(key, at, s) => self.assist.valued(key, at, s),
                News::Idle => self.say(t("Сайт сейчас ничего не выполняет: останавливать нечего", "The site isn't doing anything now: there's nothing to pause")),
            }
        }
    }

    /// The chosen frame's line, in the text.
    fn show_frame(&mut self) {
        let Some(f) = self.debug.stop().and_then(Stop::frame).cloned() else { return };
        self.open(&f.path);
        if let Some(d) = self.docs.get_mut(self.active).filter(|d| d.path.as_ref() == Some(&f.path) && d.nb.is_none()) {
            d.with_text(true, |e| {
                let l = f.line.min(e.b.lines() - 1);
                e.b.set_caret(Caret::at(e.b.line_indent(l)));
            });
            self.refocus = true;
        }
    }

    /// The step under the debugger; what to do before it comes first.
    pub(super) fn debugged_step(&mut self, step: Step, python: &Path, run: Run, ctx: &egui::Context) -> Vec<Step> {
        let (at, mut steps) = dap::get(&assist::tools_dir(), python);
        let port = dap::port();
        steps.push(dap::under(step, &at, port));
        self.debug.start(run, port, ctx);
        steps
    }

    /// For the open text: its places, where it has stopped, what's said.
    pub(super) fn debug_marks(&self, tested: Vec<(usize, String)>) -> (Option<Vec<Dot>>, Option<(usize, bool)>, Vec<Note>) {
        let mut notes: Vec<Note> = tested.into_iter().map(|(line, text)| Note { line, text, bad: true }).collect();
        let Some(d) = self.docs.get(self.active).filter(|_| self.can_stop()) else { return (None, None, notes) };
        let p = d.path.as_ref().unwrap();
        let dots = self.debug.breaks.get(p).into_iter().flatten().map(|b| self.dot(b)).collect();
        let Some((s, f)) = self.debug.stop().and_then(|s| Some((s, s.frame()?))).filter(|(_, f)| f.path == *p && f.line < d.b.lines()) else { return (Some(dots), None, notes) };
        if let Why::Error(name, said) = &s.why
            && s.at == 0
        {
            notes.retain(|n| n.line != f.line);
            notes.push(Note { line: f.line, text: if said.is_empty() { name.clone() } else { format!("{name}: {said}") }, bad: true });
        }
        // The function's lines down to this one (a template's: all).
        let from = if d.s.lang == Lang::Python { d.s.scopes(d.b.rope.char_to_byte(d.b.line_indent(f.line))).last().map_or(0, |x| x.0) } else { 0 };
        let from = from.max(f.line.saturating_sub(300));
        let lines: Vec<(usize, String)> = (from..=f.line).map(|l| (l, d.b.slice(d.b.line_start(l)..d.b.line_end(l)))).collect();
        for (line, text) in dap::by_lines(&lines, f.line, s.locals()) {
            if !notes.iter().any(|n| n.line == line) {
                notes.push(Note { line, text, bad: false });
            }
        }
        (Some(dots), Some((f.line, s.at == 0)), notes)
    }

    fn dot(&self, b: &Break) -> Dot {
        let sure = b.sure != Some(false) || !self.debug.ready();
        let mut tip = if !b.on { t("Точка остановки выключена", "The breakpoint is off") } else if !sure { t("Здесь ещё не было кода для остановки", "No code to stop at has been met here yet") } else if b.say.is_empty() { t("Точка остановки", "Breakpoint") } else { t("Пишет в журнал, не останавливаясь", "Writes to the log without stopping") }.to_string();
        for (n, s) in [(t("Если", "If"), &b.cond), (t("Пишет", "Says"), &b.say)] {
            if !s.trim().is_empty() {
                tip += &format!("\n{n}: {}", s.trim());
            }
        }
        Dot { line: b.line, on: b.on, sure, cond: !b.cond.trim().is_empty(), says: !b.say.trim().is_empty(), tip }
    }

    /// By the line's number: put or taken away; with the right button, asked.
    pub(super) fn dot_hit(&mut self, line: usize, asked: bool, at: egui::Pos2) {
        let Some(p) = self.docs.get(self.active).and_then(|d| d.path.clone()).filter(|_| self.can_stop()) else { return };
        if asked {
            if !self.debug.breaks.get(&p).is_some_and(|v| v.iter().any(|b| b.line == line)) {
                self.toggle_break(&p, line);
            }
            self.debugged.asked = Some((p, line, at, true));
        } else {
            self.toggle_break(&p, line);
        }
    }

    fn toggle_break(&mut self, p: &Path, line: usize) {
        let Some(d) = self.docs.iter().find(|d| d.path.as_deref() == Some(p)) else { return };
        let text = d.b.slice(d.b.line_start(line)..d.b.line_end(line)).trim().to_string();
        self.debugged.revs.insert(d.id, d.b.rev);
        self.debug.toggle(p, line, text);
        self.save_breaks();
    }

    pub(super) fn debug_run(&mut self, cmd: Cmd, ctx: &egui::Context) {
        let here = self.docs.get(self.active).filter(|_| self.can_stop()).and_then(|d| Some((d.path.clone()?, d.b.line_of(d.b.caret().head))));
        match cmd {
            Cmd::Debug => self.start_server_as(true, ctx),
            Cmd::DebugTest => match self.test_at() {
                Some(a) => self.test_run_as(vec![a], true, ctx),
                None => self.say(t("Поставьте курсор в тест", "Put the caret into a test")),
            },
            Cmd::Break => match here {
                Some((p, l)) => self.toggle_break(&p, l),
                None => self.say(t("Останавливаться можно в файлах Python и в шаблонах проекта Django", "One can stop in a Django project's Python files and templates")),
            },
            Cmd::RunToHere => {
                if self.debug.stop().is_none() {
                    self.say(t("Отладчик сейчас нигде не остановлен", "The debugger isn't stopped anywhere now"));
                } else if let Some((p, l)) = here {
                    self.debug.go_to(&p, l);
                }
            }
            Cmd::Resume => self.debug.go(Go::On),
            Cmd::StepOver => self.debug.go(Go::Over),
            Cmd::StepInto => self.debug.go(Go::Into),
            Cmd::StepOut => self.debug.go(Go::Out),
            Cmd::Pause => self.debug.pause(),
            Cmd::Watch => {
                let e = self.picked().or_else(|| {
                    let b = self.docs.get(self.active)?.text();
                    let at = b.word_at(b.caret().head).start;
                    let l = b.line_of(at);
                    dap::whole_name(&b.slice(b.line_start(l)..b.line_end(l)), at - b.line_start(l))
                });
                if let Some(e) = e {
                    self.watch(e);
                }
            }
            _ => {}
        }
    }

    fn watch(&mut self, e: String) {
        let e = e.trim().to_string();
        if !e.is_empty() && !self.debug.watch.contains(&e) {
            self.debug.watch.push(e.clone());
            self.debug.eval(&e, For::Watch(e.clone()));
        }
        self.ide.tab = Some(ide::Tab::Debug);
    }

    /// The name under the pointer, when it's of what has stopped.
    pub(super) fn debug_hover(&mut self, key: u64, at: usize) {
        let Some(d) = self.docs.get(self.active) else { return };
        if self.debug.stop().and_then(Stop::frame).is_none_or(|f| Some(&f.path) != d.path.as_ref()) {
            return;
        }
        let l = d.b.line_of(at);
        if let Some(e) = dap::whole_name(&d.b.slice(d.b.line_start(l)..d.b.line_end(l)), at - d.b.line_start(l)) {
            self.debug.eval(&e, For::Hover(key, at));
        }
    }

    /// In the status line: where it has stopped.
    pub(super) fn debug_light(&mut self, ui: &mut Ui) {
        if !self.debug.active() {
            return;
        }
        let place = self.debug.stop().map(|s| s.frame().map_or(String::new(), |f| format!("{}:{}", f.path.file_name().unwrap_or_default().to_string_lossy(), f.line + 1)));
        let (text, col) = match &place {
            Some(p) => (format!("{} {p}", t("Остановлено:", "Stopped:")), AMBER),
            None => (t("Отладка", "Debugging").to_string(), c(self.scheme().weak)),
        };
        let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
        crate::icons::paint(ui, r, Ic::Bug, 13.0, col);
        ui.add_space(-4.0);
        if ui.add(egui::Label::new(RichText::new(text).color(col)).selectable(false).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.ide.tab = Some(ide::Tab::Debug);
            self.show_frame();
        }
        ui.separator();
    }

    /// The buttons over the panel.
    pub(super) fn debug_bar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let mut cmd = None;
        ui.separator();
        ui.spacing_mut().item_spacing.x = 2.0;
        let on = self.debug.active();
        if !on {
            if ui.add(look::tinted(Ic::Bug, Some(t("Отладить сайт", "Debug the site")), look::GREEN)).on_hover_text("F7").clicked() {
                cmd = Some(Cmd::Debug);
            }
        } else if let Some(run) = self.debug.stopped() {
            let all = [
                (Cmd::Resume, Ic::Resume, if run == Run::Site { t("Продолжить   F5", "Continue   F5") } else { t("Продолжить", "Continue") }),
                (Cmd::StepOver, Ic::Over, t("Следующая строка   F10", "Step over   F10")),
                (Cmd::StepInto, Ic::Into, t("Войти в функцию   F11", "Step into   F11")),
                (Cmd::StepOut, Ic::Out, t("Выйти из функции   Shift+F11", "Step out   Shift+F11")),
            ];
            for (k, ic, tip) in all {
                if look::icon(ui, ic, false, tip).clicked() {
                    cmd = Some(k);
                }
            }
        } else if self.debug.ready() {
            if look::icon(ui, Ic::Pause, false, t("Приостановить то, что выполняется", "Pause what's being done")).clicked() {
                cmd = Some(Cmd::Pause);
            }
        } else {
            ui.spinner();
        }
        if on {
            if look::icon(ui, Ic::Stop, false, t("Закончить отладку", "Stop debugging")).clicked() {
                if self.debug.on(Run::Site) {
                    self.stop_server();
                }
                if self.debug.on(Run::Tests) {
                    self.tests.halt();
                }
            }
            ui.add_space(6.0);
            let s = match self.debug.stop() {
                Some(s) => match &s.why {
                    Why::Error(n, said) => RichText::new(if said.is_empty() { n.clone() } else { format!("{n}: {said}") }).color(look::RED),
                    Why::Pause => RichText::new(t("Приостановлено", "Paused")).color(AMBER),
                    _ => RichText::new(t("Остановлено", "Stopped")).color(AMBER),
                },
                None if self.debug.ready() => RichText::new(t("Выполняется: остановится, когда дойдёт до точки", "Running: it'll stop when it comes to a breakpoint")).weak(),
                None => RichText::new(t("Запускается…", "Starting…")).weak(),
            };
            ui.add(egui::Label::new(s).truncate());
        }
        if let Some(k) = cmd {
            self.run(k, &ctx);
        }
    }

    pub(super) fn debug_ui(&mut self, ui: &mut Ui) {
        let all = ui.available_rect_before_wrap();
        let s = self.scheme();
        const GAP: f32 = 6.0;
        let w = all.width() - GAP * 2.0;
        let (a, b) = if self.debug.stop().is_some() { (w * 0.24, w * 0.42) } else { (w * 0.55, 0.0) };
        let mut x = all.left();
        for (k, wide) in [(0, a), (1, b), (2, w - a - b)] {
            if wide < 1.0 {
                continue;
            }
            let r = Rect::from_min_size(pos2(x, all.top()), vec2(wide, all.height()));
            x += wide + GAP;
            ui.painter().rect_filled(r, look::RADIUS, c(s.field));
            let mut own = ui.new_child(egui::UiBuilder::new().id_salt(("debug", k)).max_rect(r.shrink(6.0)).layout(Layout::top_down(Align::Min)));
            own.set_clip_rect(r.intersect(ui.clip_rect()));
            match k {
                0 => self.debug_places(&mut own),
                1 => self.debug_values(&mut own),
                _ => self.debug_console(&mut own),
            }
        }
        ui.advance_cursor_after_rect(all);
    }

    /// How it came here, and where to stop.
    fn debug_places(&mut self, ui: &mut Ui) {
        let s = self.scheme();
        let root = self.folder.clone().unwrap_or_default();
        let short = |p: &Path| p.strip_prefix(&root).unwrap_or(p).to_string_lossy().into_owned();
        let (mut frame, mut open, mut flip, mut gone, mut ask) = (None, None, None, None, None);
        egui::ScrollArea::vertical().id_salt("places").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if let Some(stop) = self.debug.stop() {
                for (i, f) in stop.frames.iter().enumerate() {
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &f.name));
                    if i == stop.at || resp.hovered() {
                        ui.painter().rect_filled(r, 4.0, mix(c(s.field), if i == stop.at { AMBER } else { c(s.text) }, if i == stop.at { 0.16 } else { 0.07 }));
                    }
                    let g = look::elided(ui, &f.name, FontId::monospace(12.5), c(s.text), r.width() - 12.0);
                    let x = r.left() + 6.0 + g.size().x + 8.0;
                    ui.painter().galley(pos2(r.left() + 6.0, r.center().y - g.size().y / 2.0), g, c(s.text));
                    let left = r.right() - x - 4.0;
                    if left > 30.0 {
                        let g = look::elided(ui, &format!("{}:{}", f.path.file_name().unwrap_or_default().to_string_lossy(), f.line + 1), FontId::proportional(12.0), c(s.weak), left);
                        ui.painter().galley(pos2(x, r.center().y - g.size().y / 2.0), g, c(s.weak));
                    }
                    if resp.on_hover_text(format!("{}:{}", short(&f.path), f.line + 1)).clicked() {
                        frame = Some(i);
                    }
                }
                if stop.frames.is_empty() {
                    ui.weak(t("Сейчас выполняется не код проекта.", "It isn't the project's code that's being run now."));
                }
                ui.add_space(8.0);
            }
            ui.horizontal(|ui| {
                ui.strong(t("Точки остановки", "Breakpoints"));
            });
            ui.add_space(3.0);
            let mut errors = self.debug.errors;
            if ui.checkbox(&mut errors, t("Останавливаться на ошибках", "Stop at errors")).on_hover_text(t("Когда ошибку не ловит ни одна функция проекта. Http404 и PermissionDenied не считаются.", "When none of the project's functions catches it. Http404 and PermissionDenied don't count.")).changed() {
                flip = Some((None, errors));
            }
            ui.checkbox(&mut self.debug.library, t("Заходить и в код библиотек", "Into the libraries' code too")).on_hover_text(t("Со следующего запуска отладки", "From the next start of debugging on"));
            ui.add_space(3.0);
            let mut any = false;
            for (p, b) in self.debug.breaks.iter().filter(|(p, _)| p.starts_with(&root)).flat_map(|(p, v)| v.iter().map(move |b| (p, b))) {
                any = true;
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                let name = format!("{}:{}", short(p), b.line + 1);
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
                let over = ui.rect_contains_pointer(r);
                if over {
                    ui.painter().rect_filled(r, 4.0, mix(c(s.field), c(s.text), 0.07));
                }
                let q = Rect::from_center_size(pos2(r.left() + 11.0, r.center().y), vec2(18.0, 18.0));
                self.dot(b).paint(ui.painter(), q.center(), 5.0);
                let on = ui.interact(q, resp.id.with("on"), Sense::click()).on_hover_text(if b.on { t("Выключить", "Turn off") } else { t("Включить", "Turn on") });
                if on.clicked() {
                    flip = Some((Some((p.clone(), b.line)), !b.on));
                }
                let mut right = r.right() - 4.0;
                if over {
                    let q = Rect::from_center_size(pos2(r.right() - 11.0, r.center().y), vec2(18.0, 18.0));
                    let x = ui.interact(q, resp.id.with("gone"), Sense::click()).on_hover_text(t("Убрать", "Take away"));
                    crate::icons::paint(ui, q, Ic::Clear, 13.0, if x.hovered() { c(s.text) } else { c(s.weak) });
                    if x.clicked() {
                        gone = Some((p.clone(), b.line));
                    }
                    right -= 20.0;
                }
                let x = r.left() + 24.0;
                let g = look::elided(ui, &name, FontId::proportional(13.0), if b.on { c(s.text) } else { c(s.weak) }, right - x);
                let next = x + g.size().x + 8.0;
                ui.painter().galley(pos2(x, r.center().y - g.size().y / 2.0), g, c(s.text));
                if right - next > 40.0 {
                    let more = if !b.cond.is_empty() { format!("{} {}", t("если", "if"), b.cond) } else if !b.say.is_empty() { format!("→ {}", b.say) } else { b.text.clone() };
                    let g = look::elided(ui, &more, FontId::monospace(11.5), c(s.weak), right - next);
                    ui.painter().galley(pos2(next, r.center().y - g.size().y / 2.0), g, c(s.weak));
                }
                if resp.clicked() {
                    open = Some((p.clone(), b.line));
                }
                if resp.secondary_clicked() {
                    ask = Some((p.clone(), b.line, r.left_bottom() + vec2(24.0, 0.0), true));
                }
            }
            if !any {
                ui.weak(t("Пока нет. Щёлкните слева от номера строки или нажмите F9.", "None yet. Click to the left of a line's number or press F9."));
            }
        });
        if let Some(i) = frame {
            self.debug.choose(i);
            self.show_frame();
        }
        match flip {
            Some((None, on)) => {
                self.debug.errors = on;
                self.debug.told_errors();
            }
            Some((Some((p, l)), on)) => {
                if let Some(b) = self.debug.breaks.get_mut(&p).and_then(|v| v.iter_mut().find(|b| b.line == l)) {
                    b.on = on;
                }
                self.debug.told(&p);
                self.save_breaks();
            }
            None => {}
        }
        if let Some((p, l)) = gone {
            self.debug.toggle(&p, l, String::new());
            self.save_breaks();
        }
        if let Some((p, l)) = open {
            self.open_at(&p, l, 0, 0);
        }
        if ask.is_some() {
            self.debugged.asked = ask;
        }
    }

    fn debug_values(&mut self, ui: &mut Ui) {
        let scheme = self.scheme();
        let mut hits: Vec<Hit> = Vec::new();
        let mut enter = false;
        egui::ScrollArea::vertical().id_salt("values").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let Some(stop) = self.debug.stop() else { return };
            let g = &mut self.debugged;
            let fun = stop.frame().map(|f| f.name.clone()).unwrap_or_default();
            for w in &self.debug.watch {
                let v = match stop.watched.get(w) {
                    Some(Ok(v)) => v.clone(),
                    Some(Err(e)) => Var { name: w.clone(), value: e.clone(), kind: "!".into(), eval: None, inner: 0 },
                    None => Var { name: w.clone(), value: "…".into(), kind: String::new(), eval: None, inner: 0 },
                };
                value(ui, scheme, g, stop, &fun, &format!("?{w}"), &v, 0, &mut hits);
            }
            let r = ui.add(egui::TextEdit::singleline(&mut g.watch).id(Id::new("debug-watch")).hint_text(t("следить: выражение, Enter", "watch: an expression, Enter")).desired_width(f32::INFINITY));
            enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if enter {
                r.request_focus();
            }
            ui.add_space(6.0);
            for (i, scope) in stop.scopes.iter().enumerate() {
                if i == 0 {
                    for v in stop.locals() {
                        value(ui, scheme, g, stop, &fun, &v.name, v, 0, &mut hits);
                    }
                    if stop.vars.contains_key(&scope.inner) && stop.locals().is_empty() {
                        ui.weak(t("Переменных здесь нет.", "There are no variables here."));
                    }
                    ui.add_space(4.0);
                } else {
                    let name = if scope.name == "Globals" { t("Глобальные", "Globals").into() } else { scope.name.clone() };
                    value(ui, scheme, g, stop, &fun, &format!("/{i}"), &Var { name, ..scope.clone() }, 0, &mut hits);
                }
            }
        });
        if enter {
            let e = std::mem::take(&mut self.debugged.watch);
            self.watch(e);
        }
        for h in hits {
            let g = &mut self.debugged;
            match h {
                Hit::Fold(way, inner) => {
                    if g.open.contains(&way) && inner == 0 { _ = g.open.remove(&way) } else {
                        g.open.insert(way);
                        self.debug.open(inner);
                    }
                }
                Hit::Edit(way, name, now) => g.edit = Some((way, name, now, true)),
                Hit::Set(name, text) => {
                    g.edit = None;
                    let l = format!("{name} = {}", text.trim());
                    self.debug.say(Say::Asked, l.clone());
                    self.debug.eval(&l, For::Set);
                }
                Hit::Quit => g.edit = None,
                Hit::Watch(e) => self.watch(e),
                Hit::Forget(e) => self.debug.watch.retain(|w| *w != e),
            }
        }
    }

    fn debug_console(&mut self, ui: &mut Ui) {
        let s = self.scheme();
        let on = self.debug.stop().is_some();
        let font = FontId::monospace(self.settings.font * 0.9);
        let high = ui.available_height() - 28.0;
        let row = ui.fonts_mut(|f| f.row_height(&font)) + 1.0;
        ui.allocate_ui(vec2(ui.available_width(), high.max(10.0)), |ui| {
            if self.debug.log.is_empty() {
                let v = if on { t("Любое выражение Python с переменными этого места: request.user, total * 2, Article.objects.count()", "Any Python with this place's variables: request.user, total * 2, Article.objects.count()") } else { t("Когда программа остановится, здесь можно выполнять Python с её переменными.", "Once the program has stopped, Python with its variables can be run here.") };
                ui.add(egui::Label::new(RichText::new(v).weak()).wrap());
                ui.allocate_space(ui.available_size());
                return;
            }
            egui::ScrollArea::both().id_salt("console").auto_shrink(false).stick_to_bottom(true).show_rows(ui, row, self.debug.log.len(), |ui, r| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (how, l) in &self.debug.log[r] {
                    let (text, col) = match how {
                        Say::Asked => (format!("› {l}"), c(s.weak)),
                        Say::Answer => (l.clone(), c(s.text)),
                        Say::Wrong => (l.clone(), look::RED),
                        Say::Line => (l.clone(), AMBER),
                    };
                    ui.add(egui::Label::new(RichText::new(text).font(font.clone()).color(col)).extend());
                }
            });
        });
        let g = &mut self.debugged;
        let id = Id::new("debug-line");
        if ui.memory(|m| m.has_focus(id)) && !g.past.is_empty() {
            let (up, down) = ui.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::ArrowUp), i.consume_key(Modifiers::NONE, Key::ArrowDown)));
            let was = g.back;
            g.back = (g.back + up as usize).min(g.past.len()).saturating_sub(down as usize);
            if was != g.back {
                g.line = g.back.checked_sub(1).map_or(String::new(), |k| g.past[g.past.len() - 1 - k].clone());
            }
        }
        let r = ui.add_enabled(on, egui::TextEdit::singleline(&mut g.line).id(id).font(font).hint_text(if on { t("Python, Enter", "Python, Enter") } else { "" }).desired_width(f32::INFINITY));
        if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            r.request_focus();
            let l = std::mem::take(&mut g.line);
            if !l.trim().is_empty() {
                g.back = 0;
                g.past.retain(|p| *p != l);
                g.past.push(l.clone());
                self.debug.say(Say::Asked, l.clone());
                self.debug.eval(&l, For::Console);
            }
        }
    }

    /// A place's own condition.
    pub(super) fn break_ui(&mut self, ctx: &egui::Context) {
        let Some((p, line, at, fresh)) = self.debugged.asked.take() else { return };
        let Some(b) = self.debug.breaks.get_mut(&p).and_then(|v| v.iter_mut().find(|b| b.line == line)) else { return };
        let was = b.clone();
        let (mut close, mut gone) = (false, false);
        let area = egui::Area::new("break".into()).order(egui::Order::Foreground).fixed_pos(at).constrain(true).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(380.0);
                ui.horizontal(|ui| {
                    ui.checkbox(&mut b.on, t("Включена", "On"));
                    ui.weak(format!("{}:{}", p.file_name().unwrap_or_default().to_string_lossy(), line + 1));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| gone = ui.button(t("Убрать", "Take away")).clicked());
                });
                ui.add_space(4.0);
                ui.label(t("Останавливаться, только если", "Stop only if"));
                let r = ui.add(egui::TextEdit::singleline(&mut b.cond).id(Id::new("break-cond")).font(FontId::monospace(13.0)).hint_text("total > 100").desired_width(f32::INFINITY));
                if fresh {
                    r.request_focus();
                }
                ui.add_space(4.0);
                ui.label(t("Не останавливаться, а писать в журнал", "Don't stop, write to the log"));
                let m = ui.add(egui::TextEdit::singleline(&mut b.say).id(Id::new("break-say")).font(FontId::monospace(13.0)).hint_text("total = {total}").desired_width(f32::INFINITY));
                close = (r.lost_focus() || m.lost_focus()) && ui.input(|i| i.key_pressed(Key::Enter));
            });
        });
        close |= ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        close |= !fresh && ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|q| !area.response.rect.contains(q)));
        let changed = *b != was;
        if gone {
            self.debug.toggle(&p, line, String::new());
        }
        if gone || close {
            self.debug.told(&p);
            self.save_breaks();
            self.refocus = true;
        } else {
            self.debugged.asked = Some((p, line, at, false));
        }
        if changed {
            ctx.request_repaint();
        }
    }
}

/// A variable's row, and what's in it when it's unfolded.
#[allow(clippy::too_many_arguments)]
fn value(ui: &mut Ui, s: &Scheme, g: &mut Shown, stop: &Stop, fun: &str, way: &str, v: &Var, deep: usize, hits: &mut Vec<Hit>) {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    let open = v.inner != 0 && g.open.contains(way);
    let key = format!("{fun}\n{way}");
    let new = g.old.get(&key).is_some_and(|o| *o != v.value) && v.value != "…";
    if ui.is_rect_visible(r) {
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{} = {}", v.name, v.value)));
        if resp.hovered() || resp.context_menu_opened() {
            ui.painter().rect_filled(r, 4.0, mix(c(s.field), c(s.text), 0.07));
        }
        let mut x = r.left() + 2.0 + deep as f32 * 13.0;
        if v.inner != 0 {
            look::chevron(ui.painter(), pos2(x + 5.0, r.center().y), 8.0, if open { 1.0 } else { 0.0 }, c(s.weak));
        }
        x += 14.0;
        let font = FontId::monospace(12.5);
        let g1 = look::elided(ui, &v.name, font.clone(), c(s.accent), (r.width() * 0.5).max(40.0));
        let wide = g1.size().x;
        ui.painter().galley(pos2(x, r.center().y - g1.size().y / 2.0), g1, c(s.accent));
        x += wide + 6.0;
        if let Some((w, name, text, fresh)) = &mut g.edit
            && w == way
        {
            let q = Rect::from_min_max(pos2(x, r.top() + 1.0), pos2(r.right() - 2.0, r.bottom() - 1.0));
            let e = ui.put(q, egui::TextEdit::singleline(text).id(Id::new("debug-edit")).font(font).margin(egui::Margin::symmetric(4, 1)));
            if std::mem::take(fresh) {
                e.request_focus();
                select_all(ui, e.id, text);
            } else if e.lost_focus() {
                hits.push(if ui.input(|i| i.key_pressed(Key::Enter)) && !text.trim().is_empty() { Hit::Set(name.clone(), text.clone()) } else { Hit::Quit });
            }
            return;
        }
        if !v.value.is_empty() {
            let col = if v.kind == "!" { look::RED } else if new { AMBER } else { c(s.text) };
            let one = v.value.replace('\n', " ");
            let g2 = look::elided(ui, &format!("= {}", one.chars().take(400).collect::<String>()), font, col, r.right() - x - 4.0);
            x += g2.size().x + 8.0;
            ui.painter().galley(pos2(x - g2.size().x - 8.0, r.center().y - g2.size().y / 2.0), g2, col);
        }
        if r.right() - x > 50.0 && v.kind.len() > 1 {
            let g3 = look::elided(ui, &v.kind, FontId::proportional(11.0), c(s.weak), r.right() - x - 4.0);
            ui.painter().galley(pos2(x, r.center().y - g3.size().y / 2.0), g3, c(s.weak));
        }
    }
    g.seen.insert(key, v.value.clone());
    if resp.double_clicked() && let Some(e) = &v.eval {
        hits.push(Hit::Edit(way.into(), e.clone(), v.value.clone()));
    } else if resp.clicked() && v.inner != 0 {
        hits.push(Hit::Fold(way.into(), if open { 0 } else { v.inner }));
    }
    let watched = way.strip_prefix('?').filter(|_| deep == 0);
    resp.context_menu(|ui| {
        ui.set_min_width(200.0);
        if let Some(e) = &v.eval {
            if ui.button(t("Изменить значение…", "Change the value…")).clicked() {
                hits.push(Hit::Edit(way.into(), e.clone(), v.value.clone()));
            }
            if watched.is_none() && ui.button(t("Следить", "Watch")).clicked() {
                hits.push(Hit::Watch(e.clone()));
            }
        }
        if let Some(w) = watched && ui.button(t("Больше не следить", "Don't watch any more")).clicked() {
            hits.push(Hit::Forget(w.into()));
        }
        if ui.button(t("Скопировать значение", "Copy the value")).clicked() {
            ui.ctx().copy_text(v.value.clone());
        }
    });
    if v.value.chars().count() > 30 {
        resp.on_hover_text(v.value.chars().take(1500).collect::<String>());
    }
    if open {
        match stop.vars.get(&v.inner) {
            Some(all) => {
                for x in all {
                    value(ui, s, g, stop, fun, &format!("{way}\n{}", x.name), x, deep + 1, hits);
                }
            }
            // (Unfolded at the last stop too: asked anew.)
            None => hits.push(Hit::Fold(way.into(), v.inner)),
        }
    }
}
