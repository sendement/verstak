//! A file's text: a rope, any number of carets, undo. Places are counted
//! in characters. Every change goes through `apply`, which also keeps the
//! list of edits the syntax tree needs.

use std::ops::Range;
use std::time::{Duration, Instant};

use ropey::Rope;
use tree_sitter::{InputEdit, Point};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caret {
    pub anchor: usize,
    pub head: usize,
}

impl Caret {
    pub fn at(p: usize) -> Self {
        Caret { anchor: p, head: p }
    }
    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
    pub fn empty(&self) -> bool {
        self.anchor == self.head
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Letters typed one after another are undone together.
    Typing,
    Erasing,
    Other,
}

struct Change {
    at: usize,
    removed: String,
    inserted: String,
}

struct Step {
    changes: Vec<Change>,
    before: Vec<Caret>,
    after: Vec<Caret>,
    kind: Kind,
    when: Instant,
}

/// How an edit moved the lines: `from`..=`to` were touched, `to` is `now`.
#[derive(Clone, Copy, Debug)]
pub struct Shift {
    pub from: usize,
    pub to: usize,
    pub now: usize,
    /// It began before anything the first line says.
    pub head: bool,
    /// It ended after the last line had begun to say something.
    pub tail: bool,
    /// Nothing was put in the place.
    pub gone: bool,
}

pub struct Buffer {
    pub rope: Rope,
    /// Never empty, by place, not overlapping. `main` is the last added.
    pub carets: Vec<Caret>,
    pub main: usize,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// Grows with every change.
    pub rev: u64,
    /// How deep the undo list was when saved (None: that state is gone).
    saved: Option<usize>,
    /// For the syntax tree, taken by it.
    pub edits: Vec<InputEdit>,
    /// For the places to stop at, taken by them.
    pub shifts: Vec<Shift>,
}

impl Buffer {
    pub fn new(text: &str) -> Self {
        Buffer { rope: Rope::from_str(text), carets: vec![Caret::at(0)], main: 0, undo: Vec::new(), redo: Vec::new(), rev: 1, saved: Some(0), edits: Vec::new(), shifts: Vec::new() }
    }

    pub fn len(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn dirty(&self) -> bool {
        self.saved != Some(self.undo.len())
    }

    pub fn mark_saved(&mut self) {
        self.saved = Some(self.undo.len());
        self.break_undo();
    }

    /// What's typed next is undone apart from what was typed before.
    pub fn break_undo(&mut self) {
        if let Some(s) = self.undo.last_mut() {
            s.kind = Kind::Other;
        }
    }

    pub fn caret(&self) -> Caret {
        self.carets[self.main.min(self.carets.len() - 1)]
    }

    /// The caret's line, how many there are, whether it's a single bare caret.
    pub fn place(&self) -> (usize, usize, bool) {
        (self.line_of(self.caret().head), self.lines(), self.carets.len() == 1 && self.caret().empty())
    }

    pub fn slice(&self, r: Range<usize>) -> String {
        self.rope.slice(r).to_string()
    }

    pub fn char(&self, at: usize) -> Option<char> {
        self.rope.get_char(at)
    }

    pub fn before(&self, at: usize) -> Option<char> {
        at.checked_sub(1).and_then(|p| self.rope.get_char(p))
    }

    pub fn line_of(&self, at: usize) -> usize {
        self.rope.char_to_line(at.min(self.len()))
    }

    pub fn lines(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.rope.line_to_char(line.min(self.lines()))
    }

    /// The line's end, before its line break.
    pub fn line_end(&self, line: usize) -> usize {
        if line + 1 < self.lines() { self.rope.line_to_char(line + 1) - 1 } else { self.len() }
    }

    /// The first place in the line that isn't a space.
    pub fn line_indent(&self, line: usize) -> usize {
        let (s, e) = (self.line_start(line), self.line_end(line));
        s + self.rope.slice(s..e).chars().take_while(|c| *c == ' ' || *c == '\t').count()
    }

    pub fn set_carets(&mut self, carets: Vec<Caret>, main: usize) {
        let len = self.len();
        let main_at = carets.get(main).or(carets.last()).map_or(0, |c| c.head.min(len));
        let mut v: Vec<Caret> = carets.into_iter().map(|c| Caret { anchor: c.anchor.min(len), head: c.head.min(len) }).collect();
        v.sort_by_key(|c| (c.range().start, c.range().end));
        let mut out: Vec<Caret> = Vec::with_capacity(v.len().max(1));
        for c in v {
            if let Some(l) = out.last_mut() {
                let (a, b) = (l.range(), c.range());
                if b.start < a.end || a == b || (b.start == a.end && (l.empty() || c.empty())) {
                    let (s, e) = (a.start, a.end.max(b.end));
                    let back = if c.empty() { l.head < l.anchor } else { c.head < c.anchor };
                    *l = if back { Caret { anchor: e, head: s } } else { Caret { anchor: s, head: e } };
                    continue;
                }
            }
            out.push(c);
        }
        if out.is_empty() {
            out.push(Caret::at(0));
        }
        self.main = out.iter().position(|c| c.range().start <= main_at && main_at <= c.range().end).unwrap_or(out.len() - 1);
        self.carets = out;
    }

    pub fn set_caret(&mut self, c: Caret) {
        self.set_carets(vec![c], 0);
    }

    fn point(&self, byte: usize) -> Point {
        let row = self.rope.byte_to_line(byte);
        Point { row, column: byte - self.rope.line_to_byte(row) }
    }

    /// One replacement, told to the syntax tree.
    fn raw(&mut self, r: Range<usize>, with: &str) {
        let (sb, eb) = (self.rope.char_to_byte(r.start), self.rope.char_to_byte(r.end));
        let (sp, ep) = (self.point(sb), self.point(eb));
        let (head, tail) = (r.start <= self.line_indent(sp.row), r.end > self.line_indent(ep.row));
        self.rope.remove(r.clone());
        self.rope.insert(r.start, with);
        let nb = sb + with.len();
        let now = self.rope.byte_to_line(nb);
        if (sp.row, sp.row) != (ep.row, now) {
            self.shifts.push(Shift { from: sp.row, to: ep.row, now, head, tail, gone: with.is_empty() });
        }
        self.edits.push(InputEdit { start_byte: sb, old_end_byte: eb, new_end_byte: nb, start_position: sp, old_end_position: ep, new_end_position: self.point(nb) });
        self.rev += 1;
    }

    /// Replaces the ranges (by place; an overlap is cut off the later one).
    /// Returns where each new text is. The carets go to the new texts' ends.
    pub fn apply(&mut self, mut edits: Vec<(Range<usize>, String)>, kind: Kind) -> Vec<Range<usize>> {
        let len = self.len();
        let mut last = 0;
        for (r, _) in edits.iter_mut() {
            r.start = r.start.clamp(last, len);
            r.end = r.end.clamp(r.start, len);
            last = r.end;
        }
        let before = self.carets.clone();
        let mut changes = Vec::new();
        for (r, with) in edits.iter().rev() {
            if r.is_empty() && with.is_empty() {
                continue;
            }
            changes.push(Change { at: r.start, removed: self.slice(r.clone()), inserted: with.clone() });
            self.raw(r.clone(), with);
        }
        let mut shift = 0isize;
        let mut places = Vec::with_capacity(edits.len());
        for (r, with) in &edits {
            let s = (r.start as isize + shift) as usize;
            let n = with.chars().count();
            places.push(s..s + n);
            shift += n as isize - r.len() as isize;
        }
        if changes.is_empty() {
            return places;
        }
        if self.saved.is_some_and(|s| s > self.undo.len()) {
            self.saved = None;
        }
        self.redo.clear();
        let main = self.main;
        self.set_carets(places.iter().map(|p| Caret::at(p.end)).collect(), main);
        let now = Instant::now();
        // (Not joined over the saved state: it must stay reachable.)
        if kind != Kind::Other
            && self.saved != Some(self.undo.len())
            && let Some(l) = self.undo.last_mut()
            && l.kind == kind
            && l.after == before
            && now - l.when < Duration::from_millis(900)
            && !(kind == Kind::Typing && edits.iter().any(|(_, w)| w.starts_with(char::is_whitespace)))
        {
            l.changes.extend(changes);
            l.when = now;
        } else {
            self.undo.push(Step { changes, before, after: Vec::new(), kind, when: now });
        }
        self.keep_after();
        places
    }

    /// The carets as they're now come back on redo.
    fn keep_after(&mut self) {
        let c = self.carets.clone();
        if let Some(l) = self.undo.last_mut() {
            l.after = c;
        }
    }

    /// Carets set as part of the change just applied.
    pub fn carets_after(&mut self, carets: Vec<Caret>) {
        let main = self.main;
        self.set_carets(carets, main);
        self.keep_after();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop() else { return false };
        for c in s.changes.iter().rev() {
            self.raw(c.at..c.at + c.inserted.chars().count(), &c.removed);
        }
        self.set_carets(s.before.clone(), usize::MAX);
        self.redo.push(s);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(mut s) = self.redo.pop() else { return false };
        for c in &s.changes {
            self.raw(c.at..c.at + c.removed.chars().count(), &c.inserted);
        }
        self.set_carets(s.after.clone(), usize::MAX);
        s.kind = Kind::Other;
        self.undo.push(s);
        true
    }

    /// Letters, digits, _ and $ are one word; other signs another.
    pub fn class(c: char) -> u8 {
        if c == '\n' {
            0
        } else if c.is_whitespace() {
            1
        } else if c.is_alphanumeric() || c == '_' || c == '$' {
            2
        } else {
            3
        }
    }

    pub fn word_left(&self, mut p: usize) -> usize {
        if self.before(p) == Some('\n') {
            return p - 1;
        }
        while self.before(p).is_some_and(|c| Self::class(c) == 1) {
            p -= 1;
        }
        if let Some(k) = self.before(p).map(Self::class).filter(|k| *k > 1) {
            while self.before(p).is_some_and(|c| Self::class(c) == k) {
                p -= 1;
            }
        }
        p
    }

    pub fn word_right(&self, mut p: usize) -> usize {
        if self.char(p) == Some('\n') {
            return p + 1;
        }
        while self.char(p).is_some_and(|c| Self::class(c) == 1) {
            p += 1;
        }
        if let Some(k) = self.char(p).map(Self::class).filter(|k| *k > 1) {
            while self.char(p).is_some_and(|c| Self::class(c) == k) {
                p += 1;
            }
        }
        p
    }

    /// The word (or run of signs) at the place.
    pub fn word_at(&self, p: usize) -> Range<usize> {
        let here = self.char(p).map(Self::class).unwrap_or(0);
        let prev = self.before(p).map(Self::class).unwrap_or(0);
        let k = if here == 2 || prev != 2 { here } else { prev };
        if k == 0 {
            return p..p;
        }
        let (mut s, mut e) = (p, p);
        while self.before(s).is_some_and(|c| Self::class(c) == k) {
            s -= 1;
        }
        while self.char(e).is_some_and(|c| Self::class(c) == k) {
            e += 1;
        }
        s..e
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A small generator: the same run every time.
    pub fn rng(seed: u64) -> impl FnMut(usize) -> usize {
        let mut x = seed | 1;
        move |n| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 11) as usize % n.max(1)
        }
    }

    #[test]
    fn random_edits_undo_to_the_start_and_back() {
        for seed in 1..40 {
            let mut r = rng(seed * 7919);
            let start = "пример <b>x</b>\nlet a = 1;\n\n😀 конец";
            let mut b = Buffer::new(start);
            for _ in 0..60 {
                let n = 1 + r(4);
                let mut cuts: Vec<usize> = (0..n * 2).map(|_| r(b.len() + 1)).collect();
                cuts.sort();
                let edits: Vec<_> = cuts.chunks(2).map(|c| (c[0]..(c[0] + (c[1] - c[0]).min(3)), ["", "a", "ы\n", "{}"][r(4)].to_string())).collect();
                // The same on a plain list of characters.
                let mut plain: Vec<char> = b.rope.chars().collect();
                for (rg, w) in edits.iter().rev() {
                    plain.splice(rg.clone(), w.chars());
                }
                b.apply(edits, [Kind::Typing, Kind::Erasing, Kind::Other][r(3)]);
                assert_eq!(b.rope.to_string(), plain.iter().collect::<String>());
            }
            let end = b.rope.to_string();
            while b.undo() {}
            assert_eq!(b.rope.to_string(), start);
            assert!(!b.dirty());
            while b.redo() {}
            assert_eq!(b.rope.to_string(), end);
        }
    }

    #[test]
    fn saved_state_is_known_after_undo() {
        let mut b = Buffer::new("a");
        b.apply(vec![(1..1, "b".into())], Kind::Typing);
        b.mark_saved();
        assert!(!b.dirty());
        b.apply(vec![(2..2, "c".into())], Kind::Typing);
        assert!(b.dirty());
        b.undo();
        assert_eq!(b.rope.to_string(), "ab");
        assert!(!b.dirty());
        b.undo();
        assert!(b.dirty());
        b.apply(vec![(1..1, "z".into())], Kind::Typing);
        assert!(b.dirty(), "the saved state is gone, the depth is the same");
    }

    #[test]
    fn carets_join() {
        let mut b = Buffer::new("hello world");
        b.set_carets(vec![Caret { anchor: 0, head: 5 }, Caret { anchor: 3, head: 8 }, Caret::at(8), Caret::at(10)], 3);
        assert_eq!(b.carets, vec![Caret { anchor: 0, head: 8 }, Caret::at(10)]);
        assert_eq!(b.main, 1);
        assert_eq!(b.word_at(2), 0..5);
        assert_eq!(b.word_left(11), 6);
    }
}
