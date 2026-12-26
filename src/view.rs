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
use crate::django::testing::St;
use crate::git::Hunk;
use crate::t;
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
    /// Lines kept on top while what they begin goes on: where each is drawn.
    stuck: Vec<(usize, Rect)>,
    /// Pressed on what's picked: from where; it's being carried.
    lift: Option<(Pos2, usize, bool)>,
    /// Where it would be put.
    drop: Option<usize>,
    /// Lines picked by their numbers, from this one.
    rows: Option<usize>,
    /// The places of the word at a resting caret, or of what's picked: for
    /// this state of the text and this place.
    same: Option<((u64, Range<usize>), Vec<Range<usize>>)>,
    /// The sign of a change clicked (which), and where to tell about it.
    pub change: Option<(usize, Pos2)>,
    /// A test's sign clicked: its line.
    pub sign: Option<usize>,
    /// Where places to stop at are, clicked: the line, and with which button.
    pub dot: Option<(usize, bool, Pos2)>,
    /// Scrolled by the line numbers' side, next frame.
    push: f32,
    #[cfg(test)]
    left: f32,
    #[cfg(test)]
    dots_x: f32,
    #[cfg(test)]
    rows_y: (f32, f32),
    /// Done to the text in the next frame, whoever has the focus (from a menu).
    pub todo: Vec<Event>,
    /// Colours by line, for one state of the text.
    colours: (u64, HashMap<(usize, usize), Arc<Vec<Tok>>>),
}

struct Drag {
    from: Range<usize>,
    by: u32,
    /// With Alt, columns: the line and the drawn column it began at.
    column: Option<(usize, usize)>,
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
    /// Lines changed since the last commit.
    pub changes: &'a [Hunk],
    /// Lines on a ground of their own colour (a merge's conflicts).
    pub tints: &'a [(Range<usize>, Color32)],
    /// Tests by the line numbers; None: it's no file of tests.
    pub signs: Option<&'a [Sign]>,
    /// Said after a line's end.
    pub notes: &'a [Note],
    /// Places to stop at; None: there can't be any.
    pub dots: Option<&'a [Dot]>,
    /// The line where it has stopped; false: only called from there.
    pub now: Option<(usize, bool)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub line: usize,
    pub text: String,
    /// An error; else values.
    pub bad: bool,
}

/// A place to stop at, by its line's number.
#[derive(Clone, Debug, PartialEq)]
pub struct Dot {
    pub line: usize,
    pub on: bool,
    /// Code was found there.
    pub sure: bool,
    /// It has a condition.
    pub cond: bool,
    /// It says something instead of stopping.
    pub says: bool,
    pub tip: String,
}

impl Dot {
    pub fn paint(&self, p: &egui::Painter, at: Pos2, r: f32) {
        let red = crate::look::RED;
        let fill = if self.on && self.sure { red } else { Color32::TRANSPARENT };
        let edge = Stroke::new(1.4, if self.on { red } else { red.gamma_multiply(0.6) });
        if self.says {
            let k = r * 1.15;
            p.add(egui::Shape::convex_polygon(vec![at - vec2(0.0, k), at + vec2(k, 0.0), at + vec2(0.0, k), at - vec2(k, 0.0)], fill, edge));
        } else {
            p.circle(at, r, fill, edge);
        }
        if self.cond {
            let col = if fill == red { Color32::WHITE } else { red };
            for y in [-0.28, 0.28] {
                p.hline(at.x - r * 0.5..=at.x + r * 0.5, at.y + y * r, Stroke::new(1.3, col));
            }
        }
    }
}

/// Where it has stopped.
pub const AMBER: Color32 = Color32::from_rgb(240, 180, 60);

/// A test's (or a class's) line, to be run by a click.
#[derive(Clone, Debug, PartialEq)]
pub struct Sign {
    pub line: usize,
    pub st: Option<St>,
    pub tip: String,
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

/// Lines kept on top, at most.
const STUCK: usize = 5;

/// The wheel turned over a notebook's cell while picking in it: for the
/// notebook.
pub fn outer_wheel() -> Id {
    Id::new("outer-wheel")
}

/// Ctrl and the wheel: the font's size, by steps.
pub fn font_steps() -> Id {
    Id::new("font-steps")
}

/// How far the text goes in a 60th of a second with the pointer held past
/// an edge.
fn beyond(at: f32, from: f32, to: f32) -> f32 {
    let speed = |d: f32| (1.0 + d * 0.2).min(60.0);
    if at < from { speed(from - at) } else if at > to { -speed(at - to) } else { 0.0 }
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
        let signs = if cx.signs.is_some() { row } else { 0.0 };
        let gutter = cw * (digits as f32 + 2.5) + signs + if cx.dots.is_some() { row * 0.8 } else { 0.0 };
        let mut whole = ui.available_rect_before_wrap();
        if cx.fit {
            // (Room below for the horizontal bar.)
            whole.set_height(ed.b.lines() as f32 * row + 10.0);
        }
        let area = Rect::from_min_max(pos2(whole.left() + gutter, whole.top()), whole.max);
        self.size = area.size();
        #[cfg(test)]
        {
            self.left = whole.left();
            self.rows_y = (whole.top(), row);
        }
        ui.painter().rect_filled(whole, 6.0, c(cx.scheme.field));

        let focused = ui.memory(|m| m.has_focus(id));
        if focused {
            ui.memory_mut(|m| m.set_focus_lock_filter(id, EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true }));
            self.keys(ui, ed, cx, row);
        }
        for e in std::mem::take(&mut self.todo) {
            self.key(ui, ed, cx, row, e);
        }
        ed.sync();
        self.find_same(ui, ed, focused);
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
            let to = self.revealed(ui, ed, cx, &font, cw, row);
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
        self.keep_lines(ui, ed, cx, whole, area, row, &font, cw);
        if !cx.fit && height > area.height() + 4.0 {
            self.ruler(ui, ed.b, cx, area, row, height);
        }
        self.gutter(ui, ed.b, cx, Rect::from_min_max(whole.min, pos2(area.left(), whole.bottom())), cw, row, &font);
        self.paint_kept(ui, ed, cx, whole, area, row, &font, cw);
        self.numbers(ui, id, ed, Rect::from_min_max(whole.min, pos2(area.left() - cw * 0.5, whole.bottom())), row);
        if let Some(signs) = cx.signs {
            // (Over the numbers' own place too, by its left edge.)
            for k in signs {
                let y = whole.top() + (k.line as f32 + 0.5) * row - self.scroll.y;
                let r = Rect::from_center_size(pos2(whole.left() + 3.0 + row / 2.0, y), Vec2::splat(row));
                if y < whole.top() || y > whole.bottom() || self.stuck.iter().any(|x| x.1.contains(r.center())) {
                    continue;
                }
                let b = ui.interact(r, id.with(("sign", k.line)), Sense::click_and_drag());
                b.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &k.tip));
                let p = ui.painter().with_clip_rect(whole.intersect(ui.clip_rect()));
                if b.hovered() {
                    p.rect_filled(r.shrink(1.0), 4.0, mix(c(cx.scheme.field), c(cx.scheme.text), 0.12));
                    crate::look::state(&p, r.center(), row * 0.62, None, c(cx.scheme.weak), now);
                } else {
                    crate::look::state(&p, r.center(), row * 0.62, k.st, c(cx.scheme.weak), now);
                }
                if b.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(&k.tip).clicked() {
                    self.sign = Some(k.line);
                }
            }
        }
        if let Some(dots) = cx.dots {
            let at = Rect::from_min_size(whole.min + vec2(signs, 0.0), vec2(row * 0.8 + 4.0, whole.height()));
            self.stops(ui, id, cx, dots, at, whole, row, lines);
        }
        if !cx.changes.is_empty() {
            // (Over the numbers' own place, by the text.)
            let r = Rect::from_min_max(whole.min, pos2(area.left(), whole.bottom()));
            if let Some(q) = ui.input(|i| i.pointer.hover_pos()).filter(|q| r.contains(*q) && !self.stuck.iter().any(|x| x.1.contains(*q)))
                && let Some(k) = self.change_at(cx, r, row, q)
            {
                let strip = ui.interact(Rect::from_min_max(pos2(r.right() - 9.0, r.top()), r.max), id.with("changes"), Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::PointingHand);
                if strip.clicked() {
                    self.change = Some((k, pos2(r.right(), r.top() + cx.changes[k].new.end as f32 * row - self.scroll.y)));
                }
            }
        }
        if out.inner.hovered() {
            let turn = ui.input(|i| i.zoom_delta());
            if turn != 1.0 {
                let all = ui.data(|d| d.get_temp::<f32>(font_steps())).unwrap_or(0.0) + turn.ln() * 8.0;
                ui.data_mut(|d| d.insert_temp(font_steps(), all));
            }
        }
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
    fn revealed(&mut self, ui: &Ui, ed: &Ed, cx: &Cx, font: &FontId, cw: f32, row: f32) -> Vec2 {
        let b = &*ed.b;
        let p = b.caret().head;
        let l = b.line_of(p);
        let y = l as f32 * row;
        let mut to = self.scroll;
        let (h, w) = (self.size.y, self.size.x);
        let margin = row * 2.0;
        // (Not under the lines that will be on top.)
        let kept = if cx.fit { 0 } else { ed.s.scopes(b.rope.char_to_byte(b.line_indent(l))).iter().filter(|s| s.0 < l).count().min(self.most(row)) };
        let above = margin.max(kept as f32 * row);
        if self.center && (y < to.y + above || y + row > to.y + h - margin) {
            to.y = y - h / 2.0;
        } else if y - above < to.y {
            to.y = y - above;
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
        let lines: Vec<Line> = (first..last).map(|l| self.line(ui, ed, cx, l, view.x_range(), font, cw)).collect();
        // Under the text, over the line's own shade: what's picked, one shape
        // for a pick, its corners rounded outside and in.
        let under = p.add(egui::Shape::Noop);
        let mut back = Vec::new();
        let mut picks = Vec::new();
        for k in b.carets.iter().filter(|k| !k.empty()) {
            let r = k.range();
            let (a, z) = (b.line_of(r.start), b.line_of(r.end));
            if z < first || a >= last {
                continue;
            }
            let mut rows: Vec<Rect> = Vec::new();
            for l in a.max(first)..=z.min(last - 1) {
                let line = &lines[l - first];
                let (start, end) = (line.start, b.line_end(l));
                let (x0, x1) = (line.x(r.start.max(start) - start, cw), line.x(r.end.min(end) - start, cw) + if r.end > end { row / 2.0 } else { 0.0 });
                if x1 - x0 >= 0.5 {
                    let y = rect.top() + l as f32 * row;
                    rows.push(Rect::from_min_max(pos2(rect.left() + x0, y), pos2(rect.left() + x1, y + row)));
                }
            }
            // (Going on out of sight: not rounded at the edge.)
            if a < first && let Some(r) = rows.first().copied() {
                rows.insert(0, r.translate(vec2(0.0, -row)));
            }
            if z >= last && let Some(r) = rows.last().copied() {
                rows.push(r.translate(vec2(0.0, row)));
            }
            picks.push(egui::Shape::mesh(crate::look::rounded_rows(&rows, (cx.font * 0.32).clamp(2.0, 6.0), c(s.select))));
        }
        let same = mix(field, c(s.text), if s.dark { 0.17 } else { 0.13 });
        for Note { line: l, text, bad } in cx.notes.iter().filter(|n| (first..last).contains(&n.line)) {
            let line = &lines[l - first];
            let x = rect.left() + line.x(b.line_end(*l) - line.start, cw) + cw * 3.0;
            let y = rect.top() + *l as f32 * row;
            if !bad {
                let g = p.layout_no_wrap(text.chars().take(240).collect(), FontId::new(font.size * 0.9, font.family.clone()), mix(field, c(s.weak), 0.85));
                p.galley(pos2(x, y + (row - g.size().y) / 2.0), g, c(s.weak));
                continue;
            }
            let red = crate::look::RED;
            let g = p.layout_no_wrap(text.chars().take(200).collect(), FontId::new(font.size * 0.93, font.family.clone()), if s.dark { mix(red, Color32::WHITE, 0.3) } else { red });
            let r = Rect::from_min_size(pos2(x, y + 1.0), vec2(g.size().x + cw * 1.6, row - 2.0));
            p.rect_filled(r, 4.0, red.gamma_multiply(0.14));
            p.galley(pos2(x + cw * 0.8, r.center().y - g.size().y / 2.0), g, red);
        }
        for (l, line) in (first..last).zip(lines) {
            let y = rect.top() + l as f32 * row;
            let b = &*ed.b;
            let (start, end) = (line.start, b.line_end(l));
            let len = end - start;
            self.width = self.width.max(if line.long { len as f32 * cw } else { line.galley.size().x } + cw * 6.0);
            let band = |a: f32, z: f32| Rect::from_min_max(pos2(rect.left() + a, y), pos2(rect.left() + z, y + row));
            if let Some((_, top)) = cx.now.filter(|n| n.0 == l) {
                back.push(egui::Shape::rect_filled(Rect::from_min_max(pos2(area.left(), y), pos2(area.right(), y + row)), 0.0, if top { AMBER.gamma_multiply(0.20) } else { crate::look::GREEN.gamma_multiply(0.13) }));
            }
            for (_, col) in cx.tints.iter().filter(|x| x.0.contains(&l)) {
                back.push(egui::Shape::rect_filled(Rect::from_min_max(pos2(area.left(), y), pos2(area.right(), y + row)), 0.0, *col));
            }
            if l == main_line && focused && main.empty() && cx.now.is_none_or(|n| n.0 != l) && !cx.tints.iter().any(|x| x.0.contains(&l)) {
                back.push(egui::Shape::rect_filled(Rect::from_min_max(pos2(area.left(), y), pos2(area.right(), y + row)), 0.0, mix(field, c(s.text), 0.045)));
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
            if let Some((_, places)) = &self.same {
                let i = places.partition_point(|f| f.end <= start);
                for f in places[i..].iter().take_while(|f| f.start < end) {
                    back.push(egui::Shape::rect_filled(band(line.x(f.start.max(start) - start, cw), line.x(f.end.min(end) - start, cw)), 3.0, same));
                }
            }
            let i = cx.find.found.partition_point(|f| f.end <= start);
            for f in cx.find.found[i..].iter().take_while(|f| f.start < end) {
                back.push(egui::Shape::rect_filled(band(line.x(f.start.max(start) - start, cw), line.x(f.end.min(end) - start, cw)), 2.0, found));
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
        back.extend(picks);
        p.set(under, egui::Shape::Vec(back));
        // Carried text: where it would go.
        if let Some(at) = self.drop {
            let l = ed.b.line_of(at);
            if (first..last).contains(&l) {
                let line = self.line(ui, ed, cx, l, view.x_range(), font, cw);
                let x = rect.left() + line.x(at - line.start, cw);
                let y = rect.top() + l as f32 * row;
                p.rect_filled(Rect::from_min_max(pos2(x - 1.0, y), pos2(x + 1.0, y + row)), 0.0, c(s.text));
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
        // Changed since the last commit: a strip by the text; gone: a corner.
        let over = ui.input(|i| i.pointer.hover_pos()).filter(|q| rect.contains(*q)).and_then(|q| self.change_at(cx, rect, row, q));
        for (k, h) in cx.changes.iter().enumerate().filter(|(_, h)| h.new.start <= last && h.new.end >= first) {
            let at = |l: usize| rect.top() + l as f32 * row - self.scroll.y;
            let wide = if over == Some(k) { 5.0 } else { 3.0 };
            if h.new.is_empty() {
                let (x, y, w) = (rect.right() - 5.0, at(h.new.start), wide + 2.0);
                p.add(egui::Shape::convex_polygon(vec![pos2(x, y - w), pos2(x + w, y), pos2(x, y + w)], crate::look::RED, Stroke::NONE));
            } else {
                let col = if h.old.is_empty() { crate::look::GREEN } else { crate::look::BLUE };
                p.rect_filled(Rect::from_min_max(pos2(rect.right() - 4.0, at(h.new.start) + 1.0), pos2(rect.right() - 4.0 + wide, at(h.new.end) - 1.0)), 1.0, col);
            }
        }
    }

    /// The strip of places to stop at: a click puts one or takes it away.
    #[allow(clippy::too_many_arguments)]
    fn stops(&mut self, ui: &Ui, id: Id, cx: &Cx, dots: &[Dot], at: Rect, whole: Rect, row: f32, lines: usize) {
        #[cfg(test)]
        {
            self.dots_x = at.center().x;
        }
        let r = ui.interact(at, id.with("stops"), Sense::click());
        // (Not over the lines kept on top.)
        let top = self.stuck.last().map_or(whole.top(), |x| x.1.bottom());
        let p = ui.painter().with_clip_rect(Rect::from_min_max(pos2(whole.left(), top), whole.max).intersect(ui.clip_rect()));
        let y = |l: usize| whole.top() + (l as f32 + 0.5) * row - self.scroll.y;
        let x = at.left() + row * 0.4 + 3.0;
        let size = row * 0.27;
        let line = ui.input(|i| i.pointer.interact_pos()).filter(|q| at.contains(*q) && q.y > top).map(|q| ((q.y - whole.top() + self.scroll.y) / row) as usize).filter(|l| *l < lines);
        let over = line.filter(|_| r.hovered());
        for d in dots {
            d.paint(&p, pos2(x, y(d.line)), size);
        }
        if let Some(l) = over
            && !dots.iter().any(|d| d.line == l)
        {
            p.circle_filled(pos2(x, y(l)), size, crate::look::RED.gamma_multiply(0.35));
        }
        if let Some((l, first)) = cx.now {
            let (k, a) = (row * 0.36, pos2(x, y(l)));
            let col = if first { AMBER } else { crate::look::GREEN };
            let v = [(-1.0, -0.62), (0.15, -0.62), (1.0, 0.0), (0.15, 0.62), (-1.0, 0.62)].map(|(x, y)| a + vec2(x * k, y * k)).to_vec();
            let hit = dots.iter().any(|d| d.line == l && d.on);
            p.add(egui::Shape::convex_polygon(v, if hit { Color32::TRANSPARENT } else { col.gamma_multiply(0.9) }, Stroke::new(1.6, col)));
        }
        if let Some(l) = line
            && (r.clicked() || r.secondary_clicked())
        {
            self.dot = Some((l, r.secondary_clicked(), pos2(at.right(), y(l) + row * 0.6)));
        }
        if let Some(l) = over {
            let tip = dots.iter().find(|d| d.line == l).map_or(t("Остановиться на этой строке (правая кнопка — с условием)", "Stop at this line (right button: with a condition)"), |d| &d.tip);
            r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip);
        }
    }

    #[cfg(test)]
    pub fn dot_at(&self, line: usize) -> Pos2 {
        pos2(self.dots_x, self.rows_y.0 + (line as f32 + 0.5) * self.rows_y.1 - self.scroll.y)
    }

    /// Which change's sign is there.
    fn change_at(&self, cx: &Cx, rect: Rect, row: f32, q: Pos2) -> Option<usize> {
        if q.x < rect.right() - 9.0 {
            return None;
        }
        let y = (q.y - rect.top() + self.scroll.y) / row;
        cx.changes.iter().position(|h| if h.new.is_empty() { (y - h.new.start as f32).abs() < 0.4 } else { y >= h.new.start as f32 && y < h.new.end as f32 })
    }

    #[cfg(test)]
    pub fn kept(&self) -> Vec<usize> {
        self.stuck.iter().map(|x| x.0).collect()
    }
    #[cfg(test)]
    pub fn kept_at(&self, k: usize) -> Pos2 {
        self.stuck[k].1.center()
    }
    #[cfg(test)]
    pub fn numbers_x(&self) -> f32 {
        self.left + 8.0
    }
    #[cfg(test)]
    pub fn same_count(&self) -> usize {
        self.same.as_ref().map_or(0, |x| x.1.len())
    }

    /// How many lines may stay on top.
    fn most(&self, row: f32) -> usize {
        ((self.size.y / row / 4.0) as usize).min(STUCK)
    }

    /// The first lines of what the top line is in: which, and where.
    #[allow(clippy::too_many_arguments)]
    fn keep_lines(&mut self, ui: &Ui, ed: &Ed, cx: &Cx, whole: Rect, area: Rect, row: f32, _font: &FontId, _cw: f32) {
        self.stuck.clear();
        if cx.fit {
            return;
        }
        let _ = ui;
        let top = self.scroll.y;
        let mut last: Option<(usize, usize)> = None;
        while self.stuck.len() < self.most(row) {
            let y = self.stuck.len() as f32 * row;
            let l = ((top + y + 0.5) / row) as usize;
            if l >= ed.b.lines() {
                break;
            }
            let at = ed.b.rope.char_to_byte(ed.b.line_indent(l));
            let next = ed.s.scopes(at).into_iter().find(|s| last.is_none_or(|p| s.0 > p.0 && s.0 <= p.1) && (s.0 as f32) * row < top + y - 0.5 && (s.1 + 1) as f32 * row > top + y + 1.0);
            let Some(n) = next else { break };
            // (Pushed out by what comes after it.)
            let up = ((n.1 + 1) as f32 * row - top - (y + row)).min(0.0);
            let y = area.top() + y + up;
            self.stuck.push((n.0, Rect::from_min_max(pos2(whole.left(), y), pos2(area.right(), y + row))));
            last = Some(n);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_kept(&mut self, ui: &Ui, ed: &Ed, cx: &Cx, whole: Rect, area: Rect, row: f32, font: &FontId, cw: f32) {
        let Some(bottom) = self.stuck.last().map(|x| x.1.bottom()) else { return };
        let s = cx.scheme;
        let p = ui.painter().with_clip_rect(whole.intersect(ui.clip_rect()));
        let text_y = (row - ui.fonts_mut(|f| f.row_height(font))) / 2.0;
        let over = ui.input(|i| i.pointer.hover_pos());
        for i in 0..4 {
            p.hline(whole.x_range(), bottom + 1.0 + i as f32, Stroke::new(1.0, Color32::from_black_alpha(if s.dark { 70 } else { 28 } / (i + 1) as u8)));
        }
        // (The innermost first: one pushed out goes under those over it.)
        for (l, r) in self.stuck.clone().into_iter().rev() {
            let hot = over.is_some_and(|q| r.contains(q));
            p.rect_filled(r, 0.0, mix(c(s.field), c(s.text), if hot { 0.13 } else { 0.07 }));
            let line = self.line(ui, ed, cx, l, egui::Rangef::new(self.scroll.x, self.scroll.x + area.width()), font, cw);
            let inner = p.with_clip_rect(Rect::from_min_max(pos2(area.left(), r.top()), r.max).intersect(p.clip_rect()));
            inner.galley(pos2(area.left() - self.scroll.x + line.skip as f32 * cw, r.top() + text_y), line.galley, c(s.text));
            p.text(pos2(area.left() - cw * 1.5, r.center().y), Align2::RIGHT_CENTER, l + 1, FontId::new(font.size * 0.9, font.family.clone()), mix(c(s.field), c(s.weak), 0.6));
        }
        p.hline(whole.x_range(), bottom, Stroke::new(1.0, mix(c(s.field), c(s.text), 0.18)));
    }

    /// By the scroll bar: where the found, the same words and the problems
    /// are, all over the text.
    fn ruler(&self, ui: &Ui, b: &Buffer, cx: &Cx, area: Rect, row: f32, height: f32) {
        let s = cx.scheme;
        let same = self.same.iter().flat_map(|x| &x.1).map(|r| (r.start, mix(c(s.field), c(s.text), 0.5), 5.0));
        let found = cx.find.found.iter().map(|r| (r.start, c(s.accent), 5.0));
        let marks = cx.marks.iter().map(|m| (m.r.start, m.level.colour(), 7.0));
        let p = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
        let mut last = None;
        for (at, color, wide) in same.take(3000).chain(found.take(3000)).chain(marks.take(3000)) {
            let y = area.top() + 2.0 + (b.line_of(at) as f32 + 0.5) * row / height * (area.height() - 4.0);
            if last == Some((y as i32, color)) {
                continue;
            }
            last = Some((y as i32, color));
            p.rect_filled(Rect::from_min_max(pos2(area.right() - 1.0 - wide, y - 1.0), pos2(area.right() - 1.0, y + 1.0)), 1.0, color);
        }
    }

    /// The line numbers pick lines.
    fn numbers(&mut self, ui: &Ui, id: Id, ed: &mut Ed, rect: Rect, row: f32) {
        let r = ui.interact(rect, id.with("numbers"), Sense::click_and_drag());
        let (pos, pressed, shift) = ui.input(|i| (i.pointer.interact_pos(), i.pointer.primary_pressed(), i.modifiers.shift));
        let Some(pos) = pos else { return };
        if pressed && r.is_pointer_button_down_on() {
            ui.memory_mut(|m| m.request_focus(id));
            if let Some((l, _)) = self.stuck.iter().find(|x| x.1.contains(pos)) {
                ed.b.set_caret(Caret::at(ed.b.line_indent(*l)));
                self.reveal = true;
                return;
            }
        } else if self.rows.is_none() || !r.dragged_by(egui::PointerButton::Primary) {
            self.rows = None;
            return;
        }
        let y = pos.y.clamp(rect.top(), rect.bottom() - 1.0);
        let l = (((y - rect.top() + self.scroll.y) / row) as usize).min(ed.b.lines() - 1);
        let from = *self.rows.get_or_insert(if shift { ed.b.line_of(ed.b.caret().anchor) } else { l });
        let (a, z) = (ed.b.line_start(from.min(l)), ed.b.line_start(from.max(l) + 1));
        ed.b.set_caret(if l < from { Caret { anchor: z, head: a } } else { Caret { anchor: a, head: z } });
        ed.b.break_undo();
        self.goal.clear();
        let d = beyond(pos.y, rect.top(), rect.bottom()) + ui.input(|i| i.smooth_scroll_delta().y);
        if d != 0.0 {
            // (Its next frame scrolls it: the text's area is done with this one.)
            self.push += d;
            ui.ctx().request_repaint();
        }
    }

    /// The word a caret rests on, or what's picked: its other places.
    fn find_same(&mut self, ui: &Ui, ed: &Ed, focused: bool) {
        const REST: f64 = 0.35;
        let b = &*ed.b;
        let k = b.caret();
        let now = ui.input(|i| i.time);
        if self.last_carets != b.carets || !focused || b.carets.len() > 1 || b.rope.len_bytes() > 2_000_000 {
            self.same = None;
            return;
        }
        let r = if k.empty() { b.word_at(k.head) } else { k.range() };
        let key = (b.rev, r.clone());
        if self.same.as_ref().is_some_and(|x| x.0 == key) {
            return;
        }
        self.same = None;
        if r.is_empty() || r.len() > 200 || self.drag.is_some() {
            return;
        }
        if k.empty() && now - self.moved < REST {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(REST - (now - self.moved) + 0.01));
            return;
        }
        let what = b.slice(r.clone());
        let named = what.chars().all(|ch| Buffer::class(ch) == 2);
        let bytes = b.rope.char_to_byte(r.start)..b.rope.char_to_byte(r.end);
        // (A keyword's everywhere; what's picked is asked for.)
        if what.contains('\n') || what.trim().is_empty() || (k.empty() && (!named || what.starts_with(|c: char| c.is_ascii_digit()) || ed.s.colours(&b.rope, bytes).first() == Some(&Tok::Keyword))) {
            self.same = Some((key, Vec::new()));
            return;
        }
        let text = b.rope.to_string();
        let whole = named && b.word_at(r.start) == r;
        let word = |ch: Option<char>| ch.is_some_and(|c| Buffer::class(c) == 2);
        let mut v: Vec<Range<usize>> = Vec::new();
        for (at, _) in text.match_indices(&what) {
            if whole && (word(text[..at].chars().next_back()) || word(text[at + what.len()..].chars().next())) {
                continue;
            }
            let at = b.rope.byte_to_char(at);
            v.push(at..at + r.len());
        }
        if v.len() < 2 {
            v.clear();
        }
        self.same = Some((key, v));
    }

    #[allow(clippy::too_many_arguments)]
    fn mouse(&mut self, ui: &Ui, resp: &egui::Response, ed: &mut Ed, cx: &Cx, rect: Rect, view: Rect, font: &FontId, cw: f32, row: f32) {
        let push = std::mem::take(&mut self.push);
        if push != 0.0 {
            self.turn(ui, vec2(0.0, push), cx.fit);
        }
        let (pos, pressed, right, m, now, still) = ui.input(|i| (i.pointer.interact_pos(), i.pointer.primary_pressed(), i.pointer.secondary_pressed(), i.modifiers, i.time, i.pointer.time_since_last_movement()));
        self.under = None;
        self.drop = None;
        let Some(pos) = pos else { return };
        // On a line kept on top: to it.
        let kept = self.stuck.iter().find(|x| x.1.contains(pos)).map(|x| x.0);
        if let Some(l) = kept.filter(|_| self.drag.is_none() && self.lift.is_none()) {
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if pressed && resp.is_pointer_button_down_on() {
                resp.request_focus();
                ed.b.set_caret(Caret::at(ed.b.line_indent(l)));
                self.goal.clear();
                self.reveal = true;
            }
            return;
        }
        if resp.hovered() {
            let on = self.lift.is_some_and(|l| l.2);
            ui.ctx().set_cursor_icon(if on { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Text });
        }
        // What's in sight, less the lines kept on top.
        let mut seen = ui.clip_rect();
        if let Some((_, r)) = self.stuck.last() {
            seen.min.y = seen.min.y.max(r.bottom());
        }
        let near = pos2(pos.x, if self.drag.is_some() || self.lift.is_some() { pos.y.clamp(seen.top(), (seen.bottom() - 1.0).max(seen.top())) } else { pos.y });
        let place = |me: &mut Self, ed: &Ed| {
            let l = (((near.y - rect.top()) / row).floor().max(0.0) as usize).min(ed.b.lines() - 1);
            let line = me.line(ui, ed, cx, l, view.x_range(), font, cw);
            line.start + line.col(near.x - rect.left(), cw, ed.b.line_end(l) - line.start)
        };
        // (Drawn columns: also past a line's end.)
        let column = |ed: &Ed| ((((near.y - rect.top()) / row).floor().max(0.0) as usize).min(ed.b.lines() - 1), ((near.x - rect.left()) / cw).round().max(0.0) as usize);
        if resp.hovered() && m.command && !m.shift && !m.alt && self.lift.is_none() {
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
        if right && resp.hovered() {
            // For the menu: the caret comes here, unless it's on what's picked.
            resp.request_focus();
            let p = place(self, ed);
            if !ed.b.carets.iter().any(|k| !k.empty() && (k.range().start..=k.range().end).contains(&p)) {
                ed.b.set_caret(Caret::at(p));
                self.goal.clear();
            }
        } else if pressed && resp.is_pointer_button_down_on() && m.command && !m.shift && !m.alt {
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
            let column = (m.alt && n == 1).then(|| column(ed));
            let picked = ed.b.caret().range();
            if n == 1 && !m.any() && ed.b.carets.len() == 1 && picked.start < p && p < picked.end {
                // (On what's picked: it may be carried away.)
                self.lift = Some((pos, p, false));
            } else if m.shift && n == 1 {
                let a = ed.b.caret().anchor;
                let l = ed.b.line_of(a);
                ed.b.set_caret(Caret { anchor: a, head: p });
                self.drag = Some(Drag { from: a..a, by: 1, column: column.map(|_| (l, drawn_col(ed.b, l, a, cx.tab))), keep });
            } else if m.alt && n == 1 && ed.b.carets.len() > 1 && ed.b.carets.contains(&Caret::at(p)) {
                // (Alt with a click on a caret takes it away.)
                let v: Vec<Caret> = ed.b.carets.iter().copied().filter(|c| *c != Caret::at(p)).collect();
                ed.b.set_carets(v, usize::MAX);
            } else {
                let mut v = keep.clone();
                v.push(Caret { anchor: from.start, head: from.end });
                ed.b.set_carets(v, keep.len());
                self.drag = Some(Drag { from, by: n, column, keep });
            }
            ed.b.break_undo();
            self.goal.clear();
        } else if let Some((from, p, on)) = self.lift {
            let on = on || from.distance(pos) > 5.0;
            self.lift = Some((from, p, on));
            if on {
                self.drop = Some(place(self, ed));
                self.follow(ui, pos, seen, cx.fit);
            }
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                (self.lift, self.drop) = (None, None);
            } else if !ui.input(|i| i.pointer.primary_down()) {
                self.lift = None;
                match self.drop.take() {
                    // (Just a click: the caret.)
                    None => ed.b.set_caret(Caret::at(p)),
                    // (By the numbers too: a line's start is easier to hit so.)
                    Some(to) if ui.clip_rect().expand2(vec2(60.0, 6.0)).contains(pos) => ed.carry(ed.b.caret().range(), to, m.command || m.mac_cmd),
                    Some(_) => {}
                }
            }
        } else if resp.dragged_by(egui::PointerButton::Primary)
            && (ui.input(|i| i.pointer.is_decidedly_dragging()) || self.drag.as_ref().is_some_and(|d| d.by > 1))
            && let Some(d) = self.drag.take()
        {
            if let Some(from) = d.column {
                self.pick_column(ed.b, from, column(ed), cx.tab);
            } else {
                let p = place(self, ed);
                let to = Self::unit_at(ed.b, p, d.by);
                let k = if p < d.from.start { Caret { anchor: d.from.end, head: to.start } } else { Caret { anchor: d.from.start, head: to.end.max(d.from.end) } };
                let mut v = d.keep.clone();
                v.push(k);
                ed.b.set_carets(v, d.keep.len());
            }
            self.follow(ui, pos, seen, cx.fit);
            self.drag = Some(d);
        }
        if (self.drag.is_some() || self.lift.is_some()) && resp.is_pointer_button_down_on() {
            // (Scroll areas leave the wheel alone while a button's held.)
            let d = ui.input(|i| i.smooth_scroll_delta());
            if d != Vec2::ZERO {
                self.turn(ui, d, cx.fit);
            }
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            self.drag = None;
        }
    }

    /// Scrolls the text (a cell: what it's in, up and down).
    fn turn(&self, ui: &Ui, d: Vec2, fit: bool) {
        let up = if fit { 0.0 } else { d.y };
        ui.scroll_with_delta_animation(vec2(d.x, up), egui::style::ScrollAnimation::none());
        if fit && d.y != 0.0 {
            let all = ui.data(|m| m.get_temp::<f32>(outer_wheel())).unwrap_or(0.0) + d.y;
            ui.data_mut(|m| m.insert_temp(outer_wheel(), all));
        }
        ui.ctx().request_repaint();
    }

    /// The pointer held past the edge: the text comes, the farther the faster.
    fn follow(&self, ui: &Ui, pos: Pos2, seen: Rect, fit: bool) {
        let dt = ui.input(|i| i.stable_dt).min(0.05);
        let d = vec2(beyond(pos.x, seen.left(), seen.right()), beyond(pos.y, seen.top(), seen.bottom()));
        if d != Vec2::ZERO {
            self.turn(ui, d * dt * 60.0, fit);
        }
    }

    /// The same columns of every line between; lines that end before them
    /// are left out.
    fn pick_column(&mut self, b: &mut Buffer, from: (usize, usize), to: (usize, usize), tab: usize) {
        let (c0, c1) = (from.1.min(to.1), from.1.max(to.1));
        let mut v = Vec::new();
        for l in from.0.min(to.0)..=from.0.max(to.0) {
            let long = drawn_col(b, l, b.line_end(l), tab);
            if long >= c0 && (long > c0 || c0 == c1) {
                let (a, z) = (at_col(b, l, from.1, tab), at_col(b, l, to.1, tab));
                v.push(Caret { anchor: a, head: z });
            }
        }
        if v.is_empty() {
            v.push(Caret::at(b.line_end(to.0)));
        }
        let main = if to.0 < from.0 { 0 } else { v.len() - 1 };
        b.set_carets(v, main);
        b.break_undo();
        self.goal.clear();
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
            self.key(ui, ed, cx, row, e);
        }
    }

    fn key(&mut self, ui: &Ui, ed: &mut Ed, cx: &Cx, row: f32, e: Event) {
        {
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
                            return;
                        }
                        _ => return,
                    }
                }
                _ => return,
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
