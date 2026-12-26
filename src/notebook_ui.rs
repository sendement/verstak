//! A notebook on the sheet: its cells, their outputs, what runs them.

use super::*;
use crate::icons::{self, Ic};
use crate::notebook::{Cell, Kernel, Kind, Shown, State, Table, places};

enum Op {
    Run(usize),
    Stop,
    Add(usize, Kind),
    Delete(usize),
    Shift(usize, usize),
    Turn(usize, Kind),
    Fold(usize),
    Focus(usize),
    Open(PathBuf, usize),
    Chosen(usize, crate::menu::Chosen),
}

/// An output taller than this scrolls.
const TALL: f32 = 380.0;

impl App {
    pub(super) fn new_notebook(&mut self) {
        self.blank();
        let n = Notebook::new(&mut self.next);
        self.docs[self.active].nb = Some(n);
    }

    pub(super) fn notebook_news(&mut self) {
        for d in &mut self.docs {
            if let Some(n) = &mut d.nb {
                n.news();
            }
        }
    }

    /// Its Python started if it isn't yet; whether it's there.
    fn kernel(&mut self, i: usize, ctx: &egui::Context) -> bool {
        if self.docs[i].nb.as_ref().is_none_or(|n| n.kernel.is_some()) {
            return true;
        }
        let Some(py) = self.ide.project.python.clone().or_else(|| crate::proc::find("python3")).or_else(|| crate::proc::find("python")) else {
            self.say(t("Python не найден", "Python isn't found"));
            return false;
        };
        let beside = self.docs[i].path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf);
        let dir = self.ide.project.manage.clone().or(beside).or(self.folder.clone()).or_else(dirs::home_dir).unwrap_or_default();
        match Kernel::start(&py, &dir, ctx) {
            Ok(k) => {
                if let Some(n) = &mut self.docs[i].nb {
                    n.kernel = Some(k);
                }
                true
            }
            Err(e) => {
                self.say(format!("{}: {e}", py.display()));
                false
            }
        }
    }

    fn run_cells(&mut self, ctx: &egui::Context, cells: impl IntoIterator<Item = usize>) {
        if self.kernel(self.active, ctx)
            && let Some(n) = &mut self.docs[self.active].nb
        {
            n.run(cells);
        }
    }

    /// The chosen cell run (a text one: shown); then, `on`, to the next.
    pub(super) fn run_cell(&mut self, ctx: &egui::Context, on: bool) {
        let Some(n) = self.docs.get_mut(self.active).and_then(|d| d.nb.as_mut()) else { return };
        let i = n.focus;
        let code = n.cell().kind == Kind::Code;
        if !code {
            n.cell_mut().md_edit = false;
        }
        if on {
            if i + 1 == n.cells.len() {
                n.insert(i + 1, Kind::Code, &mut self.next);
            } else {
                n.focus = i + 1;
            }
            n.reveal = true;
        }
        self.refocus = code || on;
        if code {
            self.run_cells(ctx, [i]);
        }
    }

    pub(super) fn notebook_ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let s = self.scheme();
        let accent = c(self.spaces[self.space].color);
        let font = self.settings.font;
        let refocus = std::mem::take(&mut self.refocus);
        self.notebook_bar(ui);
        let doc = self.docs[self.active].id;
        let Some(n) = &mut self.docs[self.active].nb else { return };
        // Up from a cell's first line, down from its last: to the next one.
        let had = n.cell().text_id();
        if ctx.memory(|m| m.has_focus(had)) {
            let b = n.cell().b.place();
            let up = b.0 == 0 && n.focus > 0;
            let down = b.0 + 1 == b.1 && n.focus + 1 < n.cells.len();
            let to = ctx.input_mut(|i| {
                if b.2 && up && i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                    Some(n.focus - 1)
                } else if b.2 && down && i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                    Some(n.focus + 1)
                } else {
                    None
                }
            });
            if let Some(i) = to {
                n.focus = i;
                n.reveal = true;
                let c = n.cell_mut();
                if b.0 == 0 && c.kind != Kind::Text {
                    let end = c.b.len();
                    c.b.set_caret(Caret::at(end));
                }
                ctx.memory_mut(|m| m.request_focus(n.cell().text_id()));
            }
        }
        if refocus {
            ctx.memory_mut(|m| m.request_focus(n.cell().text_id()));
        }
        let reveal = std::mem::take(&mut n.reveal);
        let mut ops = Vec::new();
        let count = n.cells.len();
        let focus = n.focus;
        let lift = Id::new(("nb-lift", doc));
        let lifted: Option<u64> = ctx.data(|d| d.get_temp(lift));
        let next = &mut self.next;
        let known = self.assist.knows(crate::syntax::Lang::Python);
        egui::ScrollArea::vertical().id_salt(("notebook", doc)).auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 7.0;
            let mut tops = Vec::new();
            for (i, cell) in n.cells.iter_mut().enumerate() {
                let top = ui.cursor().top();
                let guess = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), cell.high));
                // (Out of sight: only its place. Not the one typed in, which
                // would lose the focus.)
                if cell.high > 0.0 && i != focus && cell.shown.is_some() && !ui.clip_rect().expand(200.0).intersects(guess) {
                    ui.allocate_space(guess.size());
                    tops.push((top, guess.bottom()));
                    continue;
                }
                let on = i == focus;
                let edge = if on { accent } else { ui.visuals().widgets.noninteractive.bg_stroke.color };
                let r = egui::Frame::NONE.corner_radius(look::RADIUS).inner_margin(egui::Margin::symmetric(8, 6)).stroke(Stroke::new(1.0, edge)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.push_id(cell.key, |ui| {
                        ui.spacing_mut().item_spacing.y = 5.0;
                        let grip = head(ui, cell, i, count, s, &mut ops);
                        if grip.drag_started() {
                            ctx.data_mut(|d| d.insert_temp(lift, cell.key));
                        }
                        body(ui, cell, i, s, font, next, known, &mut ops);
                    });
                });
                cell.high = r.response.rect.height();
                if on && reveal && !ui.clip_rect().contains_rect(r.response.rect) && !cell.view.reveal {
                    ui.scroll_to_rect(r.response.rect.with_max_y(r.response.rect.bottom().min(r.response.rect.top() + ui.clip_rect().height() * 0.8)), None);
                }
                tops.push((top, r.response.rect.bottom()));
            }
            // The wheel turned while picking in a cell, or the pointer held past
            // the edge.
            if let Some(d) = ctx.data_mut(|m| m.remove_temp::<f32>(crate::view::outer_wheel())) {
                ui.scroll_with_delta_animation(vec2(0.0, d), egui::style::ScrollAnimation::none());
            }
            // A cell carried by its grip: a line where it would go.
            if let Some(from) = lifted.and_then(|k| n.cells.iter().position(|c| c.key == k)) {
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                if let Some(q) = ctx.pointer_interact_pos() {
                    let to = tops.iter().position(|(a, b)| q.y < (a + b) / 2.0).unwrap_or(count);
                    let y = tops.get(to).map_or_else(|| tops[count - 1].1 + 3.0, |t| t.0 - 3.0);
                    if to != from && to != from + 1 {
                        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(3.0, accent));
                    }
                    let view = ui.clip_rect();
                    let pull = if q.y < view.top() + 30.0 { 8.0 } else if q.y > view.bottom() - 30.0 { -8.0 } else { 0.0 };
                    if pull != 0.0 {
                        ui.scroll_with_delta(vec2(0.0, pull));
                        ctx.request_repaint();
                    }
                    if ctx.input(|i| i.pointer.any_released()) {
                        ops.push(Op::Shift(from, to));
                    }
                }
                if !ctx.input(|i| i.pointer.any_down()) {
                    ctx.data_mut(|d| d.remove::<u64>(lift));
                }
            }
            ui.horizontal(|ui| {
                for (name, kind) in [(t("+ Код", "+ Code"), Kind::Code), (t("+ Текст", "+ Text"), Kind::Text)] {
                    if ui.button(name).clicked() {
                        ops.push(Op::Add(count, kind));
                    }
                }
            });
            // (Room to scroll the last cell up.)
            ui.add_space(ui.clip_rect().height() * 0.3);
        });
        if ctx.input(|i| i.pointer.any_pressed())
            && let Some(id) = ctx.memory(|m| m.focused())
            && let Some(i) = n.cells.iter().position(|c| c.text_id() == id)
        {
            n.focus = i;
        }
        for op in ops {
            let Some(n) = &mut self.docs[self.active].nb else { return };
            match op {
                Op::Run(i) => {
                    n.focus = i;
                    self.run_cells(&ctx, [i]);
                }
                Op::Stop => n.stop(),
                Op::Add(at, k) => {
                    n.insert(at, k, &mut self.next);
                    self.refocus = true;
                }
                Op::Delete(i) => n.delete(i, &mut self.next),
                Op::Shift(a, b) => n.shift(a, b),
                Op::Turn(i, k) => {
                    n.turn(i, k);
                    n.focus = i;
                    self.refocus = true;
                }
                Op::Fold(i) => n.fold(i),
                Op::Focus(i) => {
                    n.focus = i;
                    self.refocus = true;
                }
                Op::Chosen(i, w) => {
                    n.focus = i;
                    self.chosen(Some(w), &ctx);
                }
                Op::Open(p, l) => self.open_at(&p, l.saturating_sub(1), 0, 0),
            }
        }
    }

    /// What's done to the notebook as a whole, and how its Python is.
    fn notebook_bar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let Some(n) = &self.docs[self.active].nb else { return };
        let busy = n.busy();
        let narrow = ui.available_width() < 900.0;
        let back = n.can_bring_back();
        let mut hit = None;
        let mut error = false;
        ui.horizontal(|ui| {
            let all = [
                (Ic::Run, t("Выполнить", "Run"), look::GREEN, t("Блок с курсором   Ctrl+Enter; Shift+Enter — и к следующему", "The cell with the caret   Ctrl+Enter; Shift+Enter: and on to the next"), true),
                (Ic::RunAll, t("Все", "All"), look::GREEN, t("Все блоки по порядку, до первой ошибки", "Every cell in order, up to the first error"), true),
                (Ic::Stop, t("Стоп", "Stop"), look::RED, t("Прервать; ещё раз — завершить Python", "Break off; once more: end Python"), busy),
                (Ic::Restart, t("Заново", "Restart"), look::ORANGE, t("Начать Python заново: переменные пропадут, изменённые модели прочтутся", "Start Python anew: the variables go, changed models are read"), n.kernel.is_some()),
                (Ic::Clear, t("Убрать вывод", "Clear"), look::GRAY, t("Убрать вывод всех блоков", "Clear every cell's output"), true),
                (Ic::Undo, t("Вернуть блок", "Bring back"), look::BLUE, t("Вернуть удалённый блок", "Bring a deleted cell back"), back),
            ];
            hit = look::buttons(ui, &all[..if back { 6 } else { 5 }], narrow);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| match &n.kernel {
                None => _ = ui.weak(t("Python не запущен", "Python isn't running")),
                Some(k) => match &k.about {
                    None => {
                        ui.weak(t("Python запускается…", "Python is starting…"));
                        ui.spinner();
                    }
                    Some(a) => {
                        let mut text = format!("Python {}", a.python);
                        if let Some(d) = &a.django {
                            text += &format!(" · Django {d} · {}: {}", t("моделей", "models"), a.models.len());
                        }
                        error = a.error.is_some();
                        let r = ui.add(egui::Label::new(RichText::new(text).weak()).truncate());
                        if !a.models.is_empty() {
                            r.on_hover_text(format!("{}: {}", t("Уже доступны", "Ready to use"), a.models.join(", ")));
                        }
                        ui.colored_label(if busy { look::BLUE } else { look::GREEN }, "●");
                    }
                },
            });
        });
        if error && let Some(e) = n.kernel.as_ref().and_then(|k| k.about.as_ref()?.error.as_ref()) {
            egui::CollapsingHeader::new(RichText::new(t("Проект не загрузился: Python без моделей", "The project hasn't loaded: Python without its models")).color(ide::RED)).default_open(true).show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| ui.monospace(e));
            });
        }
        let cells = n.cells.len();
        let focus = n.focus;
        match hit {
            Some(0) => self.run_cells(&ctx, [focus]),
            Some(1) => self.run_cells(&ctx, 0..cells),
            Some(k) => {
                let Some(n) = &mut self.docs[self.active].nb else { return };
                match k {
                    2 => n.stop(),
                    3 => {
                        n.restart();
                        self.kernel(self.active, &ctx);
                    }
                    4 => n.clear(),
                    _ => n.bring_back(),
                }
            }
            None => {}
        }
        ui.add_space(3.0);
    }
}

/// A cell's top line; its grip.
fn head(ui: &mut Ui, cell: &mut Cell, i: usize, count: usize, s: &Scheme, ops: &mut Vec<Op>) -> egui::Response {
    let ctx = ui.ctx().clone();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let (r, grip) = ui.allocate_exact_size(vec2(14.0, 24.0), Sense::drag());
        icons::paint(ui, r, Ic::Grip, 15.0, c(if grip.hovered() || grip.dragged() { s.text } else { s.weak }));
        let grip = grip.on_hover_cursor(egui::CursorIcon::Grab).on_hover_text(t("Тянуть — переставить блок", "Drag: move the cell"));
        let folded = cell.folded();
        let (r, fold) = ui.allocate_exact_size(vec2(18.0, 24.0), Sense::click());
        fold.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, t("Свернуть блок", "Fold the cell")));
        look::chevron(ui.painter(), r.center(), 10.0, if folded { 0.0 } else { 1.0 }, c(if fold.hovered() { s.text } else { s.weak }));
        if fold.on_hover_text(if folded { t("Развернуть блок", "Unfold the cell") } else { t("Свернуть блок", "Fold the cell") }).clicked() {
            ops.push(Op::Fold(i));
        }
        let running = matches!(cell.state, State::Runs(_));
        if cell.kind == Kind::Code {
            let n = cell.count.map_or(" ".into(), |n| n.to_string());
            ui.label(RichText::new(format!("[{n}]")).weak().monospace().small());
            if running {
                if ui.add(look::tinted(Ic::Stop, None, look::RED)).on_hover_text(t("Прервать", "Break off")).clicked() {
                    ops.push(Op::Stop);
                }
            } else {
                let r = ui.add_enabled(cell.state != State::Waits, look::tinted(Ic::Run, None, look::GREEN));
                r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{} {}", t("Выполнить блок", "Run cell"), i + 1)));
                if r.on_hover_text(t("Выполнить блок   Ctrl+Enter", "Run the cell   Ctrl+Enter")).clicked() {
                    ops.push(Op::Run(i));
                }
            }
        }
        for (kind, name) in [(Kind::Code, "Python"), (Kind::Text, "Markdown")] {
            if ui.selectable_label(cell.kind == kind, name).clicked() && cell.kind != kind && !running && cell.state != State::Waits {
                ops.push(Op::Turn(i, kind));
            }
        }
        if cell.kind == Kind::Text {
            let edit = cell.md_edit;
            let r = ui.selectable_label(edit, t("Правка", "Edit")).on_hover_text(t("Писать или смотреть (двойной щелчок по тексту; Ctrl+Enter — готово)", "Write or look (double-click the text; Ctrl+Enter: done)"));
            if r.clicked() {
                cell.md_edit = !edit;
                ops.push(Op::Focus(i));
            }
        }
        match cell.state {
            State::Runs(since) => {
                ui.spinner();
                ui.label(RichText::new(took(since.elapsed().as_secs_f32() * 1000.0)).small().color(look::BLUE));
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            State::Waits => _ = ui.label(RichText::new(t("в очереди", "waiting")).small().weak()),
            State::Done { ok, ms } => _ = ui.label(RichText::new(took(ms)).small().color(if ok { look::GREEN } else { look::RED })),
            State::Idle => {}
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let button = |ui: &mut Ui, ic: Ic, on: bool, tip: &str| {
                let (r, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), if on { Sense::click() } else { Sense::hover() });
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, on, tip));
                if on && resp.hovered() {
                    ui.painter().rect_filled(r, look::RADIUS, c(s.surface));
                }
                let col = c(if on && resp.hovered() { s.text } else { s.weak });
                icons::paint(ui, r, ic, 15.0, if on { col } else { col.gamma_multiply(0.4) });
                resp.on_hover_text(tip)
            };
            if button(ui, Ic::Trash, true, t("Удалить блок", "Delete the cell")).clicked() {
                ops.push(Op::Delete(i));
            }
            if button(ui, Ic::Down, i + 1 < count, t("Ниже", "Down")).clicked() {
                ops.push(Op::Shift(i, i + 2));
            }
            if button(ui, Ic::Up, i > 0, t("Выше", "Up")).clicked() {
                ops.push(Op::Shift(i, i - 1));
            }
            if button(ui, Ic::Copy, true, t("Скопировать текст блока", "Copy the cell's text")).clicked() {
                ctx.copy_text(cell.text());
            }
            let r = button(ui, Ic::Plus, true, t("Добавить блок", "Add a cell"));
            egui::Popup::menu(&r).show(|ui| {
                for (name, at, kind) in [
                    (t("Код ниже", "Code below"), i + 1, Kind::Code),
                    (t("Текст ниже", "Text below"), i + 1, Kind::Text),
                    (t("Код выше", "Code above"), i, Kind::Code),
                    (t("Текст выше", "Text above"), i, Kind::Text),
                ] {
                    if ui.button(name).clicked() {
                        ops.push(Op::Add(at, kind));
                    }
                }
            });
        });
        grip
    })
    .inner
}

fn took(ms: f32) -> String {
    match ms {
        m if m < 10.0 => format!("{m:.1} {}", t("мс", "ms")),
        m if m < 1000.0 => format!("{m:.0} {}", t("мс", "ms")),
        m if m < 60_000.0 => format!("{:.1} {}", m / 1000.0, t("с", "s")),
        m => format!("{}:{:02}", m as u64 / 60_000, m as u64 / 1000 % 60),
    }
}

/// (Django times queries by whole milliseconds.)
fn quick(ms: f64) -> String {
    if ms < 1.0 { t("< 1 мс", "< 1 ms").into() } else { took(ms as f32) }
}

#[allow(clippy::too_many_arguments)]
fn body(ui: &mut Ui, cell: &mut Cell, i: usize, s: &'static Scheme, font: f32, next: &mut u64, known: bool, ops: &mut Vec<Op>) {
    let ctx = ui.ctx().clone();
    let text_id = cell.text_id();
    if cell.folded() && !cell.view.reveal {
        let text = cell.text();
        let first = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("…");
        let more = text.trim().lines().count().saturating_sub(1);
        let line = if more > 0 { format!("{first}   ⋯ {more}") } else { first.into() };
        if ui.add(egui::Label::new(RichText::new(line).monospace().weak()).truncate().sense(Sense::click())).clicked() {
            ops.push(Op::Fold(i));
        }
    } else if cell.kind == Kind::Text && !cell.md_edit && !(cell.b.len() == 0 && ctx.memory(|m| m.has_focus(text_id))) {
        let r = ui.scope(|ui| crate::markdown::markdown(ui, &cell.text())).response;
        let r = ui.interact(r.rect.with_max_x(ui.max_rect().right()), text_id, Sense::click());
        if r.double_clicked() || r.has_focus() && ctx.input(|i| i.key_pressed(Key::Enter) && i.modifiers.is_none()) {
            cell.md_edit = true;
            ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            ops.push(Op::Focus(i));
        } else if r.clicked() {
            r.request_focus();
            ops.push(Op::Focus(i));
        }
    } else {
        // (Esc: a text cell is done.)
        if cell.kind == Kind::Text && ctx.memory(|m| m.has_focus(text_id)) && cell.b.carets.len() == 1 && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            cell.md_edit = false;
        }
        let unit = "    ";
        let kind = cell.kind;
        let Cell { b, s: syntax, view, find, .. } = &mut *cell;
        let cx = Cx { scheme: s, font, unit, tab: 4, find, marks: &[], fit: true, changes: &[], tints: &[], signs: None, notes: &[], dots: None, now: None };
        let r = view.show(ui, text_id, &mut Ed { b, s: syntax, unit }, &cx);
        let code = kind == Kind::Code;
        let what = crate::menu::What { lang: syntax.lang, known: known && code, file: false, cell: kind != Kind::Text, differs: false, test: None, stops: false, stopped: false };
        if let Some(w) = crate::menu::text(&r, b, view, what) {
            ops.push(Op::Chosen(i, w));
        }
    }
    if cell.kind != Kind::Code {
        cell.shown.get_or_insert_default();
        return;
    }
    cell.show_outputs(&ctx, next);
    for (key, o) in cell.shown.iter().flatten() {
        ui.push_id(key, |ui| match o {
            Shown::Text { lines, bad } => {
                if let Some((p, l)) = printed(ui, lines, *bad, font * 0.92, s) {
                    ops.push(Op::Open(p, l));
                }
            }
            Shown::Table(t) => table(ui, t, font * 0.92, s),
            Shown::Markdown(m) => crate::markdown::markdown(ui, m),
            Shown::Picture { uri, bytes } => {
                let r = ui.add(egui::Image::from_bytes(uri.clone(), bytes.clone()).max_width(ui.available_width()).max_height(560.0).fit_to_original_size(1.0).corner_radius(4.0));
                r.context_menu(|ui| {
                    if ui.button(t("Сохранить картинку…", "Save the picture…")).clicked() {
                        let bytes = bytes.clone();
                        std::thread::spawn(move || {
                            if let Some(p) = rfd::FileDialog::new().set_file_name(if bytes.starts_with(b"\x89PNG") { "picture.png" } else if bytes.starts_with(b"\xff\xd8") { "picture.jpg" } else { "picture.svg" }).save_file() {
                                let _ = std::fs::write(p, bytes);
                            }
                        });
                    }
                });
            }
        });
    }
    if cell.queried > 0 {
        let ms: f64 = cell.queries.iter().map(|q| q.ms).sum();
        let r = ui.add(egui::Label::new(RichText::new(format!("{} SQL: {} · {}", if cell.sql_open { "⏷" } else { "⏵" }, cell.queried, quick(ms))).small().weak()).sense(Sense::click())).on_hover_text(t("Запросы к базе из этого блока", "This cell's queries to the database"));
        if r.clicked() {
            cell.sql_open = !cell.sql_open;
        }
        if cell.sql_open {
            egui::Frame::NONE.fill(look::ground(s)).corner_radius(look::RADIUS).inner_margin(6.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().max_height(TALL).show(ui, |ui| {
                    for q in &cell.queries {
                        ui.horizontal_top(|ui| {
                            ui.add_sized([48.0, 16.0], egui::Label::new(RichText::new(quick(q.ms)).small().weak()));
                            ui.vertical(|ui| ui.add(egui::Label::new(orm::sql(&q.sql, s, font * 0.86)).wrap().selectable(true)));
                        });
                    }
                    if cell.queried > cell.queries.len() {
                        ui.weak(format!("… {}", cell.queried));
                    }
                });
            });
        }
    }
}

/// Printed text or a traceback, line by line; a place in a file clicked.
fn printed(ui: &mut Ui, lines: &[String], bad: bool, size: f32, s: &Scheme) -> Option<(PathBuf, usize)> {
    let font = FontId::monospace(size);
    let row = ui.fonts_mut(|f| f.row_height(&font)) + 1.0;
    let fill = if bad { mix(c(s.bg), look::RED, 0.10) } else { look::ground(s) };
    let mut open = None;
    let r = egui::Frame::NONE.fill(fill).corner_radius(look::RADIUS).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        let high = (lines.len() as f32 * row).min(TALL);
        let area = egui::ScrollArea::both().auto_shrink([false, true]).max_height(high + 11.0).min_scrolled_height(high);
        area.show_rows(ui, row, lines.len(), |ui, range| {
            let places = places(&lines[range.clone()]);
            for (k, l) in lines[range].iter().enumerate() {
                let place = places.get(&k);
                let col = if place.is_some() { c(s.accent) } else { c(s.text) };
                let label = egui::Label::new(RichText::new(if l.is_empty() { " " } else { l }).font(font.clone()).color(col)).extend();
                match place {
                    None => _ = ui.add(label.selectable(true)),
                    Some(p) => {
                        if ui.add(label.sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            open = Some(p.clone());
                        }
                    }
                }
            }
        });
    });
    r.response.interact(Sense::click()).context_menu(|ui| {
        if ui.button(t("Скопировать весь вывод", "Copy the whole output")).clicked() {
            ui.ctx().copy_text(lines.join("\n"));
        }
    });
    open
}

fn table(ui: &mut Ui, t_: &Table, size: f32, s: &Scheme) {
    // (The query window's table; how wide its columns are is kept with it.)
    let id = ui.id().with("table");
    let kept: Arc<egui::mutex::Mutex<(orm::Answer, Option<(usize, usize)>)>> = ui.ctx().data_mut(|d| d.get_temp_mut_or_insert_with(id, || Arc::new(egui::mutex::Mutex::new((orm::Answer::plain(&t_.columns, &t_.rows), None)))).clone());
    let (a, cell) = &mut *kept.lock();
    let row = ui.fonts_mut(|f| f.row_height(&FontId::proportional(size))) + 8.0;
    let high = (row * (a.rows.len() + 1) as f32 + 12.0).min(TALL);
    egui::Frame::NONE.fill(c(s.field)).corner_radius(look::RADIUS).stroke(Stroke::new(1.0, mix(c(s.field), c(s.text), 0.12))).inner_margin(1.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.allocate_ui_with_layout(vec2(ui.available_width(), high), Layout::top_down(Align::Min), |ui| {
            ui.set_height(high);
            orm::grid(ui, a, cell, s, size);
        });
    });
    ui.horizontal(|ui| {
        let shown = t_.rows.len();
        let text = match t_.total {
            Some(n) if n > shown => format!("{} {shown} {} {n}", t("показано", "shown"), t("из", "of")),
            _ if t_.more => format!("{} {shown}", t("первые", "first")),
            _ => format!("{}: {shown}", t("строк", "rows")),
        };
        ui.label(RichText::new(text).small().weak());
        if ui.add(egui::Label::new(RichText::new("CSV").small().color(c(s.accent))).sense(Sense::click())).on_hover_text(t("Скопировать таблицу в виде CSV", "Copy the table as CSV")).clicked() {
            ui.ctx().copy_text(orm::csv(a));
        }
    });
}
