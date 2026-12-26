//! Workspaces (coloured tabs growing out of the sheet) and, under them on
//! the sheet, the tabs of the chosen one. As in zapros.

use super::*;
use crate::icons::Ic;
use crate::look::{self, COLORS, FILLET, GAP, ROW_H, SHEET_R, TAB_R};
use crate::themes::Rgb;

pub struct Space {
    pub id: u64,
    /// (Empty: called by its number.)
    pub name: String,
    pub color: Rgb,
    /// The tab shown when it was last looked at.
    pub doc: Option<u64>,
    /// …or the models.
    pub front: bool,
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct SavedSpace {
    pub name: String,
    pub color: Rgb,
    pub open: Vec<(PathBuf, usize)>,
    pub active: usize,
}

/// No tab.
pub const NONE: usize = usize::MAX;

/// Gap between a tab not chosen and the sheet, and above it.
const IDLE: (f32, f32) = (1.0, 3.0);
const LEAST: f32 = 58.0;

impl App {
    pub(super) fn space_name(&self, i: usize) -> String {
        match self.spaces[i].name.trim() {
            "" => format!("{} {}", t("Пространство", "Workspace"), i + 1),
            n => n.to_string(),
        }
    }

    pub(super) fn new_space(&mut self, name: String, color: Option<Rgb>) -> usize {
        let color = color.unwrap_or_else(|| {
            // (The first colour nobody has.)
            *COLORS.iter().find(|c| self.spaces.iter().all(|s| s.color != **c)).unwrap_or(&COLORS[self.spaces.len() % COLORS.len()])
        });
        self.spaces.push(Space { id: self.next, name, color, doc: None, front: false });
        self.next += 1;
        self.spaces.len() - 1
    }

    pub(super) fn here(&self) -> u64 {
        self.spaces[self.space].id
    }

    /// The models' tab is on this workspace's row.
    pub(super) fn models_here(&self) -> bool {
        self.ide.orm.open && self.ide.orm.space == self.here()
    }

    /// The places of a workspace's tabs among all of them.
    pub(super) fn docs_in(&self, space: u64) -> Vec<usize> {
        (0..self.docs.len()).filter(|i| self.docs[*i].space == space).collect()
    }

    pub(super) fn go_space(&mut self, i: usize) {
        if i == self.space || i >= self.spaces.len() {
            return;
        }
        self.keep_place();
        self.space = i;
        self.settle();
        self.refocus = true;
    }

    /// Remembers what this workspace shows.
    pub(super) fn keep_place(&mut self) {
        let doc = self.docs.get(self.active).map(|d| d.id);
        let front = self.ide.orm.front;
        let s = &mut self.spaces[self.space];
        (s.doc, s.front) = (doc, front);
    }

    /// The tab this workspace showed last (or its first) is the current one.
    pub(super) fn settle(&mut self) {
        let (id, want, front) = (self.here(), self.spaces[self.space].doc, self.spaces[self.space].front);
        let all = self.docs_in(id);
        self.active = all.iter().copied().find(|i| Some(self.docs[*i].id) == want).or(all.first().copied()).unwrap_or(NONE);
        self.ide.orm.front = self.models_here() && (front || all.is_empty());
    }

    /// The tab with this place shown, wherever it is.
    pub(super) fn show_doc(&mut self, i: usize) {
        if let Some(k) = self.spaces.iter().position(|s| s.id == self.docs[i].space) {
            self.go_space(k);
        }
        self.active = i;
        self.ide.orm.front = false;
        self.refocus = true;
    }

    fn close_space(&mut self, i: usize) {
        if self.spaces.len() < 2 {
            return;
        }
        let id = self.spaces[i].id;
        let left: Vec<String> = self.docs.iter().filter(|d| d.space == id && d.dirty()).map(Doc::name).collect();
        if !left.is_empty() {
            return self.say(format!("{}: {}", t("Сначала сохраните", "Save first"), left.join(", ")));
        }
        self.keep_place();
        let now = self.here();
        if self.ide.orm.open && self.ide.orm.space == id {
            self.ide.orm = orm::Orm::default();
        }
        self.docs.retain(|d| d.space != id);
        self.spaces.remove(i);
        self.space = self.spaces.iter().position(|s| s.id == now).unwrap_or(i.min(self.spaces.len() - 1));
        self.settle();
    }

    /// The row over the sheet, and the sheet itself. `lead`: room kept at
    /// the row's left.
    pub(super) fn spaces_ui(&mut self, ui: &mut Ui, row: Rect, sheet: Rect, lead: f32) {
        let ctx = ui.ctx().clone();
        let v = ui.visuals().clone();
        let s = self.scheme();
        let p = ui.painter().clone();
        let (font, small) = (FontId::proportional(14.0), FontId::proportional(11.5));
        let n = self.spaces.len();
        let names: Vec<String> = (0..n).map(|i| self.space_name(i)).collect();
        let counts: Vec<String> = self.spaces.iter().map(|x| (self.docs_in(x.id).len() + (self.ide.orm.open && self.ide.orm.space == x.id) as usize).to_string()).collect();
        let text_w = |s: &str, f: &FontId| p.layout_no_wrap(s.to_string(), f.clone(), Color32::WHITE).size().x;
        let extra: Vec<f32> = counts.iter().map(|k| 30.0 + text_w(k, &small)).collect();
        let wide: Vec<f32> = names.iter().zip(&extra).map(|(n, x)| text_w(n, &font).min(220.0) + x).collect();
        let (gap, plus_w) = (4.0, look::ICON + 6.0);
        let lo = sheet.left() + (SHEET_R + FILLET).max(lead);
        let hi = sheet.right() - SHEET_R - FILLET - plus_w - gap;
        // (Not all fit even at their narrowest: those round the chosen one,
        // the rest in a "⋯" menu.)
        let fit = (((hi - lo) / (LEAST + gap)).floor().max(1.0) as usize).min(n);
        let hidden = fit < n;
        let fit = if hidden { fit.saturating_sub(1).max(1) } else { n };
        let from = self.space.saturating_sub(fit / 2).min(n - fit);
        let shown = from..from + fit;
        let hi = if hidden { hi - plus_w - gap } else { hi };
        let cap = look::cap(&wide[shown.clone()], hi - lo - gap * fit as f32, LEAST).unwrap_or(f32::MAX);
        let mut x = lo;
        let rects: Vec<Rect> = shown
            .clone()
            .map(|i| {
                let r = Rect::from_min_max(pos2(x, row.top()), pos2(x + wide[i].min(cap), sheet.top()));
                x = r.right() + gap;
                r
            })
            .collect();
        let (mut close, mut swap, mut go) = (None, None, None);
        let mut chosen = None;
        let mut over = Vec::new();
        for (k, i) in shown.clone().enumerate() {
            let on = i == self.space;
            let rect = rects[k];
            let col = c(self.spaces[i].color);
            // (By its id: a drag goes on after a swap.)
            let r = ui.interact(rect, Id::new(("space", self.spaces[i].id)), Sense::click_and_drag());
            r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, &names[i]));
            if r.dragged()
                && let Some(q) = ctx.pointer_interact_pos()
            {
                if k + 1 < rects.len() && q.x > rects[k + 1].center().x {
                    swap = Some((i, i + 1));
                } else if k > 0 && q.x < rects[k - 1].center().x {
                    swap = Some((i, i - 1));
                }
                look::ghost(&ctx, Rect::from_center_size(pos2(q.x, rect.center().y - 2.0), rect.size() - vec2(0.0, 8.0)), &names[i], col);
            }
            let body = if on { rect } else { Rect::from_min_max(rect.min + vec2(0.0, IDLE.0), rect.max - vec2(0.0, IDLE.1)) };
            if !on {
                let k = if r.hovered() { 0.40 } else { 0.22 };
                p.rect_filled(body, TAB_R, col.gamma_multiply(if v.dark_mode { k } else { k * 0.7 }));
            }
            let fg = if on { v.strong_text_color() } else { v.text_color() };
            let name = look::elided(ui, &names[i], font.clone(), fg, (rect.width() - extra[i]).max(10.0));
            let cnt = p.layout_no_wrap(counts[i].clone(), small.clone(), v.weak_text_color());
            let cy = body.center().y + on as u8 as f32;
            let shapes = [
                egui::Shape::galley(pos2(body.left() + 13.0, cy - name.size().y / 2.0), name, fg),
                egui::Shape::galley(pos2(body.right() - 11.0 - cnt.size().x, cy - cnt.size().y / 2.0 + 1.0), cnt, v.weak_text_color()),
            ];
            if on {
                chosen = Some(body);
                over.extend(shapes);
            } else {
                p.extend(shapes);
            }
            if r.clicked() {
                go = Some(i);
            }
            if r.double_clicked() {
                self.ask = Some(self.about_space(i));
            }
            r.context_menu(|ui| {
                if ui.button(t("Имя и цвет…", "Name and colour…")).clicked() {
                    self.ask = Some(self.about_space(i));
                }
                if let Some(k) = colours(ui, self.spaces[i].color) {
                    self.spaces[i].color = k;
                }
                if n > 1 && ui.button(t("Закрыть пространство", "Close the workspace")).clicked() {
                    close = Some(i);
                }
            });
            r.on_hover_text(t("Двойной щелчок — имя и цвет", "Double-click: name and colour"));
        }
        look::sheet(&p, sheet, chosen, c(s.bg), c(self.spaces[self.space].color));
        p.extend(over);
        let mut square = |ui: &Ui, id: &str, name: &str| {
            let r = Rect::from_min_max(pos2(x, row.top() + IDLE.0), pos2(x + plus_w, sheet.top() - IDLE.1));
            x += plus_w + gap;
            let resp = ui.interact(r, Id::new(("spaces", id)), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
            p.rect_filled(r, TAB_R, v.widgets.inactive.weak_bg_fill.gamma_multiply(if resp.hovered() { 1.0 } else { 0.6 }));
            if id == "+" {
                p.text(r.center(), Align2::CENTER_CENTER, id, FontId::proportional(17.0), v.text_color());
            } else {
                for k in [-5.0, 0.0, 5.0] {
                    p.circle_filled(r.center() + vec2(k, 0.0), 1.5, v.text_color());
                }
            }
            resp.on_hover_text(name)
        };
        if hidden {
            let r = square(ui, "⋯", t("Ещё пространства", "More workspaces"));
            egui::Popup::menu(&r).show(|ui| {
                for i in 0..n {
                    if ui.selectable_label(i == self.space, format!("{}  {}", names[i], counts[i])).clicked() {
                        go = Some(i);
                    }
                }
            });
        }
        if square(ui, "+", t("Новое пространство", "New workspace")).clicked() {
            let i = self.new_space(String::new(), None);
            go = Some(i);
            self.ask = Some(self.about_space(i));
        }
        if let Some(i) = go {
            self.go_space(i);
        }
        if let Some((a, b)) = swap {
            self.spaces.swap(a, b);
            self.space = if self.space == a { b } else if self.space == b { a } else { self.space };
        }
        if let Some(i) = close {
            self.close_space(i);
        }
    }

    fn about_space(&self, i: usize) -> Ask {
        let s = &self.spaces[i];
        Ask::Space { id: s.id, name: s.name.clone(), color: s.color, fresh: true }
    }

    /// The chosen workspace's tabs, on the sheet.
    pub(super) fn tabs(&mut self, ui: &mut Ui) {
        let s = self.scheme();
        let v = ui.visuals().clone();
        let ctx = ui.ctx().clone();
        let color = c(self.spaces[self.space].color);
        let all = self.docs_in(self.here());
        let models = self.models_here();
        let font = FontId::proportional(13.5);
        let mut names: Vec<String> = all.iter().map(|i| self.docs[*i].name()).collect();
        if models {
            names.insert(0, t("Модели", "Models").into());
        }
        let wide: Vec<f32> = names.iter().map(|n| ui.painter().layout_no_wrap(n.clone(), font.clone(), Color32::WHITE).size().x + 1.0).collect();
        // (The icon, the cross and the margins; the "+" at the end.)
        const REST: f32 = 60.0;
        let room = ui.available_width() - 34.0 - (REST + 4.0) * names.len() as f32;
        let cap = look::cap(&wide, room, 30.0).unwrap_or(f32::MAX);
        let (mut close, mut pick, mut swap, mut to) = (None, None, None, None);
        let front = self.ide.orm.front;
        let out = egui::ScrollArea::horizontal().id_salt("tabs").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let mut rects = Vec::new();
                for (k, name) in names.iter().enumerate() {
                    let doc = if models { k.checked_sub(1) } else { Some(k) }.map(|k| all[k]);
                    let on = doc.map_or(front, |i| i == self.active && !front);
                    let id = Id::new(("tab", doc.map_or(0, |i| self.docs[i].id)));
                    let (r, _) = ui.allocate_exact_size(vec2(wide[k].min(cap) + REST, 26.0), Sense::hover());
                    rects.push((r, doc));
                    let resp = ui.interact(r, id, Sense::click_and_drag());
                    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, name));
                    let over = ui.rect_contains_pointer(r);
                    let (fill, edge) = if on {
                        (color.gamma_multiply(if v.dark_mode { 0.30 } else { 0.18 }), color)
                    } else if over {
                        (v.widgets.hovered.weak_bg_fill, v.widgets.hovered.bg_stroke.color)
                    } else {
                        (v.widgets.inactive.weak_bg_fill.gamma_multiply(0.55), v.widgets.noninteractive.bg_stroke.color)
                    };
                    ui.painter().rect(r, TAB_R, fill, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
                    let at = pos2(r.left() + 16.0, r.center().y);
                    let spot = Rect::from_center_size(at, vec2(16.0, 16.0));
                    match doc {
                        None => crate::icons::paint(ui, spot, Ic::Models, 14.0, look::VIOLET),
                        Some(i) if self.docs[i].cmp.is_some() => crate::icons::paint(ui, spot, Ic::Compare, 14.0, look::ORANGE),
                        Some(i) if self.docs[i].nb.is_some() => crate::icons::paint(ui, spot, Ic::Notebook, 14.0, look::TEAL),
                        Some(_) => badge(ui.painter(), at, name, false, s),
                    }
                    let fg = if on { v.strong_text_color() } else { v.text_color() };
                    let g = look::elided(ui, name, font.clone(), fg, wide[k].min(cap));
                    ui.painter().galley(pos2(r.left() + 29.0, r.center().y - g.size().y / 2.0), g, fg);
                    let dirty = doc.is_some_and(|i| self.docs[i].dirty());
                    let mut x = false;
                    if on || over || dirty {
                        let at = Rect::from_center_size(pos2(r.right() - 15.0, r.center().y), vec2(18.0, 18.0));
                        x = ui.scope_builder(egui::UiBuilder::new().id(id.with("x")).max_rect(at), |ui| look::cross(ui, dirty.then_some(if on { v.strong_text_color() } else { color }))).inner.clicked();
                    }
                    if x || resp.middle_clicked() {
                        close = Some(doc);
                    } else if resp.clicked() {
                        pick = Some(doc);
                    }
                    let Some(i) = doc else { continue };
                    if resp.dragged()
                        && let Some(q) = ctx.pointer_interact_pos()
                    {
                        look::ghost(&ctx, Rect::from_center_size(pos2(q.x, r.center().y), r.size()), name, color);
                        swap = Some((i, q.x));
                    }
                    resp.context_menu(|ui| {
                        if self.spaces.len() > 1 {
                            ui.menu_button(t("Перенести в пространство", "Move to the workspace"), |ui| {
                                for k in (0..self.spaces.len()).filter(|k| *k != self.space) {
                                    if ui.button(self.space_name(k)).clicked() {
                                        to = Some((i, k));
                                    }
                                }
                            });
                        }
                        if let Some(p) = &self.docs[i].path
                            && ui.button(t("Скопировать путь", "Copy the path")).clicked()
                        {
                            ui.ctx().copy_text(p.to_string_lossy().into_owned());
                        }
                        if ui.button(t("Закрыть", "Close")).clicked() {
                            close = Some(doc);
                        }
                    });
                    if let Some(p) = &self.docs[i].path {
                        resp.on_hover_text(p.to_string_lossy());
                    }
                }
                let (r, resp) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, t("Новая вкладка", "New tab")));
                ui.painter().rect_filled(r, TAB_R, v.widgets.inactive.weak_bg_fill.gamma_multiply(if resp.hovered() { 1.0 } else { 0.55 }));
                ui.painter().text(r.center(), Align2::CENTER_CENTER, "+", FontId::proportional(16.0), v.text_color());
                (rects, resp.on_hover_text(t("Новая вкладка", "New tab")).clicked())
            })
            .inner
        });
        let (rects, new) = out.inner;
        // Dragged past a neighbour's middle: the two change places.
        if let Some((i, x)) = swap
            && let Some(at) = rects.iter().position(|r| r.1 == Some(i))
        {
            let next = rects.get(at + 1).filter(|r| x > r.0.center().x).and_then(|r| r.1);
            let prev = at.checked_sub(1).map(|k| rects[k]).filter(|r| x < r.0.center().x).and_then(|r| r.1);
            if let Some(j) = next.or(prev) {
                self.docs.swap(i, j);
                self.active = if self.active == i { j } else if self.active == j { i } else { self.active };
            }
        }
        if let Some((i, k)) = to {
            let id = self.docs[i].id;
            self.docs[i].space = self.spaces[k].id;
            self.spaces[k].doc = Some(id);
            if i == self.active {
                self.spaces[self.space].doc = None;
                self.settle();
            }
        }
        match pick {
            Some(None) => self.ide.orm.front = true,
            Some(Some(i)) => self.show_doc(i),
            None => {}
        }
        match close {
            Some(None) => self.ide.orm = orm::Orm::default(),
            Some(Some(i)) => self.close(self.docs[i].id, false),
            None => {}
        }
        if new {
            self.blank();
        }
    }

    /// The row over the side panel: what it shows, then what's done often.
    pub(super) fn side_icons(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let mut cmd = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if look::side_button(ui, true, t("Скрыть боковую панель   Ctrl+B", "Hide the side panel   Ctrl+B")).clicked() {
                cmd = Some(Cmd::SidePanel);
            }
            ui.add_space(6.0);
            for (side, ic, tip, c) in [
                (Side::Files, Ic::Files, t("Файлы   Ctrl+Shift+E", "Files   Ctrl+Shift+E"), Cmd::Files),
                (Side::Search, Ic::Search, t("Поиск по проекту   Ctrl+Shift+F", "Search the project   Ctrl+Shift+F"), Cmd::Search),
                (Side::Git, Ic::Branch, t("Git: изменения и история   Ctrl+Shift+G", "Git: changes and history   Ctrl+Shift+G"), Cmd::Git),
                (Side::Tests, Ic::Flask, t("Тесты   Ctrl+Shift+T", "Tests   Ctrl+Shift+T"), Cmd::Tests),
                (Side::Django, Ic::Project, t("Проект: запуск и пакеты   Ctrl+Shift+D", "Project: running and packages   Ctrl+Shift+D"), Cmd::Django),
            ] {
                if side == Side::Tests && self.ide.project.manage.is_none() {
                    continue;
                }
                if look::icon(ui, ic, self.side == Some(side), tip).clicked() {
                    cmd = Some(c);
                }
            }
            let (r, _) = ui.allocate_exact_size(vec2(9.0, look::ICON), Sense::hover());
            ui.painter().vline(r.center().x, r.shrink2(vec2(0.0, 5.0)).y_range(), ui.visuals().widgets.noninteractive.bg_stroke);
            cmd = self.menus(ui).or(cmd);
        });
        if let Some(c) = cmd {
            self.run(c, &ctx);
        }
    }

    pub(super) fn menus(&mut self, ui: &mut Ui) -> Option<Cmd> {
        let mut cmd = None;
        let r = look::icon(ui, Ic::File, false, t("Файл", "File"));
        egui::Popup::menu(&r).show(|ui| {
            ui.set_min_width(260.0);
            for (k, list) in [&[Cmd::NewProject, Cmd::GitClone, Cmd::OpenFolder, Cmd::OpenFile, Cmd::QuickOpen][..], &[Cmd::NewTab, Cmd::NewNotebook], &[Cmd::Save, Cmd::SaveAs, Cmd::CloseTab]].iter().enumerate() {
                if k > 0 {
                    ui.separator();
                }
                for c in *list {
                    let row = keys::ALL.iter().find(|r| r.0 == *c).unwrap();
                    if ui.add(egui::Button::new(keys::name(row)).shortcut_text(keys::keys(row))).clicked() {
                        cmd = Some(*c);
                    }
                }
            }
        });
        let r = look::icon(ui, Ic::Look, false, t("Тема", "Theme"));
        egui::Popup::menu(&r).show(|ui| {
            for s in SCHEMES {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(22.0, 16.0), Sense::hover());
                    ui.painter().rect(r, 3.0, c(s.bg), Stroke::new(1.0, c(s.border)), egui::StrokeKind::Inside);
                    for (k, w) in [0, 1, 3].iter().enumerate() {
                        ui.painter().circle_filled(pos2(r.left() + 6.0 + k as f32 * 5.0, r.center().y), 1.8, c(s.words[*w]));
                    }
                    if ui.selectable_label(self.settings.scheme == s.id, s.name).clicked() {
                        self.settings.scheme = s.id.into();
                        self.look(ui.ctx());
                        save("settings.json", &self.settings);
                        ui.close();
                    }
                });
            }
        });
        if look::icon(ui, Ic::Commands, false, t("Все команды   Ctrl+Shift+P", "All commands   Ctrl+Shift+P")).clicked() {
            cmd = Some(Cmd::Commands);
        }
        cmd
    }

    /// A Django project's buttons.
    pub(super) fn toolbar(&mut self, ui: &mut Ui) {
        if self.ide.project.python.is_none() {
            return;
        }
        let ctx = ui.ctx().clone();
        let django = self.ide.project.manage.is_some();
        let on = self.ide.running();
        let mut all: Vec<(Cmd, (Ic, &'static str, Color32, &str, bool))> = Vec::new();
        if django {
            all.push(if on { (Cmd::Stop, (Ic::Stop, t("Стоп", "Stop"), look::RED, t("Остановить сайт   Shift+F5", "Stop the site   Shift+F5"), true)) } else { (Cmd::Run, (Ic::Run, t("Запустить", "Start"), look::GREEN, t("Запустить сайт на этом компьютере   F5", "Run the site on this computer   F5"), true)) });
            if !on {
                all.push((Cmd::Debug, (Ic::Bug, t("Отладить", "Debug"), look::GREEN, t("Запустить сайт под отладчиком: он остановится у красных точек слева от номеров строк   F7", "Run the site with the debugger: it'll stop at the red dots to the left of the line numbers   F7"), true)));
            }
            if on {
                all.push((Cmd::Site, (Ic::Site, t("Сайт", "The site"), look::BLUE, t("Открыть окно сайта   F6", "Open the site's window   F6"), self.ide.url.is_some())));
            }
            all.push((Cmd::Models, (Ic::Models, t("Модели и запросы", "Models and queries"), look::VIOLET, "Ctrl+Shift+M", true)));
        }
        all.push((Cmd::NewNotebook, (Ic::Notebook, t("Блокнот", "Notebook"), look::TEAL, t("Новый блокнот: Python с моделями проекта по блокам   Ctrl+Alt+N", "New notebook: Python with the project's models, cell by cell   Ctrl+Alt+N"), true)));
        all.push((Cmd::Terminal, (Ic::Terminal, t("Терминал", "Terminal"), look::GRAY, "F4", true)));
        if django {
            all.push((Cmd::Release, (Ic::Release, t("Релиз", "Release"), look::ORANGE, t("Архив для сервера: nginx или Apache   Ctrl+Shift+R", "An archive for a server: nginx or Apache   Ctrl+Shift+R"), true)));
        }
        let narrow = ui.available_width() < 720.0;
        let mut hit = None;
        ui.horizontal(|ui| {
            let b: Vec<_> = all.iter().map(|x| x.1).collect();
            hit = look::buttons(ui, &b, narrow);
        });
        if let Some(i) = hit {
            self.run(all[i].0, &ctx);
        }
        ui.add_space(2.0);
    }

    /// Where the row and the sheet go in the central panel.
    pub(super) fn places(full: Rect, side: bool) -> (Rect, Rect) {
        let row = Rect::from_min_size(full.min + vec2(0.0, GAP), vec2(full.width() - GAP, ROW_H));
        let left = if side { full.left() } else { full.left() + GAP };
        (row, Rect::from_min_max(pos2(left, row.bottom()), pos2(full.right() - GAP, full.bottom() - 2.0)))
    }
}

/// The colours to choose from; the one clicked.
pub fn colours(ui: &mut Ui, now: Rgb) -> Option<Rgb> {
    let mut hit = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for k in COLORS {
            let (r, resp) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
            ui.painter().circle_filled(r.center(), 7.0, c(*k));
            if *k == now || resp.hovered() {
                ui.painter().circle_stroke(r.center(), 8.5, Stroke::new(1.3, ui.visuals().strong_text_color()));
            }
            if resp.clicked() {
                hit = Some(*k);
            }
        }
    });
    hit
}
