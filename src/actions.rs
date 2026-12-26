//! What typing and the editor's commands do to the text, at every caret.

use std::ops::Range;

use regex::Regex;

use crate::buffer::{Buffer, Caret, Kind};
use crate::emmet;
use crate::syntax::{Lang, Syntax};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Undo,
    Redo,
    SelectAll,
    SelectLine,
    Comment,
    Duplicate,
    DeleteLine,
    MoveUp,
    MoveDown,
    NextSame,
    AllSame,
    CaretUp,
    CaretDown,
    Grow,
    Indent,
    Outdent,
    LineBelow,
    Upper,
    Lower,
}

/// One caret's change: what's replaced, with what, and the caret after it
/// (from the replaced place's start).
struct One {
    r: Range<usize>,
    with: String,
    anchor: usize,
    head: usize,
}

impl One {
    fn new(r: Range<usize>, with: impl Into<String>) -> Self {
        let with = with.into();
        let n = with.chars().count();
        One { r, with, anchor: n, head: n }
    }
    fn caret(mut self, p: usize) -> Self {
        (self.anchor, self.head) = (p, p);
        self
    }
}

pub struct Ed<'a> {
    pub b: &'a mut Buffer,
    pub s: &'a mut Syntax,
    /// One step of indentation.
    pub unit: &'a str,
}

impl Ed<'_> {
    /// The tree as the text is now.
    pub fn sync(&mut self) {
        let e = std::mem::take(&mut self.b.edits);
        self.s.update(&self.b.rope, e);
    }

    fn each(&mut self, kind: Kind, f: impl Fn(&Self, Caret) -> One) {
        let ones: Vec<One> = self.b.carets.iter().map(|c| f(self, *c)).collect();
        let rev = self.b.rev;
        let carets: Vec<(usize, usize)> = ones.iter().map(|o| (o.anchor, o.head)).collect();
        let at = self.b.apply(ones.into_iter().map(|o| (o.r, o.with)).collect(), kind);
        let carets: Vec<Caret> = at.iter().zip(carets).map(|(p, (a, h))| Caret { anchor: p.start + a, head: p.start + h }).collect();
        if self.b.rev != rev {
            self.b.carets_after(carets);
        } else {
            let m = self.b.main;
            self.b.set_carets(carets, m);
        }
        self.sync();
    }

    fn lang(&self, at: usize) -> Lang {
        self.s.lang_at(self.b.rope.char_to_byte(at))
    }

    pub fn insert(&mut self, text: &str) {
        self.each(Kind::Other, |_, c| One::new(c.range(), text));
    }

    /// A piece for each caret, when there are as many.
    pub fn paste(&mut self, text: &str, whole_line: bool) {
        let text = text.replace("\r\n", "\n");
        let parts: Vec<&str> = text.strip_suffix('\n').unwrap_or(&text).split('\n').collect();
        if whole_line && self.b.carets.iter().all(Caret::empty) {
            // (A line copied without a selection goes in above.)
            let carets = self.b.carets.clone();
            let n = text.chars().count();
            let mut lines: Vec<usize> = carets.iter().map(|c| self.b.line_of(c.head)).collect();
            lines.dedup();
            let edits = lines.iter().map(|l| (self.b.line_start(*l)..self.b.line_start(*l), text.clone())).collect();
            let after = carets.iter().map(|c| c.head + n * (1 + lines.iter().position(|l| *l == self.b.line_of(c.head)).unwrap_or(0))).map(Caret::at).collect();
            self.b.apply(edits, Kind::Other);
            self.b.carets_after(after);
            self.sync();
        } else if self.b.carets.len() > 1 && parts.len() == self.b.carets.len() {
            let i = std::cell::Cell::new(0);
            self.each(Kind::Other, |_, c| {
                i.set(i.get() + 1);
                One::new(c.range(), parts[i.get() - 1])
            });
        } else {
            self.insert(&text);
        }
    }

    pub fn typed(&mut self, text: &str) {
        let mut it = text.chars();
        let (Some(ch), None) = (it.next(), it.next()) else { return self.insert(text) };
        self.each(Kind::Typing, |e, c| e.type_one(c, ch));
    }

    fn type_one(&self, c: Caret, ch: char) -> One {
        let r = c.range();
        let p = r.start;
        let plain = One::new(r.clone(), ch);
        let lang = self.lang(p);
        let close = match ch {
            '(' => ')',
            '[' => ']',
            '{' => '}',
            '"' | '\'' | '`' => ch,
            _ => '\0',
        };
        if close != '\0' && !c.empty() {
            let inside = self.b.slice(r.clone());
            let n = r.len();
            let mut o = One::new(r, format!("{ch}{inside}{close}"));
            (o.anchor, o.head) = if c.head < c.anchor { (n + 1, 1) } else { (1, n + 1) };
            return o;
        }
        if !c.empty() {
            return plain;
        }
        let (prev, next) = (self.b.before(p), self.b.char(p));
        if matches!(ch, ')' | ']' | '}' | '"' | '\'' | '`') && next == Some(ch) && prev != Some('\\') {
            return One::new(p..p, "").caret(1);
        }
        if ch == '}' || ch == ']' || ch == ')' {
            // Alone on its line: one step back.
            let ls = self.b.line_start(self.b.line_of(p));
            let lead = self.b.slice(ls..p);
            if !lead.is_empty() && lead.chars().all(char::is_whitespace) {
                let cut = lead.strip_suffix(self.unit).map_or(0, |_| self.unit.chars().count());
                return One::new(p - cut..p, ch);
            }
        }
        if close != '\0' {
            let room = next.is_none_or(|n| n.is_whitespace() || ")]},;:>".contains(n) || n == '<');
            let quote = close == ch;
            let ok = if !quote {
                room
            } else if lang == Lang::Html {
                ch != '`' && prev == Some('=') && room
            } else {
                room && lang != Lang::Plain && !prev.is_some_and(|p| Buffer::class(p) == 2 || p == ch || p == '\\') && !self.s.in_text(self.b.rope.char_to_byte(p))
            };
            if ok {
                return One::new(r, format!("{ch}{close}")).caret(1);
            }
        }
        if ch == '>'
            && matches!(lang, Lang::Html | Lang::Js | Lang::Tsx)
            && let Some(tag) = self.open_tag(p, lang)
        {
            return One::new(r, format!("></{tag}>")).caret(1);
        }
        plain
    }

    /// The tag whose `<name …` ends at the place, if it needs closing.
    fn open_tag(&self, p: usize, lang: Lang) -> Option<String> {
        let from = p.saturating_sub(3000);
        let t: Vec<char> = self.b.rope.slice(from..p).chars().collect();
        let mut i = t.len();
        let mut quote = None;
        let mut braces = 0;
        loop {
            i = i.checked_sub(1)?;
            match (t[i], quote) {
                (c, Some(q)) if c == q => quote = None,
                (_, Some(_)) => {}
                (c @ ('"' | '\''), None) => quote = Some(c),
                ('}', None) => braces += 1,
                ('{', None) => braces -= 1,
                ('>', None) if braces == 0 => return None,
                ('<', None) if braces == 0 => break,
                _ => {}
            }
            if braces < 0 {
                return None;
            }
        }
        let name: String = t[i + 1..].iter().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.')).collect();
        let last = t.last()?;
        let before = i.checked_sub(1).map(|k| t[k]);
        // (`Array<string` is a type, `a < b` a comparison.)
        let code = lang != Lang::Html && before.is_some_and(|c| Buffer::class(c) == 2);
        (!code && name.starts_with(|c: char| c.is_ascii_alphabetic()) && *last != '/' && *last != '=' && !emmet::is_void(&name)).then_some(name)
    }

    pub fn enter(&mut self) {
        self.each(Kind::Other, |e, c| {
            let r = c.range();
            let p = r.start;
            let l = e.b.line_of(p);
            let lead = e.b.slice(e.b.line_start(l)..e.b.line_indent(l).min(p));
            let (prev, next) = (e.b.before(p), e.b.char(r.end));
            let split = matches!((prev, next), (Some('{'), Some('}')) | (Some('('), Some(')')) | (Some('['), Some(']'))) || (prev == Some('>') && next == Some('<') && e.b.char(r.end + 1) == Some('/'));
            let py = e.lang(p) == Lang::Python && !e.s.in_text(e.b.rope.char_to_byte(p));
            let deeper = split || matches!(prev, Some('{' | '(' | '[')) || (py && prev == Some(':'));
            // (Python: nothing more comes after these in their block.)
            let word = e.b.slice(e.b.line_indent(l).min(p)..p);
            let over = py && !deeper && ["return", "pass", "break", "continue", "raise"].contains(&word.split_whitespace().next().unwrap_or(""));
            let lead = if over && !word.ends_with([',', '\\']) { lead.strip_suffix(e.unit).unwrap_or(&lead).to_string() } else { lead };
            let mut s = format!("\n{lead}{}", if deeper { e.unit } else { "" });
            let at = s.chars().count();
            if split {
                s += &format!("\n{lead}");
            }
            One::new(r, s).caret(at)
        });
    }

    pub fn erase(&mut self, forward: bool, word: bool) {
        self.each(Kind::Erasing, |e, c| {
            let r = c.range();
            if !r.is_empty() {
                return One::new(r, "");
            }
            let p = r.start;
            let to = match (forward, word) {
                (true, true) => e.b.word_right(p),
                (true, false) => (p + 1).min(e.b.len()),
                (false, true) => e.b.word_left(p),
                (false, false) => {
                    if matches!((e.b.before(p), e.b.char(p)), (Some('('), Some(')')) | (Some('['), Some(']')) | (Some('{'), Some('}')) | (Some('"'), Some('"')) | (Some('\''), Some('\'')) | (Some('`'), Some('`'))) {
                        return One::new(p - 1..p + 1, "");
                    }
                    // Spaces before the line's text go by steps.
                    let ls = e.b.line_start(e.b.line_of(p));
                    let n = e.unit.len();
                    if e.unit.starts_with(' ') && p > ls && e.b.rope.slice(ls..p).chars().all(|c| c == ' ') { p - 1 - (p - ls - 1) % n } else { p.saturating_sub(1) }
                }
            };
            One::new(p.min(to)..p.max(to), "")
        });
    }

    /// Tab: an Emmet abbreviation, the lines' indentation, or spaces.
    pub fn tab(&mut self) {
        let c = self.b.caret();
        if self.b.carets.iter().any(|c| self.b.line_of(c.anchor) != self.b.line_of(c.head)) {
            return self.act(Act::Indent);
        }
        if c.empty() && self.b.carets.len() == 1 && self.expand(c.head) {
            return;
        }
        self.each(Kind::Other, |e, c| {
            let p = c.range().start;
            if e.unit.starts_with('\t') {
                return One::new(c.range(), "\t");
            }
            let n = e.unit.len();
            let col = p - e.b.line_start(e.b.line_of(p));
            One::new(c.range(), " ".repeat(n - col % n))
        });
    }

    pub fn expand(&mut self, p: usize) -> bool {
        let lang = self.lang(p);
        let jsx = matches!(lang, Lang::Js | Lang::Tsx);
        if !(lang == Lang::Html || jsx) || self.s.in_text(self.b.rope.char_to_byte(p)) {
            return false;
        }
        let l = self.b.line_of(p);
        let line = self.b.slice(self.b.line_start(l)..p);
        let Some(a) = emmet::before(&line) else { return false };
        // (In scripts `a.b` is code: only what stands alone on its line
        // and can't be code.)
        if jsx && (line.trim() != a || !(a.contains(['>', '*', '{']) || a.starts_with('.') || !a.contains(['.', '(', '+', '[']))) {
            return false;
        }
        // Not inside a tag.
        if lang == Lang::Html && line.rfind('<').is_some_and(|o| !line[o..].contains('>')) {
            return false;
        }
        let Some((text, at)) = emmet::expand(a, self.unit, jsx) else { return false };
        let lead: String = line.chars().take_while(|c| c.is_whitespace()).collect();
        let head: String = text.chars().take(at).collect();
        let at = at + head.matches('\n').count() * lead.chars().count();
        let text = text.replace('\n', &format!("\n{lead}"));
        let n = a.chars().count();
        self.each(Kind::Other, |_, _| One::new(p - n..p, text.clone()).caret(at));
        true
    }

    /// Lines with carets or selections in them, joined where they touch.
    fn blocks(&self) -> Vec<Range<usize>> {
        let mut v: Vec<Range<usize>> = Vec::new();
        for c in &self.b.carets {
            let r = c.range();
            let a = self.b.line_of(r.start);
            let mut z = self.b.line_of(r.end);
            // (A selection up to a line's start leaves that line out.)
            if z > a && r.end == self.b.line_start(z) {
                z -= 1;
            }
            match v.last_mut() {
                Some(l) if a <= l.end => l.end = l.end.max(z + 1),
                _ => v.push(a..z + 1),
            }
        }
        v
    }

    /// Edits that leave the carets by their text.
    pub fn around_carets(&mut self, edits: Vec<(Range<usize>, String)>) {
        let moved = |p: usize| {
            let mut d = 0isize;
            for (r, w) in &edits {
                let n = w.chars().count();
                if r.end <= p {
                    d += n as isize - r.len() as isize;
                } else if r.start < p {
                    d += r.start as isize + n.min(p - r.start) as isize - p as isize;
                }
            }
            (p as isize + d) as usize
        };
        let carets = self.b.carets.iter().map(|c| Caret { anchor: moved(c.anchor), head: moved(c.head) }).collect();
        let rev = self.b.rev;
        self.b.apply(edits, Kind::Other);
        if self.b.rev != rev {
            self.b.carets_after(carets);
        }
        self.sync();
    }

    pub fn act(&mut self, a: Act) {
        match a {
            Act::Undo => {
                self.b.undo();
                self.sync();
            }
            Act::Redo => {
                self.b.redo();
                self.sync();
            }
            Act::SelectAll => self.b.set_caret(Caret { anchor: 0, head: self.b.len() }),
            Act::SelectLine => {
                let v = self.b.carets.iter().map(|c| c.range()).map(|r| Caret { anchor: self.b.line_start(self.b.line_of(r.start)), head: self.b.line_start(self.b.line_of(r.end) + 1) }).collect();
                self.b.set_carets(v, self.b.main);
            }
            Act::Comment => self.comment(),
            Act::Duplicate => {
                let edits = self
                    .blocks()
                    .into_iter()
                    .map(|l| {
                        let (s, e) = (self.b.line_start(l.start), self.b.line_end(l.end - 1));
                        (s..s, self.b.slice(s..e) + "\n")
                    })
                    .collect();
                self.around_carets(edits);
            }
            Act::DeleteLine => {
                let edits = self
                    .blocks()
                    .into_iter()
                    .map(|l| {
                        let (mut s, e) = (self.b.line_start(l.start), self.b.line_start(l.end));
                        if l.end >= self.b.lines() && s > 0 {
                            s -= 1;
                        }
                        (s..e, String::new())
                    })
                    .collect();
                self.b.apply(edits, Kind::Other);
                self.sync();
            }
            Act::MoveUp | Act::MoveDown => self.move_lines(a == Act::MoveUp),
            Act::Indent => {
                let mut edits = Vec::new();
                for l in self.blocks().into_iter().flatten() {
                    let s = self.b.line_start(l);
                    if s < self.b.line_end(l) {
                        edits.push((s..s, self.unit.to_string()));
                    }
                }
                self.around_carets(edits);
            }
            Act::Outdent => {
                let mut edits = Vec::new();
                for l in self.blocks().into_iter().flatten() {
                    let s = self.b.line_start(l);
                    let n = if self.b.char(s) == Some('\t') { 1 } else { (self.b.line_indent(l) - s).min(self.unit.len().max(2)) };
                    if n > 0 {
                        edits.push((s..s + n, String::new()));
                    }
                }
                self.around_carets(edits);
            }
            Act::LineBelow => {
                let v = self.b.carets.iter().map(|c| Caret::at(self.b.line_end(self.b.line_of(c.head)))).collect();
                self.b.set_carets(v, self.b.main);
                self.enter();
            }
            Act::Upper | Act::Lower => {
                // (Of a caret alone, its word; what's picked stays picked.)
                let v: Vec<Range<usize>> = self.b.carets.iter().map(|c| if c.empty() { self.b.word_at(c.head) } else { c.range() }).collect();
                let edits: Vec<(Range<usize>, String)> = v
                    .into_iter()
                    .map(|r| {
                        let s = self.b.slice(r.clone());
                        (r, if a == Act::Upper { s.to_uppercase() } else { s.to_lowercase() })
                    })
                    .collect();
                if edits.iter().any(|(r, s)| self.b.slice(r.clone()) != *s) {
                    let at = self.b.apply(edits, Kind::Other);
                    self.b.carets_after(at.into_iter().map(|r| Caret { anchor: r.start, head: r.end }).collect());
                    self.sync();
                }
            }
            Act::NextSame | Act::AllSame => self.same(a == Act::AllSame),
            Act::CaretUp | Act::CaretDown => {
                let up = a == Act::CaretUp;
                let from = if up { self.b.carets[0] } else { *self.b.carets.last().unwrap() };
                let l = self.b.line_of(from.head);
                let col = from.head - self.b.line_start(l);
                let to = if up { l.checked_sub(1) } else { Some(l + 1).filter(|l| *l < self.b.lines()) };
                if let Some(to) = to {
                    let p = (self.b.line_start(to) + col).min(self.b.line_end(to));
                    self.add(Caret::at(p));
                }
            }
            Act::Grow => {
                let v = self
                    .b
                    .carets
                    .iter()
                    .map(|c| {
                        let r = c.range();
                        let w = self.b.word_at(r.start);
                        if r.is_empty() && !w.is_empty() && self.b.char(w.start).is_some_and(|c| Buffer::class(c) == 2) {
                            return Caret { anchor: w.start, head: w.end };
                        }
                        let rope = &self.b.rope;
                        match self.s.around(rope.char_to_byte(r.start)..rope.char_to_byte(r.end)) {
                            Some(x) => Caret { anchor: rope.byte_to_char(x.start), head: rope.byte_to_char(x.end) },
                            None => *c,
                        }
                    })
                    .collect();
                self.b.set_carets(v, self.b.main);
            }
        }
    }

    /// What's picked goes (or is copied) to the place.
    pub fn carry(&mut self, r: Range<usize>, to: usize, copy: bool) {
        if !copy && (r.start..=r.end).contains(&to) {
            return;
        }
        let text = self.b.slice(r.clone());
        let mut edits = vec![(to..to, text)];
        if !copy {
            edits.push((r.clone(), String::new()));
            edits.sort_by_key(|e| e.0.start);
        }
        let i = edits.iter().position(|e| !e.1.is_empty()).unwrap_or(0);
        let at = self.b.apply(edits, Kind::Other)[i].clone();
        self.b.carets_after(vec![Caret { anchor: at.start, head: at.end }]);
        self.sync();
    }

    pub fn add(&mut self, c: Caret) {
        let mut v = self.b.carets.clone();
        v.push(c);
        let n = v.len() - 1;
        self.b.set_carets(v, n);
    }

    fn same(&mut self, all: bool) {
        let c = self.b.caret();
        if c.empty() {
            let w = self.b.word_at(c.head);
            if w.is_empty() {
                return;
            }
            let v = self.b.carets.iter().map(|c| if c.empty() { self.b.word_at(c.head) } else { c.range() }).map(|r| Caret { anchor: r.start, head: r.end }).collect();
            self.b.set_carets(v, self.b.main);
            if !all {
                return;
            }
        }
        let what = self.b.slice(self.b.caret().range());
        let text = self.b.rope.to_string();
        let found: Vec<Caret> = text.match_indices(&what).map(|(i, m)| Caret { anchor: self.b.rope.byte_to_char(i), head: self.b.rope.byte_to_char(i + m.len()) }).collect();
        if all {
            let m = found.iter().position(|f| f.range() == self.b.caret().range()).unwrap_or(0);
            self.b.set_carets(found, m);
        } else {
            let from = self.b.caret().range().end;
            let free = |f: &&Caret| !self.b.carets.iter().any(|c| c.range().start < f.head && f.anchor < c.range().end);
            let next = found.iter().filter(|f| f.anchor >= from).find(free).or(found.iter().find(free)).copied();
            if let Some(n) = next {
                self.add(n);
            }
        }
    }

    fn move_lines(&mut self, up: bool) {
        let blocks = self.blocks();
        let last = self.b.lines();
        if (up && blocks[0].start == 0) || (!up && blocks.last().unwrap().end >= last) {
            return;
        }
        let mut edits: Vec<(Range<usize>, String)> = Vec::new();
        let mut shifts: Vec<(Range<usize>, isize)> = Vec::new();
        for l in &blocks {
            let (s, e) = (self.b.line_start(l.start), self.b.line_end(l.end - 1));
            let own = self.b.slice(s..e);
            if up {
                let ps = self.b.line_start(l.start - 1);
                let other = self.b.slice(ps..s - 1);
                shifts.push((s..e + 1, -((s - ps) as isize)));
                edits.push((ps..e, format!("{own}\n{other}")));
            } else {
                let ne = self.b.line_end(l.end);
                let other = self.b.slice(e + 1..ne);
                shifts.push((s..e + 1, (ne - e) as isize));
                edits.push((s..ne, format!("{other}\n{own}")));
            }
        }
        // (Blocks a line apart swap with the same line: left alone.)
        if edits.windows(2).any(|w| w[1].0.start < w[0].0.end) {
            return;
        }
        let moved = |p: usize| shifts.iter().find(|(r, _)| r.start <= p && p < r.end).map_or(p, |(_, d)| (p as isize + d) as usize);
        let carets = self
            .b
            .carets
            .iter()
            .map(|c| {
                // (A selection's end at the next line's start moves with it.)
                let r = c.range();
                let end = if r.is_empty() { moved(r.end) } else { moved(r.end - 1) + 1 };
                let (a, z) = (moved(r.start), end);
                if c.head < c.anchor { Caret { anchor: z, head: a } } else { Caret { anchor: a, head: z } }
            })
            .collect();
        self.b.apply(edits, Kind::Other);
        self.b.carets_after(carets);
        self.sync();
    }

    fn comment(&mut self) {
        let mut edits = Vec::new();
        for l in self.blocks() {
            let lines: Vec<usize> = l.clone().filter(|l| self.b.line_indent(*l) < self.b.line_end(*l)).collect();
            let Some(first) = lines.first() else { continue };
            let (open, close) = self.lang(self.b.line_indent(*first)).comment();
            let on = |i: usize| self.b.slice(self.b.line_indent(i)..self.b.line_end(i));
            let done = lines.iter().all(|i| on(*i).starts_with(open) && on(*i).trim_end().ends_with(close));
            let col = lines.iter().map(|i| self.b.line_indent(*i) - self.b.line_start(*i)).min().unwrap_or(0);
            for i in lines {
                let (s, e) = (self.b.line_indent(i), self.b.line_end(i));
                let t = on(i);
                if done {
                    let n = open.len();
                    edits.push((s..s + n + t[n..].starts_with(' ') as usize, String::new()));
                    if !close.is_empty() {
                        let body = t.trim_end();
                        let end = s + body.chars().count();
                        let sp = body[..body.len() - close.len()].ends_with(' ') as usize;
                        edits.push((end - close.len() - sp..end, String::new()));
                    }
                } else {
                    let at = self.b.line_start(i) + col;
                    edits.push((at..at, format!("{open} ")));
                    if !close.is_empty() {
                        edits.push((e..e, format!(" {close}")));
                    }
                }
            }
        }
        self.around_carets(edits);
    }
}

/// The file's own indentation: a tab, or how many spaces.
pub fn indent_of(b: &Buffer, usual: &str) -> String {
    let mut steps = [0usize; 9];
    let mut tabs = 0;
    let mut prev = 0usize;
    for l in 0..b.lines().min(1000) {
        let (s, i, e) = (b.line_start(l), b.line_indent(l), b.line_end(l));
        if i == e {
            continue;
        }
        if b.char(s) == Some('\t') {
            tabs += 1;
            continue;
        }
        let n = i - s;
        let d = n.abs_diff(prev);
        if (2..=8).contains(&d) {
            steps[d] += 1;
        }
        prev = n;
    }
    let (n, k) = steps.iter().enumerate().max_by_key(|(i, k)| (**k, 9 - i)).unwrap();
    if tabs > *k {
        "\t".into()
    } else if *k > 0 {
        " ".repeat(n)
    } else {
        usual.into()
    }
}

/// The find bar.
#[derive(Default)]
pub struct Find {
    pub open: bool,
    pub focus: bool,
    pub query: String,
    pub with: String,
    pub case: bool,
    pub word: bool,
    pub regex: bool,
    pub found: Vec<Range<usize>>,
    pub bad: bool,
    key: (u64, u64, String, bool, bool, bool),
}

pub fn pattern(query: &str, case: bool, word: bool, regex: bool) -> Result<Regex, regex::Error> {
    let q = if regex { query.to_string() } else { regex::escape(query) };
    let q = if word { format!(r"\b(?:{q})\b") } else { q };
    regex::RegexBuilder::new(&q).case_insensitive(!case).multi_line(true).build()
}

impl Find {
    fn re(&self) -> Option<Regex> {
        pattern(&self.query, self.case, self.word, self.regex).ok()
    }

    pub fn update(&mut self, b: &Buffer, tab: u64) {
        if !self.open {
            self.found.clear();
            self.key.0 = 0;
            return;
        }
        let key = (b.rev, tab, self.query.clone(), self.case, self.word, self.regex);
        if key == self.key {
            return;
        }
        self.key = key;
        self.found.clear();
        self.bad = false;
        if self.query.is_empty() {
            return;
        }
        let Some(re) = self.re() else {
            self.bad = true;
            return;
        };
        let text = b.rope.to_string();
        self.found = re.find_iter(&text).filter(|m| !m.is_empty()).take(100_000).map(|m| b.rope.byte_to_char(m.start())..b.rope.byte_to_char(m.end())).collect();
    }

    /// Which match is selected.
    pub fn current(&self, b: &Buffer) -> Option<usize> {
        let r = b.caret().range();
        self.found.binary_search_by_key(&r.start, |f| f.start).ok().filter(|i| self.found[*i] == r)
    }

    pub fn go(&self, b: &mut Buffer, back: bool) {
        let r = b.caret().range();
        let to = if back { self.found.iter().rev().find(|f| f.start < r.start).or(self.found.last()) } else { self.found.iter().find(|f| f.start >= r.end).or(self.found.first()) };
        if let Some(f) = to {
            b.set_caret(Caret { anchor: f.start, head: f.end });
        }
    }

    fn new_text(&self, re: &Regex, old: &str) -> String {
        if self.regex { re.replace(old, self.with.as_str()).into_owned() } else { self.with.clone() }
    }

    pub fn replace(&mut self, b: &mut Buffer, all: bool) {
        let Some(re) = self.re() else { return };
        if all {
            let edits: Vec<_> = self.found.iter().map(|f| (f.clone(), self.new_text(&re, &b.slice(f.clone())))).collect();
            if !edits.is_empty() {
                let at = b.caret().range().start;
                b.apply(edits, Kind::Other);
                b.carets_after(vec![Caret::at(at)]);
            }
        } else if let Some(i) = self.current(b) {
            let f = self.found[i].clone();
            let w = self.new_text(&re, &b.slice(f.clone()));
            b.apply(vec![(f, w)], Kind::Other);
            // (The next one: found anew first.)
            self.update(b, self.key.1);
            self.go(b, false);
        } else {
            self.go(b, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `|` is a caret; `[` … `|` with « » a selection isn't needed here.
    fn run(lang: Lang, src: &str, f: impl Fn(&mut Ed)) -> String {
        let mut carets = Vec::new();
        let mut text = String::new();
        for c in src.chars() {
            if c == '¦' { carets.push(Caret::at(text.chars().count())) } else { text.push(c) }
        }
        let mut b = Buffer::new(&text);
        if carets.len() == 2 && src.starts_with('¦') && src.ends_with('¦') {
            carets = vec![Caret { anchor: carets[0].head, head: carets[1].head }];
        }
        b.set_carets(carets, 0);
        let mut s = Syntax::new(lang, &b.rope);
        f(&mut Ed { b: &mut b, s: &mut s, unit: "  " });
        let mut out: Vec<char> = b.rope.chars().collect();
        for c in b.carets.iter().rev() {
            out.insert(c.head, '¦');
        }
        let text = b.rope.to_string();
        if b.undo() {
            while b.undo() {}
            b.edits.clear();
            while b.redo() {}
            assert_eq!(b.rope.to_string(), text);
        }
        out.into_iter().collect()
    }

    fn typing(lang: Lang, src: &str, keys: &str) -> String {
        run(lang, src, |e| {
            for k in keys.chars() {
                match k {
                    '\n' => e.enter(),
                    '\t' => e.tab(),
                    '⌫' => e.erase(false, false),
                    k => e.typed(&k.to_string()),
                }
            }
        })
    }

    #[test]
    fn types_code() {
        assert_eq!(typing(Lang::Js, "¦", "f({\na: 'x'"), "f({\n  a: 'x'¦\n})");
        assert_eq!(typing(Lang::Js, "¦", "f(⌫"), "f¦");
        assert_eq!(typing(Lang::Js, "a¦\nb¦", "()"), "a()¦\nb()¦");
        assert_eq!(typing(Lang::Js, "// don¦", "'"), "// don'¦");
        assert_eq!(typing(Lang::Js, "if (a) {\n  ¦", "}"), "if (a) {\n}¦");
        assert_eq!(typing(Lang::Js, "¦ab¦", "("), "(ab¦)");
        assert_eq!(typing(Lang::Html, "¦", "<p class=\"a\">\nhi"), "<p class=\"a\">\n  hi¦\n</p>");
        assert_eq!(typing(Lang::Html, "¦", "<br>it's"), "<br>it's¦");
        assert_eq!(typing(Lang::Tsx, "const a: Array¦", "<X>"), "const a: Array<X>¦");
        assert_eq!(typing(Lang::Js, "    ¦", "⌫"), "  ¦");
        assert_eq!(typing(Lang::Python, "¦", "def f():\nreturn 1\nx"), "def f():\n  return 1\nx¦");
        assert_eq!(typing(Lang::Python, "¦", "a = \"\"\"x"), "a = \"\"\"x¦");
    }

    #[test]
    fn emmet_on_tab() {
        assert_eq!(typing(Lang::Html, "  ¦", "ul>li*2\t"), "  <ul>\n    <li>¦</li>\n    <li></li>\n  </ul>");
        assert_eq!(typing(Lang::Html, "<p class=\"a¦\">", "\t"), "<p class=\"a \u{a6}\">".replace("a ", "a "));
        assert_eq!(typing(Lang::Js, "foo.p¦", "\t"), "foo.p ¦");
        assert_eq!(typing(Lang::Html, "<script>\ndiv¦\n</script>", "\t"), "<script>\n<div>¦</div>\n</script>");
    }

    #[test]
    fn lines() {
        let act = |lang, src: &str, a| run(lang, src, |e| e.act(a));
        assert_eq!(act(Lang::Js, "a\n  b¦\nc", Act::Comment), "a\n  // b¦\nc");
        assert_eq!(run(Lang::Js, "a\n  b¦\nc", |e| (0..2).for_each(|_| e.act(Act::Comment))), "a\n  b¦\nc");
        assert_eq!(act(Lang::Html, "<p>¦</p>", Act::Comment), "<!-- <p>¦</p> -->");
        assert_eq!(run(Lang::Html, "<p>¦</p>", |e| (0..2).for_each(|_| e.act(Act::Comment))), "<p>¦</p>");
        assert_eq!(act(Lang::Html, "<style>\na¦{}\n</style>", Act::Comment), "<style>\n/* a¦{} */\n</style>");
        assert_eq!(act(Lang::Js, "a\nb¦\nc", Act::MoveUp), "b¦\na\nc");
        assert_eq!(act(Lang::Js, "a\nb¦\nc", Act::MoveDown), "a\nc\nb¦");
        assert_eq!(act(Lang::Js, "a¦", Act::MoveDown), "a¦");
        assert_eq!(act(Lang::Js, "a\nb¦", Act::Duplicate), "a\nb\nb¦");
        assert_eq!(act(Lang::Js, "a\nb¦", Act::DeleteLine), "a¦");
        assert_eq!(act(Lang::Js, "a\nb¦\nc", Act::DeleteLine), "a\n¦c");
        assert_eq!(act(Lang::Js, "    a¦", Act::Outdent), "  a¦");
        assert_eq!(act(Lang::Js, "ab¦ + ab + abc", Act::AllSame), "ab¦ + ab¦ + ab¦c");
        assert_eq!(run(Lang::Js, "x¦ x x", |e| (0..2).for_each(|_| e.act(Act::NextSame))), "x¦ x¦ x");
        assert_eq!(act(Lang::Js, "ab¦\nb", Act::CaretDown), "ab¦\nb¦");
        assert_eq!(run(Lang::Js, "a\nb¦", |e| e.paste("x\n", true)), "a\nx\nb¦");
    }

    #[test]
    fn finds_and_replaces() {
        let mut b = Buffer::new("я foo Foo food");
        let mut f = Find { open: true, query: "foo".into(), with: "x".into(), word: true, ..Default::default() };
        f.update(&b, 1);
        assert_eq!(f.found, vec![2..5, 6..9]);
        f.replace(&mut b, true);
        assert_eq!(b.rope.to_string(), "я x x food");
        let mut f = Find { open: true, query: r"(\w)o+".into(), with: "$1!".into(), regex: true, ..Default::default() };
        f.update(&b, 1);
        f.replace(&mut b, false);
        f.replace(&mut b, false);
        assert_eq!(b.rope.to_string(), "я x x f!d");
    }

    #[test]
    fn indentation() {
        assert_eq!(indent_of(&Buffer::new("a\n    b\n        c\n    d"), "  "), "    ");
        assert_eq!(indent_of(&Buffer::new("a\n\tb"), "  "), "\t");
        assert_eq!(indent_of(&Buffer::new("a"), "  "), "  ");
    }
}
