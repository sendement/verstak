//! The editor on the screen: only the lines in sight are laid out, however
//! long the file is. Keys and the mouse move the carets here.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use egui::text::{CCursor, LayoutJob, TextFormat};
use egui::{Align2, Color32, Event, EventFilter, FontId, Galley, Id, Key, Pos2, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};
use regex::Regex;

use crate::actions::{Act, Ed, Find};
use crate::buffer::{Buffer, Caret};
use crate::syntax::{Lang, Tok};
use crate::themes::{Scheme, c, mix};

/// Longer lines are laid out by the part in sight only.
const LONG: usize = 2000;

#[derive(Default)]
pub struct View {
    scroll: Vec2,
    size: Vec2,
    /// Bring the main caret into sight.
    pub reveal: bool,
    /// …to the middle, when it's out of it.
    pub center: bool,
    /// Columns the carets keep going up and down.
    goal: Vec<usize>,
    preedit: String,
    /// When the carets last moved (they don't blink right after).
    moved: f64,
    last_carets: Vec<Caret>,
    drag: Option<Drag>,
    clicks: (u32, f64, Pos2),
    width: f32,
    /// Where the main caret was drawn (None: out of sight).
    pub caret_at: Option<Rect>,
    /// The character under a pointer that rests, and its place.
    pub under: Option<(usize, Rect)>,
    /// Ctrl+click: go to where the thing there is made.
    pub jump: Option<usize>,
    /// Colours by line, for one state of the text.
    colours: (u64, HashMap<(usize, usize), Arc<Vec<Tok>>>),
}

struct Drag {
    from: Range<usize>,
    by: u32,
    /// The other carets, kept while a new one is dragged.
    keep: Vec<Caret>,
}

pub struct Cx<'a> {
    pub scheme: &'a Scheme,
    pub font: f32,
    pub unit: &'a str,
    pub tab: usize,
    pub find: &'a Find,
    /// What's wrong, by place.
    pub marks: &'a [Mark],
    /// As high as its text, scrolled by what it's in (a notebook's cell).
    pub fit: bool,
}

/// A place underlined with a wave.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub r: Range<usize>,
    pub level: Level,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Error,
    Warning,
    Note,
}

impl Level {
    pub fn colour(self) -> Color32 {
        match self {
            Level::Error => Color32::from_rgb(235, 85, 75),
            Level::Warning => Color32::from_rgb(222, 160, 50),
            Level::Note => Color32::from_rgb(110, 150, 190),
        }
    }
}

fn wave(p: &egui::Painter, x0: f32, x1: f32, y: f32, color: Color32) {
    let mut pts = Vec::new();
    let mut x = x0;
    while x < x1 + 2.0 {
        pts.push(pos2(x.min(x1), y - if pts.len() % 2 == 0 { 0.0 } else { 2.5 }));
        x += 2.5;
    }
    p.add(egui::Shape::line(pts, Stroke::new(1.2, color)));
}

/// A line's text as drawn.
struct Line {
    start: usize,
    /// First character laid out (a long line's).
    skip: usize,
    galley: Arc<Galley>,
    /// Drawn column of each character (None: the same).
    cols: Option<Vec<usize>>,
    long: bool,
}

impl Line {
    fn x(&self, col: usize, cw: f32) -> f32 {
        if self.long {
            return col as f32 * cw;
        }
        let d = self.cols.as_ref().map_or(col, |m| m[col.min(m.len() - 1)]);
        self.galley.pos_from_cursor(CCursor::new(d)).min.x
    }

    fn col(&self, x: f32, cw: f32, len: usize) -> usize {
        if self.long {
            return ((x / cw).round().max(0.0) as usize).min(len);
        }
        let d = self.galley.cursor_from_pos(vec2(x, self.galley.size().y / 2.0)).index.0;
        match &self.cols {
            None => d.min(len),
            Some(m) => (0..m.len()).min_by_key(|i| m[*i].abs_diff(d)).unwrap_or(0),
        }
    }
}

pub fn colour(s: &Scheme, t: Tok) -> Color32 {
    let w = &s.words;
    c(match t {
        Tok::Text => w[9],
        Tok::Keyword => w[0],
        Tok::Function => w[1],
        Tok::Type => w[2],
        Tok::String => w[3],
        Tok::Number => w[4],
        Tok::Comment => w[5],
        Tok::Attr => w[6],
        Tok::Tag => w[0],
        Tok::Operator => w[8],
    })
}

/// Column as drawn: tabs go to the next stop.
fn drawn_col(b: &Buffer, line: usize, at: usize, tab: usize) -> usize {
    b.rope.slice(b.line_start(line)..at).chars().fold(0, |n, ch| if ch == '\t' { n + tab - n % tab } else { n + 1 })
}

fn at_col(b: &Buffer, line: usize, col: usize, tab: usize) -> usize {
    let (s, e) = (b.line_start(line), b.line_end(line));
    let mut n = 0;
    for (i, ch) in b.rope.slice(s..e).chars().enumerate() {
        if n >= col {
            return s + i;
        }
        n = if ch == '\t' { n + tab - n % tab } else { n + 1 };
    }
    e
}

/// A colour written in CSS's ways.
pub fn css_colour(s: &str) -> Option<Color32> {
    if let Some(h) = s.strip_prefix('#') {
        let v = |i: usize, n: usize| u8::from_str_radix(h.get(i * n..(i + 1) * n)?, 16).ok().map(|x| if n == 1 { x * 17 } else { x });
        return match h.len() {
            3 | 4 => Some(Color32::from_rgb(v(0, 1)?, v(1, 1)?, v(2, 1)?)),
            6 | 8 => Some(Color32::from_rgb(v(0, 2)?, v(1, 2)?, v(2, 2)?)),
            _ => None,
        };
    }
    let (name, args) = s.strip_suffix(')')?.split_once('(')?;
    let n: Vec<(f32, bool)> = args.split([',', ' ', '/']).filter(|p| !p.is_empty()).map(|p| p.trim_end_matches(['%', 'd', 'e', 'g']).parse().ok().map(|v| (v, p.ends_with('%')))).collect::<Option<_>>()?;
    if n.len() < 3 {
        return None;
    }
    let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    if name.starts_with("rgb") {
        let f = |(v, p): (f32, bool)| byte(if p { v / 100.0 } else { v / 255.0 });
        return Some(Color32::from_rgb(f(n[0]), f(n[1]), f(n[2])));
    }
    let (h, s, l) = (n[0].0.rem_euclid(360.0), n[1].0 / 100.0, n[2].0 / 100.0);
    let a = s * l.min(1.0 - l);
    let f = |k: f32| {
        let k = (k + h / 30.0) % 12.0;
        byte(l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0))
    };
    Some(Color32::from_rgb(f(0.0), f(8.0), f(4.0)))
}

impl View {
    pub fn show(&mut self, ui: &mut Ui, id: Id, ed: &mut Ed, cx: &Cx) -> egui::Response {
        let font = FontId::monospace(cx.font);
        let (cw, row) = ui.fonts_mut(|f| (f.glyph_width(&font, '0'), (f.row_height(&font) * 1.3).round()));
        let digits = ed.b.lines().to_string().len().max(3);
        let gutter = cw * (digits as f32 + 2.5);
        let mut whole = ui.available_rect_before_wrap();
        if cx.fit {
            // (Room below for the horizontal bar.)
            whole.set_height(ed.b.lines() as f32 * row + 10.0);
        }
        let area = Rect::from_min_max(pos2(whole.left() + gutter, whole.top()), whole.max);
        self.size = area.size();
        ui.painter().rect_filled(whole, 6.0, c(cx.scheme.field));

        let focused = ui.memory(|m| m.has_focus(id));
        if focused {
            ui.memory_mut(|m| m.set_focus_lock_filter(id, EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true }));
            self.keys(ui, ed, cx, row);
        }
        ed.sync();
        let now = ui.input(|i| i.time);
        if self.last_carets != ed.b.carets {
            self.moved = now;
            self.last_carets = ed.b.carets.clone();
        }
        if self.colours.0 != ed.b.rev {
            self.colours = (ed.b.rev, HashMap::new());
        }

        let lines = ed.b.lines();
        // (Some empty room below the last line.)
        let height = if cx.fit { ed.b.lines() as f32 * row } else { lines as f32 * row + (area.height() - row * 3.0).max(0.0) };
        let mut scroll = egui::ScrollArea::new([true, !cx.fit]).id_salt(id.with("scroll")).auto_shrink(false).scroll_source(egui::scroll_area::ScrollSource { drag: egui::scroll_area::DragScroll::Never, ..Default::default() });
        if std::mem::take(&mut self.reveal) {
            let to = self.revealed(ui, ed.b, cx, &font, cw, row);
            if to != self.scroll {
                scroll = scroll.scroll_offset(to);
            }
            if cx.fit {
                let y = area.top() + ed.b.line_of(ed.b.caret().head) as f32 * row;
                ui.scroll_to_rect(Rect::from_min_max(pos2(area.left(), y - row), pos2(area.left() + 1.0, y + row * 2.0)), None);
            }
        }
        self.center = false;
        self.caret_at = None;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
        let wide = self.width.max(area.width() - 20.0);
        let out = scroll.show_viewport(&mut child, |ui, view| {
            let (rect, _) = ui.allocate_exact_size(vec2(wide, height), Sense::hover());
            let resp = ui.interact(area, id, Sense::click_and_drag());
            // (A long cell is drawn where it's seen.)
            let seen = ui.clip_rect().translate(-rect.min.to_vec2());
            let view = if cx.fit { Rect::from_x_y_ranges(view.x_range(), view.top().max(seen.top())..=view.bottom().min(seen.bottom()).max(view.top())) } else { view };
            self.draw(ui, id, ed, cx, rect, view, area, &font, cw, row, focused);
            self.mouse(ui, &resp, ed, cx, rect, view, &font, cw, row);
            resp
        });
        self.scroll = out.state.offset;
        self.gutter(ui, ed.b, cx, Rect::from_min_max(whole.min, pos2(area.left(), whole.bottom())), cw, row, &font);
        ui.advance_cursor_after_rect(whole);
        out.inner
    }

    fn colours_of(&mut self, ed: &Ed, bytes: Range<usize>) -> Arc<Vec<Tok>> {
        self.colours.1.entry((bytes.start, bytes.end)).or_insert_with(|| Arc::new(ed.s.colours(&ed.b.rope, bytes))).clone()
    }

    /// Lays a line out; of a long one, what's between the two x's.
    #[allow(clippy::too_many_arguments)]
    fn line(&mut self, ui: &Ui, ed: &Ed, cx: &Cx, l: usize, xs: egui::Rangef, font: &FontId, cw: f32) -> Line {
        let (start, end) = (ed.b.line_start(l), ed.b.line_end(l));
        let long = end - start > LONG;
        let (mut from, mut to) = (start, end);
        if long {
            from = start + ((xs.min / cw).max(0.0) as usize).min(end - start);
            to = (from + (xs.span() / cw) as usize + 4).min(end);
        }
        let bytes = ed.b.rope.char_to_byte(from)..ed.b.rope.char_to_byte(to);
        let toks = self.colours_of(ed, bytes);
        let mut job = LayoutJob::default();
        job.wrap.max_width = f32::INFINITY;
        job.break_on_newline = false;
        let mut cols: Option<Vec<usize>> = None;
        let (mut run, mut run_tok) = (String::new(), Tok::Text);
        let (mut n, mut byte) = (0, 0);
        let put = |job: &mut LayoutJob, run: &mut String, t: Tok| {
            if !run.is_empty() {
                job.append(run, 0.0, TextFormat { font_id: font.clone(), color: colour(cx.scheme, t), italics: t == Tok::Comment, ..Default::default() });
                run.clear();
            }
        };
        for (i, ch) in ed.b.rope.slice(from..to).chars().enumerate() {
            let t = toks.get(byte).copied().unwrap_or(Tok::Text);
            byte += ch.len_utf8();
            if t != run_tok {
                put(&mut job, &mut run, run_tok);
                run_tok = t;
            }
            if let Some(m) = &mut cols {
                m.push(n);
            }
            if ch == '\t' && !long {
                cols.get_or_insert_with(|| (0..=i).collect());
                let w = cx.tab - n % cx.tab;
                run.extend(std::iter::repeat_n(' ', w));
                n += w;
            } else {
                run.push(if ch.is_control() { '·' } else { ch });
                n += 1;
            }
        }
        put(&mut job, &mut run, run_tok);
        if job.sections.is_empty() {
            job.append("", 0.0, TextFormat { font_id: font.clone(), ..Default::default() });
        }
        if let Some(m) = &mut cols {
            m.push(n);
        }
        Line { start, skip: from - start, galley: ui.fonts_mut(|f| f.layout_job(job)), cols, long }
    }

    /// Where to scroll for the main caret to be seen.
    fn revealed(&mut self, ui: &Ui, b: &Buffer, cx: &Cx, font: &FontId, cw: f32, row: f32) -> Vec2 {
        let p = b.caret().head;
        let l = b.line_of(p);
        let y = l as f32 * row;
        let mut to = self.scroll;
        let (h, w) = (self.size.y, self.size.x);
        let margin = row * 2.0;
        if self.center && (y < to.y + margin || y + row > to.y + h - margin) {
            to.y = y - h / 2.0;
        } else if y - margin < to.y {
            to.y = y - margin;
        } else if y + row + margin > to.y + h {
            to.y = y + row + margin - h;
        }
        let x = if b.line_end(l) - b.line_start(l) > LONG {
            (p - b.line_start(l)) as f32 * cw
        } else {
            let t: String = b.slice(b.line_start(l)..p).replace('\t', &" ".repeat(cx.tab));
            ui.fonts_mut(|f| f.layout_no_wrap(t, font.clone(), Color32::WHITE)).size().x
        };
        self.width = self.width.max(x + cw * 6.0);
        if x < to.x + cw * 2.0 {
            to.x = x - cw * 6.0;
        } else if x + cw * 4.0 > to.x + w {
            to.x = x + cw * 6.0 - w;
        }
        to.max(Vec2::ZERO)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw(&mut self, ui: &mut Ui, id: Id, ed: &mut Ed, cx: &Cx, rect: Rect, view: Rect, area: Rect, font: &FontId, cw: f32, row: f32, focused: bool) {
        let b = &*ed.b;
        let first = ((view.top() / row).floor().max(0.0) as usize).min(b.lines() - 1);
        let last = ((view.bottom() / row).ceil() as usize).min(b.lines());
        let s = cx.scheme;
        let field = c(s.field);
        let p = ui.painter().clone();
        let main = b.caret();
        let main_line = b.line_of(main.head);
        let found = mix(field, c(s.accent), 0.30);
        let text_y = (row - ui.fonts_mut(|f| f.row_height(font))) / 2.0;
        // The bracket at the caret and its pair.
        let mut pair = None;
        if main.empty() {
            let rope = &b.rope;
            for at in [Some(main.head), main.head.checked_sub(1)].into_iter().flatten() {
                if b.char(at).is_some_and(|ch| "()[]{}".contains(ch))
                    && let Some(o) = ed.s.pair(rope.char_to_byte(at))
                {
                    pair = Some([at, rope.byte_to_char(o)]);
                    break;
                }
            }
        }
        let mut guide = 0;
        for l in first..last {
            let y = rect.top() + l as f32 * row;
            let line = self.line(ui, ed, cx, l, view.x_range(), font, cw);
            let b = &*ed.b;
            let (start, end) = (line.start, b.line_end(l));
            let len = end - start;
            self.width = self.width.max(if line.long { len as f32 * cw } else { line.galley.size().x } + cw * 6.0);
            let band = |a: f32, z: f32| Rect::from_min_max(pos2(rect.left() + a, y), pos2(rect.left() + z, y + row));
            if l == main_line && focused && main.empty() {
                p.rect_filled(Rect::from_min_max(pos2(area.left(), y), pos2(area.right(), y + row)), 0.0, mix(field, c(s.text), 0.045));
            }
            // Indentation's thin lines (an empty line has the last one's).
            if b.line_indent(l) < end {
                guide = drawn_col(b, l, b.line_indent(l), cx.tab);
            }
            let step = if cx.unit.starts_with('\t') { cx.tab } else { cx.unit.len() };
            for g in (0..guide).step_by(step.max(1)) {
                let x = rect.left() + g as f32 * cw + 0.5;
                p.line_segment([pos2(x, y), pos2(x, y + row)], Stroke::new(1.0, mix(field, c(s.text), 0.10)));
            }
            let i = cx.find.found.partition_point(|f| f.end <= start);
            for f in cx.find.found[i..].iter().take_while(|f| f.start < end) {
                p.rect_filled(band(line.x(f.start.max(start) - start, cw), line.x(f.end.min(end) - start, cw)), 2.0, found);
            }
            let i = b.carets.partition_point(|k| k.range().end < start);
            for k in b.carets[i..].iter().take_while(|k| k.range().start <= end) {
                let r = k.range();
                if !r.is_empty() && r.end > start {
                    let (a, z) = (r.start.max(start), r.end.min(end));
                    let tail = if r.end > end { cw * 0.6 } else { 0.0 };
                    p.rect_filled(band(line.x(a - start, cw), line.x(z - start, cw) + tail), 2.0, c(s.select));
                }
            }
            for at in pair.into_iter().flatten().filter(|a| (start..end).contains(a)) {
                p.rect_stroke(band(line.x(at - start, cw), line.x(at + 1 - start, cw)), 2.0, Stroke::new(1.0, mix(field, c(s.text), 0.5)), egui::StrokeKind::Inside);
            }
            p.galley(pos2(rect.left() + line.skip as f32 * cw, y + text_y), line.galley.clone(), c(s.text));
            if ed.s.lang != Lang::Plain && !line.long {
                self.swatches(&p, ed, &line, rect.left(), y, row, cw, len);
            }
            for m in cx.marks.iter().filter(|m| m.r.start <= end && m.r.end >= start) {
                let (a, z) = (m.r.start.max(start), m.r.end.min(end));
                let (x0, x1) = (line.x(a - start, cw), line.x(z - start, cw));
                // (Nothing there, as at a line's end: a sign's width.)
                if m.r.start >= start || z > a {
                    wave(&p, rect.left() + x0, rect.left() + x1.max(x0 + cw * 0.8), y + row - 1.5, m.level.colour());
                }
            }
            let b = &*ed.b;
            let blink = ((ui.input(|i| i.time) - self.moved) % 1.1) < 0.6;
            let i = b.carets.partition_point(|k| k.head.max(k.anchor) < start);
            for k in b.carets[i..].iter().take_while(|k| k.range().start <= end).filter(|k| (start..=end).contains(&k.head)) {
                let x = rect.left() + line.x(k.head - start, cw);
                let r = Rect::from_min_size(pos2(x - 1.0, y + 1.0), vec2(2.0, row - 2.0));
                if *k == main && area.expand(2.0).contains(r.center()) {
                    self.caret_at = Some(r);
                }
                if focused && blink {
                    p.rect_filled(r, 0.0, c(s.accent));
                }
                if *k == main && focused {
                    if !self.preedit.is_empty() {
                        let g = p.layout_no_wrap(self.preedit.clone(), font.clone(), c(s.text));
                        let at = Rect::from_min_size(pos2(x, y), vec2(g.size().x, row));
                        p.rect_filled(at, 0.0, c(s.surface));
                        p.galley(pos2(x, y + text_y), g, c(s.text));
                        p.line_segment([at.left_bottom(), at.right_bottom()], Stroke::new(1.0, c(s.accent)));
                    }
                    ui.output_mut(|o| o.ime = Some(egui::output::IMEOutput { purpose: Default::default(), rect: area, cursor_rect: r, should_interrupt_composition: false }));
                }
            }
        }
        if focused {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
        let _ = id;
    }

    /// Colours named in the line, underlined with themselves.
    #[allow(clippy::too_many_arguments)]
    fn swatches(&self, p: &egui::Painter, ed: &Ed, line: &Line, left: f32, y: f32, row: f32, cw: f32, len: usize) {
        static RE: OnceLock<Regex> = OnceLock::new();
        let re = RE.get_or_init(|| Regex::new(r"#[0-9a-fA-F]{3,8}\b|\b(?:rgb|hsl)a?\([^()]*\)").unwrap());
        let text = ed.b.slice(line.start..line.start + len);
        if !text.contains(['#', '(']) {
            return;
        }
        for m in re.find_iter(&text) {
            let before = &text[..m.start()];
            // (`href="#add"` is a place, `&#123;` a sign, `a#fff` a name.)
            if before.ends_with("href=\"") || before.ends_with("href='") || before.ends_with('&') || before.ends_with(|c: char| c.is_alphanumeric()) {
                continue;
            }
            let Some(col) = css_colour(m.as_str()) else { continue };
            let a = before.chars().count();
            let (x0, x1) = (left + line.x(a, cw), left + line.x(a + m.as_str().chars().count(), cw));
            p.rect_filled(Rect::from_min_max(pos2(x0, y + row - 4.0), pos2(x1, y + row - 1.0)), 1.0, col);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn gutter(&self, ui: &Ui, b: &Buffer, cx: &Cx, rect: Rect, cw: f32, row: f32, font: &FontId) {
        let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let s = cx.scheme;
        p.rect_filled(rect, 6.0, c(s.field));
        let first = (self.scroll.y / row).floor().max(0.0) as usize;
        let last = (((self.scroll.y + rect.height()) / row).ceil() as usize).min(b.lines());
        let here = b.line_of(b.caret().head);
        for l in first..last {
            let y = rect.top() + (l as f32 + 0.5) * row - self.scroll.y;
            let col = if l == here { c(s.text) } else { mix(c(s.field), c(s.weak), 0.6) };
            let (start, end) = (b.line_start(l), b.line_end(l));
            if let Some(m) = cx.marks.iter().filter(|m| (start..=end).contains(&m.r.start)).map(|m| m.level).min() {
                p.circle_filled(pos2(rect.right() - cw * 0.7, y), 2.8, m.colour());
            }
            p.text(pos2(rect.right() - cw * 1.5, y), Align2::RIGHT_CENTER, l + 1, FontId::new(font.size * 0.9, font.family.clone()), col);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn mouse(&mut self, ui: &Ui, resp: &egui::Response, ed: &mut Ed, cx: &Cx, rect: Rect, view: Rect, font: &FontId, cw: f32, row: f32) {
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
        let (pos, pressed, m, now, still) = ui.input(|i| (i.pointer.interact_pos(), i.pointer.primary_pressed(), i.modifiers, i.time, i.pointer.time_since_last_movement()));
        self.under = None;
        let Some(pos) = pos else { return };
        let place = |me: &mut Self, ed: &Ed| {
            let l = (((pos.y - rect.top()) / row).floor().max(0.0) as usize).min(ed.b.lines() - 1);
            let line = me.line(ui, ed, cx, l, view.x_range(), font, cw);
            line.start + line.col(pos.x - rect.left(), cw, ed.b.line_end(l) - line.start)
        };
        if resp.hovered() && m.command && !m.shift && !m.alt {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        const REST: f32 = 0.35;
        if resp.hovered() && !ui.input(|i| i.pointer.any_down()) {
            if still >= REST {
                let p = place(self, ed);
                let l = ed.b.line_of(p);
                // (Over the text itself, not the room after it.)
                let line = self.line(ui, ed, cx, l, view.x_range(), font, cw);
                let x = |p: usize| rect.left() + line.x(p - line.start, cw);
                let p = if p > line.start && x(p) > pos.x { p - 1 } else { p };
                let y = rect.top() + l as f32 * row;
                if p < ed.b.line_end(l) && (y..=y + row).contains(&pos.y) {
                    self.under = Some((p, Rect::from_min_max(pos2(x(p), y), pos2(x(p + 1), y + row))));
                }
            } else {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f32(REST - still + 0.01));
            }
        }
        if pressed && resp.is_pointer_button_down_on() && m.command && !m.shift && !m.alt {
            resp.request_focus();
            let p = place(self, ed);
            ed.b.set_caret(Caret::at(p));
            self.jump = Some(p);
        } else if pressed && resp.is_pointer_button_down_on() {
            resp.request_focus();
            let (n, t, at) = self.clicks;
            let n = if now - t < 0.4 && at.distance(pos) < 5.0 { n % 3 + 1 } else { 1 };
            self.clicks = (n, now, pos);
            let p = place(self, ed);
            let from = Self::unit_at(ed.b, p, n);
            let keep = if m.alt { ed.b.carets.clone() } else { Vec::new() };
            if m.shift && n == 1 {
                let a = ed.b.caret().anchor;
                ed.b.set_caret(Caret { anchor: a, head: p });
                self.drag = Some(Drag { from: a..a, by: 1, keep });
            } else if m.alt && n == 1 && ed.b.carets.len() > 1 && ed.b.carets.contains(&Caret::at(p)) {
                // (Alt with a click on a caret takes it away.)
                let v: Vec<Caret> = ed.b.carets.iter().copied().filter(|c| *c != Caret::at(p)).collect();
                ed.b.set_carets(v, usize::MAX);
            } else {
                let mut v = keep.clone();
                v.push(Caret { anchor: from.start, head: from.end });
                ed.b.set_carets(v, keep.len());
                self.drag = Some(Drag { from, by: n, keep });
            }
            ed.b.break_undo();
            self.goal.clear();
        } else if resp.dragged_by(egui::PointerButton::Primary)
            && ui.input(|i| i.pointer.is_decidedly_dragging())
            && let Some(d) = self.drag.take()
        {
            let p = place(self, ed);
            let to = Self::unit_at(ed.b, p, d.by);
            let k = if p < d.from.start { Caret { anchor: d.from.end, head: to.start } } else { Caret { anchor: d.from.start, head: to.end.max(d.from.end) } };
            let mut v = d.keep.clone();
            v.push(k);
            ed.b.set_carets(v, d.keep.len());
            if !ui.clip_rect().contains(pos) {
                self.reveal = true;
                ui.ctx().request_repaint();
            }
            self.drag = Some(d);
        }
        if resp.drag_stopped() {
            self.drag = None;
        }
    }

    /// The place itself, its word, its line.
    fn unit_at(b: &Buffer, p: usize, clicks: u32) -> Range<usize> {
        match clicks {
            2 => b.word_at(p),
            3 => {
                let l = b.line_of(p);
                b.line_start(l)..b.line_start(l + 1)
            }
            _ => p..p,
        }
    }

    fn keys(&mut self, ui: &Ui, ed: &mut Ed, cx: &Cx, row: f32) {
        let events = ui.input(|i| i.filtered_events(&EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true }));
        for e in events {
            let mut keep_goal = false;
            match e {
                Event::Text(t) => ed.typed(&t),
                Event::Paste(t) => {
                    let whole = ui.data(|d| d.get_temp::<String>(Id::new("line-copied"))).is_some_and(|l| l == t);
                    ed.paste(&t, whole);
                }
                Event::Copy | Event::Cut => {
                    let cut = matches!(e, Event::Cut);
                    let whole = ed.b.carets.iter().all(Caret::empty);
                    let (was, main) = (ed.b.carets.clone(), ed.b.main);
                    if whole {
                        ed.act(Act::SelectLine);
                    }
                    let mut t = ed.b.carets.iter().map(|k| ed.b.slice(k.range())).collect::<Vec<_>>().join(if whole { "" } else { "\n" });
                    if whole && !t.ends_with('\n') {
                        t.push('\n');
                    }
                    ui.data_mut(|d| d.insert_temp(Id::new("line-copied"), if whole { t.clone() } else { String::new() }));
                    ui.ctx().copy_text(t);
                    if cut {
                        if whole { ed.act(Act::DeleteLine) } else { ed.erase(false, false) }
                    } else if whole {
                        ed.b.set_carets(was, main);
                    }
                }
                Event::Ime(egui::ImeEvent::Preedit { text, .. }) => self.preedit = text,
                Event::Ime(egui::ImeEvent::Commit(t)) => {
                    self.preedit.clear();
                    ed.typed(&t);
                }
                Event::Key { key, pressed: true, modifiers: m, .. } => {
                    let shift = m.shift;
                    let page = ((self.size.y / row) as usize).saturating_sub(2).max(1) as isize;
                    match key {
                        Key::Enter if !m.command && !m.alt => ed.enter(),
                        Key::Tab if !m.command && !m.alt => {
                            if shift { ed.act(Act::Outdent) } else { ed.tab() }
                        }
                        Key::Backspace if !m.alt => ed.erase(false, m.command),
                        Key::Delete if !m.alt => ed.erase(true, m.command),
                        Key::Escape => {
                            let k = ed.b.caret();
                            ed.b.set_caret(if ed.b.carets.len() > 1 { k } else { Caret::at(k.head) });
                        }
                        Key::ArrowLeft | Key::ArrowRight if !m.alt => {
                            let left = key == Key::ArrowLeft;
                            self.go(ed.b, shift, |b, k| match (left, m.command) {
                                (_, false) if !k.empty() && !shift => if left { k.range().start } else { k.range().end },
                                (true, true) => b.word_left(k.head),
                                (false, true) => b.word_right(k.head),
                                (true, false) => k.head.saturating_sub(1),
                                (false, false) => k.head + 1,
                            });
                        }
                        Key::Home if m.command => self.go(ed.b, shift, |_, _| 0),
                        Key::End if m.command => self.go(ed.b, shift, |b, _| b.len()),
                        Key::Home => self.go(ed.b, shift, |b, k| {
                            let l = b.line_of(k.head);
                            if k.head == b.line_indent(l) { b.line_start(l) } else { b.line_indent(l) }
                        }),
                        Key::End => self.go(ed.b, shift, |b, k| b.line_end(b.line_of(k.head))),
                        Key::ArrowUp | Key::ArrowDown | Key::PageUp | Key::PageDown if !m.alt && !m.command => {
                            let d = match key {
                                Key::ArrowUp => -1,
                                Key::ArrowDown => 1,
                                Key::PageUp => -page,
                                _ => page,
                            };
                            self.vertical(ed.b, d, shift, cx.tab);
                            keep_goal = true;
                        }
                        Key::ArrowUp | Key::ArrowDown if m.command && !m.alt && !shift => {
                            // Scrolls, the carets stay.
                            ui.scroll_with_delta(vec2(0.0, if key == Key::ArrowUp { row } else { -row }));
                            continue;
                        }
                        _ => continue,
                    }
                }
                _ => continue,
            }
            if !keep_goal {
                self.goal.clear();
            }
            self.reveal = true;
        }
    }

    fn go(&mut self, b: &mut Buffer, select: bool, to: impl Fn(&Buffer, Caret) -> usize) {
        let v = b
            .carets
            .iter()
            .map(|k| {
                let head = to(b, *k).min(b.len());
                Caret { anchor: if select { k.anchor } else { head }, head }
            })
            .collect();
        b.set_carets(v, b.main);
        b.break_undo();
    }

    fn vertical(&mut self, b: &mut Buffer, by: isize, select: bool, tab: usize) {
        if self.goal.len() != b.carets.len() {
            self.goal = b.carets.iter().map(|k| drawn_col(b, b.line_of(k.head), k.head, tab)).collect();
        }
        let last = b.lines() as isize - 1;
        let v = b
            .carets
            .iter()
            .zip(&self.goal)
            .map(|(k, col)| {
                let l = b.line_of(k.head) as isize + by;
                let head = if l < 0 { 0 } else if l > last { b.len() } else { at_col(b, l as usize, *col, tab) };
                Caret { anchor: if select { k.anchor } else { head }, head }
            })
            .collect();
        b.set_carets(v, b.main);
        b.break_undo();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_colours() {
        assert_eq!(css_colour("#f00"), Some(Color32::from_rgb(255, 0, 0)));
        assert_eq!(css_colour("#0080ffcc"), Some(Color32::from_rgb(0, 128, 255)));
        assert_eq!(css_colour("#12345"), None);
        assert_eq!(css_colour("rgb(255, 0 10)"), Some(Color32::from_rgb(255, 0, 10)));
        assert_eq!(css_colour("hsl(120deg 100% 50% / 0.5)"), Some(Color32::from_rgb(0, 255, 0)));
        assert_eq!(css_colour("rgb(var(--x))"), None);
    }
}
