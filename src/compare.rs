//! Two states of a file side by side: what went, what came, what changed
//! inside a line; long stretches that are alike are folded.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use egui::text::{LayoutJob, TextFormat};
use egui::{Align2, Color32, FontId, Galley, Id, Rect, Sense, Stroke, Ui, pos2, vec2};
use std::path::PathBuf;

use crate::git::{self, Hunk};
use crate::look;
use crate::syntax::{Lang, Syntax, Tok};
use crate::t;
use crate::themes::{Scheme, c, mix};

/// Which two states.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Of {
    /// The last commit and the folder.
    Now,
    /// A commit and the one before it.
    Commit { id: String, parent: Option<String>, title: String },
}

type Side = Result<Option<String>, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    /// The lines of the two sides, by number; `true`: they differ.
    Pair(Option<usize>, Option<usize>, bool),
    /// So many alike, from this one of the new side; a click shows them.
    Fold(usize, usize),
}

struct Text {
    lines: Vec<String>,
    rope: ropey::Rope,
    colours: Syntax,
}

impl Text {
    fn new(s: &str, lang: Lang) -> Self {
        let rope = ropey::Rope::from_str(s);
        Text { lines: s.split('\n').map(String::from).collect(), colours: Syntax::new(lang, &rope), rope }
    }
}

pub struct Compare {
    pub root: PathBuf,
    pub path: String,
    pub was: Option<String>,
    pub of: Of,
    rx: Option<Receiver<[Side; 2]>>,
    /// As they came; the texts taken apart.
    got: Option<[Side; 2]>,
    texts: Option<[Text; 2]>,
    pub hunks: Vec<Hunk>,
    rows: Vec<Row>,
    unfolded: HashSet<usize>,
    /// Drawn lines, for one look of the window.
    drawn: HashMap<(usize, usize), Arc<Galley>>,
    look: (u32, &'static str),
    /// How far the lines are moved to the left, both sides together.
    x: f32,
    wide: f32,
    /// The change to bring into sight.
    go: Option<usize>,
    at: usize,
    top: f32,
}

/// What's asked for in the tab.
pub enum Asked {
    /// The file itself, at the line.
    Open(usize),
}

/// Around a change, so many lines alike.
const AROUND: usize = 4;

/// Words and signs, as ranges of bytes.
fn tokens(s: &str) -> Vec<Range<usize>> {
    let mut v: Vec<Range<usize>> = Vec::new();
    let mut last = 0;
    for (i, ch) in s.char_indices() {
        let k = if ch.is_alphanumeric() || ch == '_' { 2 } else if ch.is_whitespace() { 1 } else { 0 };
        match v.last_mut() {
            Some(r) if k != 0 && k == last => r.end = i + ch.len_utf8(),
            _ => v.push(i..i + ch.len_utf8()),
        }
        last = k;
    }
    v
}

/// What differs inside a changed line, on either side; nothing where hardly
/// anything is alike.
fn words(a: &str, b: &str) -> [Vec<Range<usize>>; 2] {
    let (ta, tb) = (tokens(a), tokens(b));
    if ta.len().max(tb.len()) > 600 {
        return Default::default();
    }
    let (wa, wb): (Vec<&str>, Vec<&str>) = (ta.iter().map(|r| &a[r.clone()]).collect(), tb.iter().map(|r| &b[r.clone()]).collect());
    let ops = similar::capture_diff_slices(similar::Algorithm::Myers, &wa, &wb);
    let (mut sa, mut sb) = (vec![false; ta.len()], vec![false; tb.len()]);
    let mut alike = 0;
    for o in ops.iter().filter(|o| o.tag() == similar::DiffTag::Equal) {
        sa[o.old_range()].fill(true);
        sb[o.new_range()].fill(true);
        alike += wa[o.old_range()].iter().filter(|w| !w.trim().is_empty()).map(|w| w.len()).sum::<usize>();
    }
    if alike * 3 < a.trim().len().min(b.trim().len()) {
        return Default::default();
    }
    let pick = |t: &[Range<usize>], same: &[bool]| {
        let mut v: Vec<Range<usize>> = Vec::new();
        for (r, _) in t.iter().zip(same).filter(|x| !*x.1) {
            match v.last_mut() {
                Some(l) if l.end == r.start => l.end = r.end,
                _ => v.push(r.clone()),
            }
        }
        v
    };
    [pick(&ta, &sa), pick(&tb, &sb)]
}

fn rows(hunks: &[Hunk], n: usize, unfolded: &HashSet<usize>) -> Vec<Row> {
    let mut v = Vec::new();
    let (mut i, mut j) = (0, 0);
    let end = Hunk { old: 0..0, new: n..n };
    for (k, h) in hunks.iter().chain(std::iter::once(&end)).enumerate() {
        let len = h.new.start - j;
        // (Nothing to be near to at the text's own ends.)
        let (a, z) = (if k == 0 { 0 } else { AROUND }, if k == hunks.len() { 0 } else { AROUND });
        let fold = len > a + z + 2 && !unfolded.contains(&(j + a));
        for d in 0..len {
            if fold && d == a {
                v.push(Row::Fold(j + a, len - a - z));
            }
            if !fold || d < a || d >= len - z {
                v.push(Row::Pair(Some(i + d), Some(j + d), false));
            }
        }
        if k < hunks.len() {
            for d in 0..h.old.len().max(h.new.len()) {
                v.push(Row::Pair((d < h.old.len()).then_some(h.old.start + d), (d < h.new.len()).then_some(h.new.start + d), true));
            }
        }
        (i, j) = (h.old.end, h.new.end);
    }
    v
}

impl Compare {
    pub fn new(root: PathBuf, path: String, was: Option<String>, of: Of) -> Self {
        Compare { root, path, was, of, rx: None, got: None, texts: None, hunks: Vec::new(), rows: Vec::new(), unfolded: HashSet::new(), drawn: HashMap::new(), look: (0, ""), x: 0.0, wide: 0.0, go: None, at: 0, top: 0.0 }
    }

    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    /// Reads both sides again; `now`: the text open here, saved or not.
    pub fn read(&mut self, now: Option<String>, ctx: &egui::Context) {
        if self.rx.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let (root, path, was, of, ctx) = (self.root.clone(), self.path.clone(), self.was.clone(), self.of.clone(), ctx.clone());
        std::thread::spawn(move || {
            let old = was.as_ref().unwrap_or(&path);
            let two = match &of {
                Of::Now => [git::text(&root, "HEAD", old), now.map_or_else(|| git::text_now(&root.join(&path)), |t| Ok(Some(t)))],
                Of::Commit { id, parent, .. } => [parent.as_ref().map_or(Ok(None), |p| git::text(&root, p, old)), git::text(&root, id, &path)],
            };
            let _ = tx.send(two);
            ctx.request_repaint();
        });
        self.rx = Some(rx);
    }

    fn news(&mut self) {
        let Some(Ok(two)) = self.rx.as_ref().map(|r| r.try_recv()) else { return };
        self.rx = None;
        if self.got.as_ref() == Some(&two) {
            return;
        }
        let first = self.got.is_none();
        self.texts = match &two {
            [Ok(a), Ok(b)] => {
                let (a, b) = (a.as_deref().unwrap_or(""), b.as_deref().unwrap_or(""));
                self.hunks = if a.is_empty() != b.is_empty() {
                    // (All of it: not beside an empty line.)
                    let n = |s: &str| if s.is_empty() { 0 } else { s.split('\n').count() };
                    vec![Hunk { old: 0..n(a), new: 0..n(b) }]
                } else {
                    git::hunks(a, b)
                };
                let lang = Lang::of(std::path::Path::new(&self.path));
                Some([Text::new(a, lang), Text::new(b, lang)])
            }
            _ => None,
        };
        self.got = Some(two);
        self.drawn.clear();
        self.wide = 0.0;
        self.fold();
        if first {
            self.go = Some(0);
        }
        self.at = self.at.min(self.hunks.len().saturating_sub(1));
    }

    fn fold(&mut self) {
        // (An emptied text has no line of its own.)
        let n = self.texts.as_ref().map_or(0, |x| if x[1].rope.len_bytes() == 0 { self.hunks.last().map_or(0, |h| h.new.end) } else { x[1].lines.len() });
        self.rows = rows(&self.hunks, n, &self.unfolded);
    }

    /// Lines come and gone.
    pub fn count(&self) -> (usize, usize) {
        self.hunks.iter().fold((0, 0), |n, h| (n.0 + h.new.len(), n.1 + h.old.len()))
    }

    pub fn turn(&mut self, back: bool) {
        let n = self.hunks.len();
        if n > 0 {
            self.at = if back { (self.at + n - 1) % n } else { (self.at + 1) % n };
            self.go = Some(self.at);
        }
    }

    pub fn show(&mut self, ui: &mut Ui, s: &'static Scheme, size: f32) -> Option<Asked> {
        self.news();
        let mut asked = None;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(&self.path).strong());
            match &self.of {
                Of::Now => ui.weak(t("последний коммит → сейчас", "the last commit → now")),
                Of::Commit { id, title, .. } => ui.weak(format!("{} {title}", &id[..id.len().min(8)])),
            };
            let (a, d) = self.count();
            if self.texts.is_some() {
                ui.colored_label(look::GREEN, format!("+{a}"));
                ui.colored_label(look::RED, format!("−{d}"));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.of == Of::Now && matches!(&self.got, Some([_, Ok(Some(_))])) && ui.button(t("Открыть файл", "Open the file")).clicked() {
                    asked = Some(Asked::Open(self.hunks.get(self.at).map_or(0, |h| h.new.start)));
                }
                if self.hunks.len() > 1 {
                    for (name, back, tip) in [("⏷", false, t("Следующее изменение   Alt+F5", "Next change   Alt+F5")), ("⏶", true, t("Предыдущее изменение   Alt+Shift+F5", "Previous change   Alt+Shift+F5"))] {
                        if ui.button(name).on_hover_text(crate::os::keys(tip)).clicked() {
                            self.turn(back);
                        }
                    }
                    ui.weak(format!("{} / {}", self.at + 1, self.hunks.len()));
                }
            });
        });
        ui.add_space(3.0);
        let Some(got) = &self.got else {
            ui.centered_and_justified(|ui| ui.spinner());
            return asked;
        };
        let say = got.iter().find_map(|x| x.as_ref().err().cloned()).or_else(|| self.hunks.is_empty().then(|| t("Отличий нет.", "Nothing differs.").to_string()));
        if let Some(e) = say {
            ui.centered_and_justified(|ui| ui.weak(e));
            return asked;
        }
        self.body(ui, s, size).map_or(asked, Some)
    }

    fn line(&mut self, ui: &Ui, side: usize, l: usize, inside: &[Range<usize>], s: &Scheme, font: &FontId) -> Arc<Galley> {
        if let Some(g) = self.drawn.get(&(side, l)) {
            return g.clone();
        }
        let x = &self.texts.as_ref().unwrap()[side];
        let text = &x.lines[l];
        // (A line without an end isn't laid out whole.)
        let mut cut = text.len().min(4000);
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        let from = x.rope.line_to_byte(l);
        let tok = x.colours.colours(&x.rope, from..from + cut);
        let mark = if side == 0 { look::RED } else { look::GREEN }.gamma_multiply(0.38);
        let mut job = LayoutJob::default();
        let mut i = 0;
        let kind = |k: usize| (tok.get(k).copied().unwrap_or(Tok::Text), inside.iter().any(|r| r.contains(&k)));
        while i < cut {
            let mut j = i + 1;
            while j < cut && (kind(j) == kind(i) || !text.is_char_boundary(j)) {
                j += 1;
            }
            let (k, hot) = kind(i);
            job.append(&text[i..j].replace('\t', "    "), 0.0, TextFormat { font_id: font.clone(), color: crate::view::colour(s, k), background: if hot { mark } else { Color32::TRANSPARENT }, ..Default::default() });
            i = j;
        }
        let g = ui.painter().layout_job(job);
        self.wide = self.wide.max(g.size().x);
        self.drawn.insert((side, l), g.clone());
        g
    }

    fn body(&mut self, ui: &mut Ui, s: &'static Scheme, size: f32) -> Option<Asked> {
        if self.look != (size.to_bits(), s.id) {
            self.look = (size.to_bits(), s.id);
            self.drawn.clear();
            self.wide = 0.0;
        }
        let font = FontId::monospace(size);
        let (cw, row) = ui.fonts_mut(|f| (f.glyph_width(&font, '0'), (f.row_height(&font) * 1.3).round()));
        let area = ui.available_rect_before_wrap();
        let digits = self.texts.as_ref()?.iter().map(|x| x.lines.len()).max().unwrap_or(0).to_string().len().max(3);
        let gutter = cw * (digits as f32 + 2.0);
        let half = ((area.width() - 14.0) / 2.0).floor();
        let room = half - gutter - 6.0;
        let field = c(s.field);
        ui.painter().rect_filled(area, 6.0, field);
        // Sideways, both sides at once.
        let most = (self.wide + cw * 2.0 - room).max(0.0);
        if ui.rect_contains_pointer(area) {
            self.x -= ui.input(|i| i.smooth_scroll_delta().x);
        }
        let bar = Rect::from_min_max(pos2(area.left() + 4.0, area.bottom() - 9.0), pos2(area.right() - 16.0, area.bottom() - 2.0));
        if most > 0.0 {
            let part = room / (room + most);
            let r = ui.interact(bar, ui.id().with("sideways"), Sense::drag());
            self.x += r.drag_delta().x / (bar.width() * (1.0 - part)).max(1.0) * most;
        }
        self.x = self.x.clamp(0.0, most);
        let mut scroll = egui::ScrollArea::vertical().id_salt(("compare", &self.path)).auto_shrink(false);
        if let Some(h) = self.go.take().and_then(|k| self.hunks.get(k)) {
            let at = self.rows.iter().position(|r| *r == Row::Pair((!h.old.is_empty()).then_some(h.old.start), (!h.new.is_empty()).then_some(h.new.start), true)).unwrap_or(0) as f32 * row;
            if at < self.top || at + row * 4.0 > self.top + area.height() {
                scroll = scroll.vertical_scroll_offset((at - area.height() / 3.0).max(0.0));
            }
        }
        let mut out = None;
        let mut open = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        let n = self.rows.len();
        let now = self.hunks.get(self.at).cloned();
        let shown = scroll.show_rows(ui, row, n + 1, |ui, r| {
            for k in r {
                let (rect, resp) = ui.allocate_exact_size(vec2(area.width() - 14.0, row), Sense::click());
                let Some(what) = self.rows.get(k).copied() else { continue };
                let p = ui.painter().clone();
                match what {
                    Row::Fold(from, len) => {
                        let hot = resp.hovered();
                        p.rect_filled(rect, 0.0, mix(field, c(s.accent), if hot { 0.20 } else { 0.10 }));
                        p.text(rect.center(), Align2::CENTER_CENTER, format!("…  {}: {len}", t("одинаковых строк", "lines alike")), FontId::proportional(size * 0.85), c(s.weak));
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, t("Показать одинаковые строки", "Show the lines alike")));
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            open = Some(from);
                        }
                    }
                    Row::Pair(a, b, differs) => {
                        let inside = match (a, b, differs) {
                            (Some(a), Some(b), true) if !self.drawn.contains_key(&(0, a)) || !self.drawn.contains_key(&(1, b)) => {
                                let x = self.texts.as_ref().unwrap();
                                words(&x[0].lines[a], &x[1].lines[b])
                            }
                            _ => Default::default(),
                        };
                        for (side, l) in [a, b].into_iter().enumerate() {
                            let left = rect.left() + side as f32 * half;
                            let r = Rect::from_min_size(pos2(left, rect.top()), vec2(half, row));
                            let tint = if side == 0 { look::RED } else { look::GREEN };
                            let Some(l) = l else {
                                p.rect_filled(r, 0.0, mix(field, c(s.weak), 0.10));
                                continue;
                            };
                            if differs {
                                p.rect_filled(r, 0.0, mix(field, tint, if s.dark { 0.17 } else { 0.14 }));
                                if now.as_ref().is_some_and(|h| if side == 0 { h.old.contains(&l) } else { h.new.contains(&l) }) {
                                    p.rect_filled(Rect::from_min_size(r.min, vec2(3.0, row)), 0.0, tint);
                                }
                            }
                            p.text(pos2(left + gutter - cw, r.center().y), Align2::RIGHT_CENTER, l + 1, FontId::monospace(size * 0.9), mix(field, c(s.weak), 0.7));
                            let g = self.line(ui, side, l, &inside[side], s, &font);
                            let q = p.with_clip_rect(Rect::from_min_max(pos2(left + gutter, r.top()), r.max).intersect(p.clip_rect()));
                            q.galley(pos2(left + gutter - self.x, r.center().y - g.size().y / 2.0), g, c(s.text));
                        }
                        let over = ui.input(|i| i.pointer.interact_pos()).map(|q| q.x < rect.left() + half);
                        if resp.double_clicked() && self.of == Of::Now {
                            out = Some(Asked::Open(b.unwrap_or(0)));
                        }
                        // (Which side was pressed: kept while the menu's open.)
                        let id = Id::new("compare side");
                        if resp.secondary_clicked() && let Some(o) = over {
                            ui.data_mut(|d| d.insert_temp(id, o));
                        }
                        resp.context_menu(|ui| {
                            let left = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
                            let x = &self.texts.as_ref().unwrap()[usize::from(!left)];
                            let l = if left { a } else { b };
                            if ui.add_enabled(l.is_some(), egui::Button::new(t("Скопировать строку", "Copy the line"))).clicked() {
                                ui.ctx().copy_text(x.lines[l.unwrap()].clone());
                            }
                            let h = self.hunks.iter().find(|h| l.is_some_and(|l| if left { h.old.contains(&l) } else { h.new.contains(&l) }));
                            if ui.add_enabled(h.is_some(), egui::Button::new(t("Скопировать это изменение", "Copy this change"))).clicked()
                                && let Some(h) = h
                            {
                                ui.ctx().copy_text(x.lines[if left { h.old.clone() } else { h.new.clone() }].join("\n"));
                            }
                            if self.of == Of::Now && ui.button(t("Открыть файл здесь", "Open the file here")).clicked() {
                                out = Some(Asked::Open(b.unwrap_or(0)));
                            }
                        });
                    }
                }
            }
        });
        self.top = shown.state.offset.y;
        if let Some(f) = open {
            self.unfolded.insert(f);
            self.fold();
        }
        let p = ui.painter();
        p.vline(area.left() + half, area.y_range(), Stroke::new(1.0, mix(field, c(s.text), 0.15)));
        if most > 0.0 {
            let part = room / (room + most);
            let x = bar.left() + bar.width() * (1.0 - part) * self.x / most;
            p.rect_filled(Rect::from_min_size(pos2(x, bar.top()), vec2(bar.width() * part, 6.0)), 3.0, mix(field, c(s.text), 0.28));
        }
        // By the scroll bar: where the changes are.
        for (k, r) in self.rows.iter().enumerate() {
            if let Row::Pair(a, b, true) = r {
                let y = area.top() + (k as f32 + 0.5) / (n + 1) as f32 * area.height();
                p.rect_filled(Rect::from_min_size(pos2(area.right() - 5.0, y - 1.0), vec2(4.0, 2.0)), 0.0, if b.is_none() { look::RED } else if a.is_none() { look::GREEN } else { look::BLUE });
            }
        }
        out
    }

    #[cfg(test)]
    pub fn ready(&self) -> bool {
        self.got.is_some() && self.rx.is_none()
    }
    #[cfg(test)]
    pub fn sides(&self) -> [String; 2] {
        self.texts.as_ref().unwrap().each_ref().map(|x| x.lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_that_differ() {
        assert_eq!(words("name = models.CharField(max_length=100)", "name = models.CharField(max_length=200, blank=True)"), [vec![35..38], vec![35..50]]);
        assert_eq!(words("import os", "class Имя:"), <[Vec<Range<usize>>; 2]>::default());
    }

    #[test]
    fn folds_what_is_alike() {
        let a: Vec<String> = (0..40).map(|i| i.to_string()).collect();
        let mut b = a.clone();
        b[20] = "x".into();
        b.insert(21, "y".into());
        let h = git::hunks(&a.join("\n"), &b.join("\n"));
        let r = rows(&h, b.len(), &HashSet::new());
        assert_eq!(r[0], Row::Fold(0, 16));
        assert_eq!(r[1..8], [Row::Pair(Some(16), Some(16), false), Row::Pair(Some(17), Some(17), false), Row::Pair(Some(18), Some(18), false), Row::Pair(Some(19), Some(19), false), Row::Pair(Some(20), Some(20), true), Row::Pair(None, Some(21), true), Row::Pair(Some(21), Some(22), false)]);
        assert_eq!(*r.last().unwrap(), Row::Fold(26, 15));
        assert_eq!(rows(&h, b.len(), &HashSet::from([0, 26])).len(), 41);
    }
}
