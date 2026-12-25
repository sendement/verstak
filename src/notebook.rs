//! Notebooks: cells of Python and of text, kept as Jupyter keeps them
//! (.ipynb), and the Python process that runs them.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::Arc;
use std::time::Instant;

use base64::Engine;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::actions::Find;
use crate::buffer::Buffer;
use crate::proc;
use crate::syntax::{Lang, Syntax};
use crate::t;
use crate::view::View;

const SCRIPT: &str = include_str!("django/kernel.py");
/// Reads the script from stdin, and not a byte more.
const BOOT: &str = "import os\nb=b''\nwhile b[-1:]!=b'\\n':b+=os.read(0,1) or os._exit(0)\nn=int(b);s=b''\nwhile len(s)<n:s+=os.read(0,n-len(s)) or os._exit(0)\nexec(compile(s,'kernel.py','exec'))";
const TABLE: &str = "application/vnd.verstak.table+json";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Code,
    Text,
    /// Neither (Jupyter's "raw"): kept as it is.
    Raw,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Idle,
    Waits,
    Runs(Instant),
    Done { ok: bool, ms: f32 },
}

/// An output as it's drawn.
pub enum Shown {
    Text { lines: Vec<String>, bad: bool },
    Table(Table),
    Picture { uri: String, bytes: Arc<[u8]> },
    Markdown(String),
}

#[derive(Deserialize)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub total: Option<usize>,
    #[serde(default)]
    pub more: bool,
}

#[derive(Deserialize, Clone)]
pub struct Query {
    pub sql: String,
    pub ms: f64,
}

pub struct Cell {
    pub key: u64,
    pub kind: Kind,
    pub b: Buffer,
    pub s: Syntax,
    pub view: View,
    pub find: Find,
    /// All the file has about it but the text and the outputs.
    rest: Map<String, Value>,
    outputs: Vec<Value>,
    pub count: Option<u64>,
    /// The outputs drawn, with their place in egui's memory; None: to be
    /// made anew.
    pub shown: Option<Vec<(u64, Shown)>>,
    pub state: State,
    pub queries: Vec<Query>,
    pub queried: usize,
    pub sql_open: bool,
    /// A text cell is being written, not shown.
    pub md_edit: bool,
    /// How high it was drawn last.
    pub high: f32,
}

fn text_in(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        _ => String::new(),
    }
}

/// Text as a list of lines, as Jupyter writes it.
fn lines(s: &str) -> Value {
    Value::Array(s.split_inclusive('\n').map(Value::from).collect())
}

impl Cell {
    fn new(kind: Kind, text: &str, next: &mut u64) -> Self {
        *next += 1;
        let b = Buffer::new(text);
        let s = Syntax::new(if kind == Kind::Code { Lang::Python } else { Lang::Plain }, &b.rope);
        let rest = Map::from_iter([("id".to_string(), json!(new_id()))]);
        Cell { key: *next - 1, kind, b, s, view: View::default(), find: Find::default(), rest, outputs: Vec::new(), count: None, shown: None, state: State::Idle, queries: Vec::new(), queried: 0, sql_open: false, md_edit: false, high: 0.0 }
    }

    pub fn text_id(&self) -> egui::Id {
        egui::Id::new(("cell", self.key))
    }

    pub fn text(&self) -> String {
        self.b.rope.to_string()
    }

    fn read(v: &Value, next: &mut u64) -> Result<Self, String> {
        let v = v.as_object().ok_or("cell")?;
        let kind = match v.get("cell_type").and_then(Value::as_str) {
            Some("code") => Kind::Code,
            Some("markdown") => Kind::Text,
            Some(_) => Kind::Raw,
            None => return Err("cell_type".into()),
        };
        let mut c = Cell::new(kind, &text_in(v.get("source").unwrap_or(&Value::Null)), next);
        let id = c.rest.remove("id");
        c.count = v.get("execution_count").and_then(Value::as_u64);
        c.outputs = v.get("outputs").and_then(Value::as_array).cloned().unwrap_or_default();
        c.rest = v.iter().filter(|(k, _)| !["source", "outputs", "execution_count"].contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
        if let Some(id) = id {
            c.rest.entry("id").or_insert(id);
        }
        Ok(c)
    }

    fn write(&self, ids: bool) -> Value {
        let mut m = self.rest.clone();
        m.insert("cell_type".into(), [json!("code"), json!("markdown"), m.get("cell_type").cloned().unwrap_or(json!("raw"))][self.kind as usize].clone());
        m.entry("metadata").or_insert_with(|| json!({}));
        m.insert("source".into(), lines(&self.text()));
        if self.kind == Kind::Code {
            m.insert("execution_count".into(), json!(self.count));
            let mut out = self.outputs.clone();
            for o in &mut out {
                // (Text in lists of lines: a change shows as a line in git.)
                if let Some(s) = o.get("text").and_then(Value::as_str).map(lines) {
                    o["text"] = s;
                }
                if let Some(Value::Object(d)) = o.get_mut("data") {
                    for (k, v) in d.iter_mut() {
                        if (k.starts_with("text/") || k == "image/svg+xml") && let Some(s) = v.as_str().map(lines) {
                            *v = s;
                        }
                    }
                }
            }
            m.insert("outputs".into(), Value::Array(out));
        }
        if !ids {
            // (Files of the older kind have none.)
            m.remove("id");
        }
        Value::Object(m)
    }

    /// Folded to its first line.
    pub fn folded(&self) -> bool {
        self.rest.get("metadata").and_then(|m| m.pointer("/jupyter/source_hidden")).and_then(Value::as_bool).unwrap_or(false)
    }

    fn fold(&mut self, on: bool) {
        let m = self.rest.entry("metadata").or_insert_with(|| json!({}));
        if !m.is_object() {
            return;
        }
        if on {
            if !m["jupyter"].is_object() {
                m["jupyter"] = json!({});
            }
            m["jupyter"]["source_hidden"] = json!(true);
        } else if let Some(j) = m.get_mut("jupyter").and_then(Value::as_object_mut) {
            j.remove("source_hidden");
            if j.is_empty() {
                m.as_object_mut().unwrap().remove("jupyter");
            }
        }
    }

    fn add(&mut self, out: Value) {
        // (Printed text goes on where it stopped.)
        if out["output_type"] == "stream"
            && let Some(last) = self.outputs.last_mut().filter(|l| l["output_type"] == "stream" && l["name"] == out["name"])
        {
            if let Value::String(s) = &mut last["text"] {
                s.push_str(out["text"].as_str().unwrap_or(""));
            } else {
                last["text"] = json!(text_in(&last["text"]) + out["text"].as_str().unwrap_or(""));
            }
        } else {
            self.outputs.push(out);
        }
        self.shown = None;
    }

    pub fn has_outputs(&self) -> bool {
        !self.outputs.is_empty()
    }

    fn clear(&mut self) {
        self.outputs.clear();
        self.queries.clear();
        (self.shown, self.count, self.queried) = (None, None, 0);
    }

    /// The outputs made ready to be drawn.
    pub fn show_outputs(&mut self, ctx: &egui::Context, next: &mut u64) {
        if self.shown.is_some() {
            return;
        }
        let v = self.outputs.iter().filter_map(draw).map(|mut s| {
            *next += 1;
            if let Shown::Picture { uri, .. } = &mut s {
                *uri = format!("bytes://notebook/{next}");
            }
            (*next, s)
        });
        self.shown = Some(v.collect());
        ctx.request_repaint();
    }
}

/// Eight letters and figures, as Jupyter's.
fn new_id() -> String {
    let mut b = [0u8; 4];
    let _ = getrandom::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn draw(o: &Value) -> Option<Shown> {
    let text = |s: &str, bad| Shown::Text { lines: s.trim_end_matches('\n').split('\n').map(proc::plain).collect(), bad };
    match o["output_type"].as_str()? {
        "stream" => Some(text(&text_in(&o["text"]), o["name"] == "stderr")),
        "error" => {
            let all: Vec<String> = o["traceback"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
            let all = if all.is_empty() { format!("{}: {}", o["ename"].as_str().unwrap_or(""), o["evalue"].as_str().unwrap_or("")) } else { all.join("\n") };
            Some(text(&all, true))
        }
        _ => {
            let d = &o["data"];
            if let Ok(t) = serde_json::from_value::<Table>(d[TABLE].clone())
                && t.rows.iter().all(|r| r.len() == t.columns.len())
            {
                return Some(Shown::Table(t));
            }
            for k in ["image/png", "image/jpeg"] {
                let b64: String = text_in(&d[k]).split_whitespace().collect();
                if !b64.is_empty() && let Ok(b) = base64::engine::general_purpose::STANDARD.decode(b64) {
                    return Some(Shown::Picture { uri: String::new(), bytes: b.into() });
                }
            }
            let svg = text_in(&d["image/svg+xml"]);
            if !svg.is_empty() {
                return Some(Shown::Picture { uri: String::new(), bytes: svg.into_bytes().into() });
            }
            let md = text_in(&d["text/markdown"]);
            if !md.is_empty() {
                return Some(Shown::Markdown(md));
            }
            Some(text(&text_in(&d["text/plain"]), false))
        }
    }
}

pub struct Notebook {
    pub cells: Vec<Cell>,
    /// All the file has but the cells.
    rest: Map<String, Value>,
    pub focus: usize,
    /// Changed in what isn't a cell's text.
    changed: bool,
    pub kernel: Option<Kernel>,
    /// Cells to run after this one.
    queue: VecDeque<u64>,
    /// Those thrown out, with their places.
    gone: Vec<(usize, Cell)>,
    /// Bring the chosen cell into sight.
    pub reveal: bool,
}

impl Notebook {
    pub fn new(next: &mut u64) -> Self {
        let rest = json!({"metadata": {"kernelspec": {"display_name": "Python 3", "language": "python", "name": "python3"}, "language_info": {"name": "python"}}, "nbformat": 4, "nbformat_minor": 5});
        let Value::Object(rest) = rest else { unreachable!() };
        Notebook { cells: vec![Cell::new(Kind::Code, "", next)], rest, focus: 0, changed: false, kernel: None, queue: VecDeque::new(), gone: Vec::new(), reveal: false }
    }

    pub fn read(text: &str, next: &mut u64) -> Result<Self, String> {
        let mut n = Notebook::new(next);
        if text.trim().is_empty() {
            return Ok(n);
        }
        n.take(text, next)?;
        Ok(n)
    }

    fn take(&mut self, text: &str, next: &mut u64) -> Result<(), String> {
        let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let Value::Object(mut m) = v else { return Err("{}".into()) };
        if m.get("nbformat").and_then(Value::as_u64) != Some(4) {
            return Err(t("нужен формат nbformat 4", "nbformat 4 is needed").into());
        }
        let Some(Value::Array(cells)) = m.remove("cells") else { return Err("cells".into()) };
        let mut all = cells.iter().map(|c| Cell::read(c, next)).collect::<Result<Vec<_>, _>>()?;
        if all.is_empty() {
            all.push(Cell::new(Kind::Code, "", next));
        }
        (self.cells, self.rest) = (all, m);
        self.focus = self.focus.min(self.cells.len() - 1);
        self.queue.clear();
        self.gone.clear();
        self.changed = false;
        Ok(())
    }

    /// The file has been changed by another program.
    pub fn again(&mut self, text: &str, next: &mut u64) -> Result<(), String> {
        self.take(text, next)
    }

    /// As the file: keys in order, one space, as Jupyter writes.
    pub fn written(&self) -> String {
        let mut m = self.rest.clone();
        let minor = m.get("nbformat_minor").and_then(Value::as_u64).unwrap_or(0);
        m.insert("cells".into(), Value::Array(self.cells.iter().map(|c| c.write(minor >= 5)).collect()));
        let mut out = Vec::new();
        let mut s = serde_json::Serializer::with_formatter(&mut out, serde_json::ser::PrettyFormatter::with_indent(b" "));
        serde::Serialize::serialize(&Value::Object(m), &mut s).expect("json");
        String::from_utf8(out).expect("utf-8") + "\n"
    }

    pub fn dirty(&self) -> bool {
        self.changed || self.cells.iter().any(|c| c.b.dirty())
    }

    pub fn saved(&mut self) {
        self.changed = false;
        for c in &mut self.cells {
            c.b.mark_saved();
        }
    }

    pub fn cell(&self) -> &Cell {
        &self.cells[self.focus.min(self.cells.len() - 1)]
    }

    pub fn cell_mut(&mut self) -> &mut Cell {
        let i = self.focus.min(self.cells.len() - 1);
        &mut self.cells[i]
    }

    // ---- cells

    pub fn insert(&mut self, at: usize, kind: Kind, next: &mut u64) {
        let mut c = Cell::new(kind, "", next);
        c.md_edit = true;
        self.focus = at.min(self.cells.len());
        self.cells.insert(self.focus, c);
        (self.changed, self.reveal) = (true, true);
    }

    pub fn delete(&mut self, i: usize, next: &mut u64) {
        let c = self.cells.remove(i);
        self.queue.retain(|k| *k != c.key);
        self.gone.push((i, c));
        if self.cells.is_empty() {
            self.cells.push(Cell::new(Kind::Code, "", next));
        }
        if self.focus > i || self.focus >= self.cells.len() {
            self.focus = self.focus.saturating_sub(1);
        }
        self.changed = true;
    }

    pub fn can_bring_back(&self) -> bool {
        !self.gone.is_empty()
    }

    pub fn bring_back(&mut self) {
        if let Some((i, mut c)) = self.gone.pop() {
            if !matches!(c.state, State::Done { .. }) {
                c.state = State::Idle;
            }
            self.focus = i.min(self.cells.len());
            self.cells.insert(self.focus, c);
            (self.changed, self.reveal) = (true, true);
        }
    }

    /// To stand before the cell that's at `to` now.
    pub fn shift(&mut self, from: usize, to: usize) {
        if to == from || to == from + 1 || from >= self.cells.len() || to > self.cells.len() {
            return;
        }
        let now = self.cell().key;
        let c = self.cells.remove(from);
        self.cells.insert(if to > from { to - 1 } else { to }, c);
        self.focus = self.cells.iter().position(|c| c.key == now).unwrap_or(0);
        self.changed = true;
    }

    pub fn turn(&mut self, i: usize, kind: Kind) {
        let c = &mut self.cells[i];
        c.kind = kind;
        c.s = Syntax::new(if kind == Kind::Code { Lang::Python } else { Lang::Plain }, &c.b.rope);
        c.md_edit = true;
        c.clear();
        c.state = State::Idle;
        self.changed = true;
    }

    pub fn fold(&mut self, i: usize) {
        let on = !self.cells[i].folded();
        self.cells[i].fold(on);
        self.changed = true;
    }

    pub fn clear(&mut self) {
        for c in self.cells.iter_mut().filter(|c| !matches!(c.state, State::Runs(_) | State::Waits)) {
            self.changed |= c.has_outputs() || c.count.is_some();
            c.clear();
            c.state = State::Idle;
        }
    }

    // ---- finding

    /// Every cell looked through: how many matches, which is the chosen one.
    pub fn found(&mut self, f: &mut Find) -> (usize, Option<usize>) {
        let (mut n, mut now) = (0, None);
        f.bad = false;
        for (i, c) in self.cells.iter_mut().enumerate() {
            let x = &mut c.find;
            (x.open, x.case, x.word, x.regex) = (f.open, f.case, f.word, f.regex);
            if x.query != f.query {
                x.query.clone_from(&f.query);
            }
            if x.with != f.with {
                x.with.clone_from(&f.with);
            }
            x.update(&c.b, c.key);
            f.bad |= x.bad;
            if i == self.focus {
                now = x.current(&c.b).map(|k| n + k);
            }
            n += x.found.len();
        }
        (n, now)
    }

    pub fn find(&mut self, f: &mut Find, near: bool, go: Option<bool>, put: Option<bool>) {
        self.found(f);
        if put == Some(true) {
            for c in self.cells.iter_mut().filter(|c| c.kind != Kind::Raw && !c.find.found.is_empty()) {
                c.find.replace(&mut c.b, true);
            }
            return;
        }
        if near {
            let c = self.cell_mut();
            let at = c.b.caret().range().start;
            c.b.set_caret(crate::buffer::Caret::at(at));
        }
        if put == Some(false) && !self.cell().find.found.is_empty() {
            let c = self.cell_mut();
            c.find.replace(&mut c.b, false);
            self.found(f);
        }
        let back = go.unwrap_or(false);
        let n = self.cells.len();
        let r = self.cell().b.caret().range();
        // This cell after the caret, then the next ones, round to its start.
        for k in 0..=n {
            let i = (self.focus + if back { n * 2 - k } else { k }) % n;
            let c = &mut self.cells[i];
            let hit = match (k, back) {
                (0, false) => c.find.found.iter().find(|m| m.start >= r.start && **m != r || (near || put.is_some()) && **m == r),
                (0, true) => c.find.found.iter().rev().find(|m| m.start < r.start),
                (_, false) => c.find.found.first(),
                (_, true) => c.find.found.last(),
            };
            if let Some(m) = hit.cloned() {
                c.b.set_caret(crate::buffer::Caret { anchor: m.start, head: m.end });
                (c.view.reveal, c.md_edit) = (true, true);
                self.focus = i;
                self.reveal = true;
                return;
            }
        }
    }

    // ---- running

    pub fn busy(&self) -> bool {
        !self.queue.is_empty() || self.kernel.as_ref().is_some_and(|k| k.runs.is_some()) || self.cells.iter().any(|c| matches!(c.state, State::Runs(_)))
    }

    /// Lines the cells up to be run, each after the one before went well.
    pub fn run(&mut self, all: impl IntoIterator<Item = usize>) {
        for i in all {
            let c = &mut self.cells[i];
            if c.kind == Kind::Code && !matches!(c.state, State::Runs(_) | State::Waits) && c.b.len() > 0 {
                c.state = State::Waits;
                self.queue.push_back(c.key);
            }
        }
        self.go_on();
    }

    fn unqueue(&mut self) {
        self.queue.clear();
        for c in self.cells.iter_mut().filter(|c| c.state == State::Waits) {
            c.state = State::Idle;
        }
    }

    fn go_on(&mut self) {
        let Some(k) = self.kernel.as_mut().filter(|k| k.about.is_some() && k.runs.is_none()) else { return };
        while let Some(key) = self.queue.pop_front() {
            let Some(c) = self.cells.iter_mut().find(|c| c.key == key) else { continue };
            k.count += 1;
            c.clear();
            c.count = Some(k.count);
            c.state = State::Runs(Instant::now());
            k.runs = Some(key);
            self.changed = true;
            // (Its number is on the cell too: a traceback says which.)
            k.send(json!({"do": "cell", "id": key, "count": k.count, "name": format!("{} [{}]", t("блок", "cell"), k.count), "code": c.text()}));
            return;
        }
    }

    /// Breaks off what runs; asked again, ends Python itself.
    pub fn stop(&mut self) {
        self.unqueue();
        match &mut self.kernel {
            Some(k) if k.runs.is_some() && !k.stopping() => k.interrupt(),
            Some(k) if k.runs.is_some() => self.restart(),
            _ => {}
        }
    }

    /// Python is ended; the next run starts it anew.
    pub fn restart(&mut self) {
        self.unqueue();
        self.kernel = None;
        for c in self.cells.iter_mut().filter(|c| matches!(c.state, State::Runs(_))) {
            c.state = State::Idle;
        }
    }

    /// What Python has told since; whether there was anything.
    pub fn news(&mut self) -> bool {
        let Some(k) = &mut self.kernel else { return false };
        let mut any = false;
        let mut ended = None;
        loop {
            let e = match k.rx.try_recv() {
                Ok(e) => e,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    ended.get_or_insert_with(String::new);
                    break;
                }
            };
            any = true;
            let cell = e["id"].as_u64().and_then(|id| self.cells.iter_mut().find(|c| c.key == id));
            match (e["ev"].as_str(), cell) {
                (Some("ready"), _) => k.about = Some(serde_json::from_value(e).unwrap_or_default()),
                (Some("out"), Some(c)) => {
                    let mut e = e;
                    c.add(e["out"].take());
                    self.changed = true;
                }
                (Some("sql"), Some(c)) => {
                    c.queried = e["total"].as_u64().unwrap_or(0) as usize;
                    c.queries = serde_json::from_value(e["list"].clone()).unwrap_or_default();
                }
                (Some("done"), c) => {
                    let ok = e["ok"].as_bool().unwrap_or(false);
                    if let Some(c) = c {
                        c.state = State::Done { ok, ms: e["took"].as_f64().unwrap_or(0.0) as f32 * 1000.0 };
                    }
                    (k.runs, k.asked) = (None, None);
                    if !ok {
                        self.queue.clear();
                        self.cells.iter_mut().filter(|c| c.state == State::Waits).for_each(|c| c.state = State::Idle);
                    }
                }
                (Some("end"), _) => ended = Some(e["said"].as_str().unwrap_or("").to_string()),
                _ => {}
            }
        }
        if let Some(said) = ended {
            let runs = k.runs;
            let text = format!("{}\n{said}", t("Python завершился. Переменные пропали, следующий запуск начнёт заново.", "Python has ended. The variables are gone, the next run starts anew."));
            let waits = self.queue.front().copied();
            self.kernel = None;
            self.unqueue();
            if let Some(c) = self.cells.iter_mut().find(|c| Some(c.key) == runs.or(waits)) {
                c.add(json!({"output_type": "stream", "name": "stderr", "text": text.trim_end()}));
                c.state = State::Done { ok: false, ms: 0.0 };
            }
            any = true;
        }
        self.go_on();
        any
    }
}

/// What the process says of itself once it's ready.
#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct About {
    pub python: String,
    pub django: Option<String>,
    pub models: Vec<String>,
    pub error: Option<String>,
}

/// The Python process of a notebook; dropped, it's ended.
pub struct Kernel {
    tx: Sender<Value>,
    rx: Receiver<Value>,
    pid: Arc<AtomicU32>,
    pub about: Option<About>,
    runs: Option<u64>,
    asked: Option<Instant>,
    count: u64,
}

impl Drop for Kernel {
    fn drop(&mut self) {
        proc::kill(self.pid.swap(0, Ordering::SeqCst), true);
    }
}

impl Kernel {
    /// `python` in `dir`: the project's, where manage.py is.
    pub fn start(python: &Path, dir: &Path, ctx: &egui::Context) -> std::io::Result<Self> {
        let mut c = proc::command(python, dir);
        c.args(["-c", BOOT]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        let mut child = c.spawn()?;
        let pid = Arc::new(AtomicU32::new(child.id()));
        let (mut i, o, mut e) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let (tx, jobs) = channel::<Value>();
        // (Threads of their own: a full pipe mustn't hold the window.)
        std::thread::spawn(move || {
            let orm = crate::app::orm::SCRIPT.trim_end();
            let first = json!({"do": "start", "orm": orm.strip_suffix("main()").unwrap_or(orm)});
            let mut ok = i.write_all(format!("{}\n{SCRIPT}{first}\n", SCRIPT.len()).as_bytes()).and_then(|_| i.flush()).is_ok();
            while ok && let Ok(q) = jobs.recv() {
                ok = i.write_all(format!("{q}\n").as_bytes()).and_then(|_| i.flush()).is_ok();
            }
        });
        let words = std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = std::io::Read::read_to_end(&mut e, &mut b);
            String::from_utf8_lossy(&b).into_owned()
        });
        let (told, rx) = channel();
        let (ctx, pid2) = (ctx.clone(), pid.clone());
        std::thread::spawn(move || {
            for l in BufReader::new(o).split(b'\n').map_while(Result::ok) {
                if let Ok(v) = serde_json::from_slice(&l) {
                    if told.send(v).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            }
            // (Ended before its number can be another's.)
            proc::kill(pid2.swap(0, Ordering::SeqCst), true);
            let _ = child.wait();
            let _ = told.send(json!({"ev": "end", "said": words.join().unwrap_or_default()}));
            ctx.request_repaint();
        });
        Ok(Kernel { tx, rx, pid, about: None, runs: None, asked: None, count: 0 })
    }

    fn send(&self, v: Value) {
        let _ = self.tx.send(v);
    }

    pub fn stopping(&self) -> bool {
        self.asked.is_some()
    }

    fn interrupt(&mut self) {
        self.asked = Some(Instant::now());
        let pid = self.pid.load(Ordering::SeqCst);
        #[cfg(unix)]
        if pid != 0 {
            unsafe { libc::kill(-(pid as i32), libc::SIGINT) };
        }
        #[cfg(not(unix))]
        proc::kill(pid, true);
    }
}

/// Lines with the places in files they name.
pub fn places(lines: &[String]) -> HashMap<usize, (std::path::PathBuf, usize)> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r#"File "([^"<>]+)", line (\d+)"#).unwrap());
    lines.iter().enumerate().filter_map(|(i, l)| re.captures(l).map(|m| (i, (m[1].into(), m[2].parse().unwrap_or(1))))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r##"{
 "cells": [
  {
   "cell_type": "markdown",
   "id": "aa",
   "metadata": {
    "tags": [
     "x"
    ]
   },
   "source": [
    "# Заголовок\n",
    "текст"
   ]
  },
  {
   "cell_type": "code",
   "execution_count": 3,
   "id": "bb",
   "metadata": {},
   "outputs": [
    {
     "name": "stdout",
     "output_type": "stream",
     "text": [
      "a\n",
      "b\n"
     ]
    },
    {
     "data": {
      "application/x-other": {
       "k": 1
      },
      "text/plain": [
       "42"
      ]
     },
     "execution_count": 3,
     "metadata": {},
     "output_type": "execute_result"
    }
   ],
   "source": [
    "print('a')\n",
    "42"
   ]
  }
 ],
 "metadata": {
  "kernelspec": {
   "display_name": "Python 3",
   "language": "python",
   "name": "python3"
  },
  "own": 1.5
 },
 "nbformat": 4,
 "nbformat_minor": 5
}
"##;

    #[test]
    fn a_file_comes_back_as_it_was() {
        let mut next = 1;
        let mut n = Notebook::read(FILE, &mut next).unwrap();
        assert_eq!(n.written(), FILE);
        assert!(!n.dirty());
        n.fold(1);
        assert!(n.cells[1].folded() && n.dirty());
        n.fold(1);
        assert_eq!(n.written(), FILE);
        n.shift(0, 2);
        n.shift(1, 0);
        n.delete(0, &mut next);
        assert_eq!(n.cells.len(), 1);
        n.bring_back();
        assert_eq!(n.written(), FILE);
        assert!(Notebook::read("{\"nbformat\": 3}", &mut next).is_err());
        assert!(Notebook::read("[", &mut next).is_err());
        assert_eq!(Notebook::read("", &mut next).unwrap().cells.len(), 1);
    }

    #[test]
    fn finds_through_the_cells() {
        let mut next = 1;
        let mut n = Notebook::new(&mut next);
        n.cells = ["foo bar", "bar", "none", "bar foo"].iter().map(|s| Cell::new(Kind::Code, s, &mut next)).collect();
        let mut f = Find::default();
        (f.open, f.query, f.with) = (true, "foo".into(), "x".into());
        n.find(&mut f, true, None, None);
        assert_eq!((n.focus, n.found(&mut f)), (0, (2, Some(0))));
        n.find(&mut f, false, Some(false), None);
        assert_eq!((n.focus, n.found(&mut f)), (3, (2, Some(1))));
        n.find(&mut f, false, Some(false), None);
        assert_eq!(n.focus, 0);
        n.find(&mut f, false, Some(true), None);
        assert_eq!(n.focus, 3);
        n.find(&mut f, false, None, Some(false));
        assert_eq!((n.cells[3].text().as_str(), n.focus), ("bar x", 0));
        n.find(&mut f, false, None, Some(true));
        assert_eq!(n.cells[0].text(), "x bar");
        assert_eq!(n.found(&mut f).0, 0);
    }
}
