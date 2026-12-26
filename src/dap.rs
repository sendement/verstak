//! The debugger: debugpy, run next to the project's Python, talked to by
//! the Debug Adapter Protocol. What's stopped where, with what values; the
//! places to stop at. (The window's side of it is in debug_ui.rs.)

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::BufReader;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::buffer::{Buffer, Shift};
use crate::lsp;
use crate::proc::{Step, What};
use crate::t;

/// A place to stop at.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Break {
    /// From 0.
    pub line: usize,
    pub on: bool,
    /// Only when it's so.
    pub cond: String,
    /// Said instead of stopping: `total is {total}`.
    pub say: String,
    /// What the line says, to find it by.
    pub text: String,
    /// The debugger has found code there (None: not asked yet).
    #[serde(skip)]
    pub sure: Option<bool>,
}

pub type Breaks = BTreeMap<PathBuf, Vec<Break>>;

fn line_text(b: &Buffer, l: usize) -> String {
    b.slice(b.line_start(l)..b.line_end(l)).trim().to_string()
}

/// The places go with their lines as the text is changed.
pub fn shift(v: &mut Vec<Break>, b: &Buffer, all: &[Shift]) {
    for s in all {
        v.retain_mut(|x| {
            let l = x.line;
            if l < s.from || (l == s.from && !s.head) {
                return true;
            }
            if l > s.to || (l == s.to && (s.to > s.from || !s.tail)) {
                x.line = l - s.to + s.now;
                return true;
            }
            // The line itself was taken out, or written anew.
            x.line = l.min(s.now);
            !s.gone
        });
    }
    let (lo, hi) = (all.iter().map(|s| s.from).min().unwrap_or(0), all.iter().map(|s| s.now).max().unwrap_or(0) + 1);
    for x in v.iter_mut() {
        x.line = x.line.min(b.lines() - 1);
        // (Lines that changed places are both written anew.)
        if !all.is_empty() && !x.text.is_empty() && line_text(b, x.line) != x.text && let Some(l) = (lo..=hi.min(b.lines() - 1)).filter(|l| line_text(b, *l) == x.text).min_by_key(|l| l.abs_diff(x.line)) {
            x.line = l;
        }
        x.text = line_text(b, x.line);
    }
    v.sort_by_key(|x| x.line);
    v.dedup_by_key(|x| x.line);
}

/// The file was changed while it wasn't open: the lines are looked for.
pub fn settle(v: &mut Vec<Break>, b: &Buffer) {
    for x in v.iter_mut().filter(|x| !x.text.is_empty()) {
        let near = (0..400).flat_map(|k| [x.line.checked_sub(k), Some(x.line + k)]).flatten();
        if let Some(l) = near.filter(|l| *l < b.lines()).find(|l| line_text(b, *l) == x.text) {
            x.line = l;
        }
    }
    v.retain(|x| x.line < b.lines());
    v.sort_by_key(|x| x.line);
    v.dedup_by_key(|x| x.line);
}

// ---- debugpy itself

/// "3.13" of the environment that the program is in.
fn version(python: &Path) -> Option<String> {
    let cfg = std::fs::read_to_string(python.parent()?.parent()?.join("pyvenv.cfg")).ok()?;
    let v = cfg.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim().starts_with("version"))?.1.trim().to_string();
    let mut p = v.split('.');
    let (a, b): (u32, u32) = (p.next()?.parse().ok()?, p.next()?.parse().ok()?);
    Some(format!("{a}.{b}"))
}

/// Where debugpy for this Python is, and what to do first if it isn't.
/// (Each version has its own; the project's packages stay as they are.)
pub fn get(tools: &Path, python: &Path) -> (PathBuf, Vec<Step>) {
    let all = tools.join("debug");
    let own = all.join(version(python).unwrap_or("any".into()));
    let at = own.join("debugpy");
    if at.join("__main__.py").is_file() {
        return (at, Vec::new());
    }
    let new = own.with_extension("new");
    let _ = std::fs::create_dir_all(&all);
    let (n, o) = (new.clone(), own);
    let steps = vec![
        Step::make(t("Отладчик", "The debugger"), {
            let n = new.clone();
            move || if n.exists() { std::fs::remove_dir_all(&n).map_err(|e| e.to_string()) } else { Ok(()) }
        }),
        Step::run("debugpy", &all, crate::django::uv::path(), &["pip", "install", "--python", &python.to_string_lossy(), "--target", &new.to_string_lossy(), "debugpy>=1.8,<2"]),
        Step::make("debugpy", move || {
            if o.exists() {
                std::fs::remove_dir_all(&o).map_err(|e| e.to_string())?;
            }
            std::fs::rename(&n, &o).map_err(|e| e.to_string())
        }),
    ];
    (at, crate::django::uv::with(steps))
}

/// The step (a Python's) run by the debugger, which waits at the port.
pub fn under(mut s: Step, debugpy: &Path, port: u16) -> Step {
    if let What::Run { args, .. } = &mut s.what {
        let first = [debugpy.to_string_lossy().into_owned(), "--listen".into(), format!("127.0.0.1:{port}"), "--wait-for-client".into()];
        args.splice(0..0, first);
    }
    // (Else it complains about Python's own frozen modules.)
    s.env("PYDEVD_DISABLE_FILE_VALIDATION", "1")
}

pub fn port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0)).and_then(|l| l.local_addr()).map_or(5678, |a| a.port())
}

// ---- the talk

struct Link {
    tx: Sender<Value>,
    /// None: it's over.
    rx: Receiver<Option<Value>>,
    stop: Arc<AtomicBool>,
    sock: Arc<Mutex<Option<TcpStream>>>,
    next: u64,
}

impl Link {
    /// (The program may be long in coming: debugpy is downloaded first.)
    fn open(port: u16, ctx: &egui::Context) -> Self {
        let (tx, says) = channel::<Value>();
        let (told, rx) = channel();
        let (stop, sock) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(None)));
        let (gone, own, ctx) = (stop.clone(), sock.clone(), ctx.clone());
        std::thread::spawn(move || {
            let s = loop {
                if gone.load(Ordering::SeqCst) {
                    return;
                }
                match TcpStream::connect(("127.0.0.1", port)) {
                    Ok(s) => break s,
                    Err(_) => std::thread::sleep(Duration::from_millis(40)),
                }
            };
            let _ = s.set_nodelay(true);
            *own.lock().unwrap() = s.try_clone().ok();
            if gone.load(Ordering::SeqCst) {
                let _ = s.shutdown(Shutdown::Both);
                return;
            }
            if let Ok(mut w) = s.try_clone() {
                std::thread::spawn(move || {
                    while let Ok(v) = says.recv() {
                        if lsp::send(&mut w, &v).is_err() {
                            break;
                        }
                    }
                });
            }
            let mut r = BufReader::new(s);
            while let Some(v) = lsp::read(&mut r) {
                if told.send(Some(v)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
            let _ = told.send(None);
            ctx.request_repaint();
        });
        Link { tx, rx, stop, sock, next: 1 }
    }

    fn ask(&mut self, command: &str, args: Value) -> u64 {
        let id = self.next;
        self.next += 1;
        let _ = self.tx.send(json!({"seq": id, "type": "request", "command": command, "arguments": args}));
        id
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(s) = self.sock.lock().unwrap().take() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

/// What's being debugged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Run {
    Site,
    Tests,
}

enum Want {
    Nothing,
    Breaks(PathBuf, Vec<usize>),
    Frames(u64),
    Scopes(u64),
    Vars(u64, i64),
    Eval(u64, Ask),
    Threads(Instant),
}

/// What an expression was asked for.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Watch(String),
    Console,
    /// Under the pointer: in which text, at which character.
    Hover(u64, usize),
    Set,
}

struct Sess {
    id: u64,
    run: Run,
    link: Link,
    /// The process that only starts others (runserver's first one).
    idle: bool,
    /// It has been told where to stop.
    ready: bool,
    wants: HashMap<u64, Want>,
    /// The thread asked to pause.
    paused: Option<i64>,
    attach: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    Break,
    Step,
    Pause,
    /// An error's name and what it says.
    Error(String, String),
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub id: i64,
    pub name: String,
    pub path: PathBuf,
    /// From 0.
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Var {
    pub name: String,
    pub value: String,
    pub kind: String,
    /// How it's written in Python.
    pub eval: Option<String>,
    /// What's in it is asked by that; 0: nothing.
    pub inner: i64,
}

impl Var {
    fn of(v: &Value, name: &str, value: &str) -> Var {
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        Var { name: s(name), value: s(value), kind: s("type"), eval: v["evaluateName"].as_str().map(String::from), inner: v["variablesReference"].as_i64().unwrap_or(0) }
    }
}

pub struct Stop {
    key: u64,
    sess: u64,
    thread: i64,
    since: Instant,
    pub why: Why,
    /// The project's own, the deepest first.
    pub frames: Vec<Frame>,
    pub at: usize,
    pub scopes: Vec<Var>,
    pub vars: HashMap<i64, Vec<Var>>,
    asked: HashSet<i64>,
    pub watched: HashMap<String, Result<Var, String>>,
}

impl Stop {
    pub fn frame(&self) -> Option<&Frame> {
        self.frames.get(self.at)
    }
    /// The first scope's: what the function has.
    pub fn locals(&self) -> &[Var] {
        self.scopes.first().and_then(|s| self.vars.get(&s.inner)).map_or(&[], Vec::as_slice)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Say {
    Asked,
    Answer,
    Wrong,
    /// From a place that says instead of stopping.
    Line,
}

pub enum News {
    /// Somewhere it has stopped: to be shown.
    Stopped,
    /// Another thing to be told of.
    Wrong(String),
    Hover(u64, usize, String),
    /// There's nothing being done that could be paused.
    Idle,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Go {
    On,
    Over,
    Into,
    Out,
}

pub struct Debug {
    pub breaks: Breaks,
    pub watch: Vec<String>,
    sess: Vec<Sess>,
    /// The last one is shown.
    stops: Vec<Stop>,
    pub log: Vec<(Say, String)>,
    /// Stopping at errors that the project's code lets out.
    pub errors: bool,
    /// Into the libraries' code too.
    pub library: bool,
    /// Stopping here once.
    once: Option<(PathBuf, usize)>,
    /// Started and not ended; of those, what came to the project's code.
    runs: Vec<Run>,
    begun: Vec<Run>,
    next: u64,
}

impl Default for Debug {
    fn default() -> Self {
        Debug { breaks: Breaks::new(), watch: Vec::new(), sess: Vec::new(), stops: Vec::new(), log: Vec::new(), errors: true, library: false, once: None, runs: Vec::new(), begun: Vec::new(), next: 1 }
    }
}

/// These are answers and ways out, not errors.
const PLAIN: &[&str] = &["Http404", "PermissionDenied", "SystemExit", "KeyboardInterrupt", "SkipTest", "Skipped", "GeneratorExit", "StopIteration", "StopAsyncIteration", "XFailed"];

/// The last line that says anything.
fn last(s: &str) -> String {
    s.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or_default().trim().to_string()
}

impl Debug {
    pub fn start(&mut self, run: Run, port: u16, ctx: &egui::Context) {
        self.over(run);
        self.begun.retain(|r| *r != run);
        self.runs.push(run);
        // (Known anew: the code may be another by now.)
        self.breaks.values_mut().flatten().for_each(|b| b.sure = None);
        self.session(run, run == Run::Site, port, json!({"connect": {"host": "127.0.0.1", "port": port}}), ctx);
    }

    fn session(&mut self, run: Run, idle: bool, port: u16, attach: Value, ctx: &egui::Context) {
        let mut link = Link::open(port, ctx);
        let id = link.ask("initialize", json!({"clientID": "verstak", "clientName": "Verstak", "adapterID": "debugpy", "pathFormat": "path", "linesStartAt1": true, "columnsStartAt1": true, "supportsVariableType": true}));
        let id = HashMap::from([(id, Want::Nothing)]);
        self.sess.push(Sess { id: self.next, run, link, idle, ready: false, wants: id, paused: None, attach });
        self.next += 1;
    }

    /// The program has ended (or is being started anew).
    pub fn over(&mut self, run: Run) {
        self.sess.retain(|s| s.run != run);
        self.runs.retain(|r| *r != run);
        self.stops.retain(|s| self.sess.iter().any(|x| x.id == s.sess));
    }

    pub fn on(&self, run: Run) -> bool {
        self.runs.contains(&run)
    }
    /// It came to the project's code.
    pub fn begun(&self, run: Run) -> bool {
        self.begun.contains(&run)
    }
    pub fn active(&self) -> bool {
        !self.runs.is_empty()
    }
    /// It runs, and has been told where to stop.
    pub fn ready(&self) -> bool {
        self.sess.iter().any(|s| s.ready && !s.idle)
    }
    pub fn stop(&self) -> Option<&Stop> {
        self.stops.last()
    }
    /// What the shown stop is of.
    pub fn stopped(&self) -> Option<Run> {
        let s = self.stop()?;
        self.sess.iter().find(|x| x.id == s.sess).map(|x| x.run)
    }

    fn ask(&mut self, sess: u64, command: &str, args: Value, w: Want) {
        if let Some(s) = self.sess.iter_mut().find(|s| s.id == sess) {
            let id = s.link.ask(command, args);
            s.wants.insert(id, w);
        }
    }

    // ---- places to stop at

    /// Puts one there or takes it away.
    pub fn toggle(&mut self, p: &Path, line: usize, text: String) {
        let v = self.breaks.entry(p.into()).or_default();
        match v.iter().position(|b| b.line == line) {
            Some(i) => _ = v.remove(i),
            None => {
                v.push(Break { line, on: true, text, ..Default::default() });
                v.sort_by_key(|b| b.line);
            }
        }
        self.told(p);
    }

    /// The file's places have changed: those that run are told.
    pub fn told(&mut self, p: &Path) {
        for id in self.sess.iter().filter(|s| s.ready && !s.idle).map(|s| s.id).collect::<Vec<_>>() {
            self.tell(id, p);
        }
        if self.breaks.get(p).is_some_and(Vec::is_empty) {
            self.breaks.remove(p);
        }
    }

    fn tell(&mut self, sess: u64, p: &Path) {
        let mut lines = Vec::new();
        let mut v = Vec::new();
        for b in self.breaks.get(p).into_iter().flatten().filter(|b| b.on) {
            let mut x = json!({"line": b.line + 1});
            for (k, s) in [("condition", &b.cond), ("logMessage", &b.say)] {
                if !s.trim().is_empty() {
                    x[k] = json!(s.trim());
                }
            }
            lines.push(b.line);
            v.push(x);
        }
        if let Some((f, l)) = &self.once
            && f == p
        {
            // (Whatever else is said of the line, here it stops.)
            if let Some(i) = lines.iter().position(|x| x == l) {
                lines.remove(i);
                v.remove(i);
            }
            v.push(json!({"line": l + 1}));
        }
        self.ask(sess, "setBreakpoints", json!({"source": {"path": p}, "breakpoints": v}), Want::Breaks(p.into(), lines));
    }

    pub fn told_errors(&mut self) {
        for id in self.sess.iter().filter(|s| s.ready && !s.idle).map(|s| s.id).collect::<Vec<_>>() {
            self.tell_errors(id);
        }
    }

    fn tell_errors(&mut self, sess: u64) {
        let f: &[&str] = if self.errors { &["uncaught", "userUnhandled"] } else { &[] };
        self.ask(sess, "setExceptionBreakpoints", json!({"filters": f}), Want::Nothing);
    }

    // ---- going on

    pub fn go(&mut self, how: Go) {
        let Some(s) = self.stops.pop() else { return };
        let c = match how {
            Go::On => "continue",
            Go::Over => "next",
            Go::Into => "stepIn",
            Go::Out => "stepOut",
        };
        self.ask(s.sess, c, json!({"threadId": s.thread}), Want::Nothing);
        // (Its other threads go on as well.)
        self.stops.retain(|x| x.sess != s.sess);
    }

    /// On to this line, wherever else it may stop before it.
    pub fn go_to(&mut self, p: &Path, line: usize) {
        if self.stops.is_empty() {
            return;
        }
        self.once = Some((p.into(), line));
        self.told(p);
        self.go(Go::On);
    }

    pub fn pause(&mut self) {
        for id in self.sess.iter().filter(|s| s.ready && !s.idle).map(|s| s.id).collect::<Vec<_>>() {
            self.ask(id, "threads", json!({}), Want::Threads(Instant::now()));
        }
    }

    // ---- values

    pub fn choose(&mut self, frame: usize) {
        if let Some(s) = self.stops.last_mut().filter(|s| frame < s.frames.len()) {
            s.at = frame;
            self.look();
        }
    }

    /// The shown frame's values, asked (again: they may have been changed).
    pub fn look(&mut self) {
        let Some(s) = self.stops.last_mut() else { return };
        let Some(f) = s.frame().map(|f| f.id) else { return };
        s.asked.clear();
        let (key, sess) = (s.key, s.sess);
        self.ask(sess, "scopes", json!({"frameId": f}), Want::Scopes(key));
        for w in self.watch.clone() {
            self.eval(&w, Ask::Watch(w.clone()));
        }
    }

    /// What's in the variable, once.
    pub fn open(&mut self, inner: i64) {
        if let Some(s) = self.stops.last_mut()
            && inner != 0
            && s.asked.insert(inner)
        {
            let (key, sess) = (s.key, s.sess);
            self.ask(sess, "variables", json!({"variablesReference": inner}), Want::Vars(key, inner));
        }
    }

    pub fn eval(&mut self, text: &str, what: Ask) {
        let Some(s) = self.stop() else { return };
        let Some(f) = s.frame().map(|f| f.id) else { return };
        let (key, sess) = (s.key, s.sess);
        let context = match what {
            Ask::Watch(_) => "watch",
            Ask::Hover(..) => "hover",
            Ask::Console | Ask::Set => "repl",
        };
        self.ask(sess, "evaluate", json!({"expression": text, "frameId": f, "context": context}), Want::Eval(key, what));
    }

    pub fn say(&mut self, how: Say, s: String) {
        self.log.extend(s.lines().map(|l| (how, l.to_string())));
        let n = self.log.len().saturating_sub(3000);
        self.log.drain(..n);
    }

    // ---- what has come

    pub fn poll(&mut self, ctx: &egui::Context) -> Vec<News> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.sess.len() {
            let id = self.sess[i].id;
            let mut gone = false;
            while let Some(s) = self.sess.iter().find(|s| s.id == id)
                && let Ok(m) = s.link.rx.try_recv()
            {
                let Some(m) = m else {
                    gone = true;
                    break;
                };
                if m["type"] == "event" { self.event(id, &m, ctx, &mut out) } else { self.answer(id, &m, &mut out) }
            }
            if gone || self.sess.get(i).is_none_or(|s| s.id != id) {
                self.sess.retain(|s| s.id != id);
                self.stops.retain(|s| s.sess != id);
            } else {
                i += 1;
            }
        }
        out
    }

    fn event(&mut self, id: u64, m: &Value, ctx: &egui::Context, out: &mut Vec<News>) {
        let b = &m["body"];
        let Some(k) = self.sess.iter().position(|s| s.id == id) else { return };
        match m["event"].as_str().unwrap_or_default() {
            "initialized" => {
                if !self.sess[k].idle {
                    for p in self.breaks.keys().cloned().collect::<Vec<_>>() {
                        self.tell(id, &p);
                    }
                    self.tell_errors(id);
                    self.begun.push(self.sess[k].run);
                }
                self.ask(id, "configurationDone", json!({}), Want::Nothing);
                self.sess[k].ready = true;
            }
            // Another process of the same program.
            "debugpyAttach" => {
                let port = b["connect"]["port"].as_u64().unwrap_or(0) as u16;
                self.session(self.sess[k].run, false, port, json!({"connect": b["connect"], "subProcessId": b["subProcessId"]}), ctx);
            }
            // (Let go at once: the adapter waits for us, holding the output.)
            "terminated" => {
                self.sess.remove(k);
                self.stops.retain(|s| s.sess != id);
            }
            "stopped" => {
                let clean = |s: &Value| s.as_str().unwrap_or_default().split("(note:").next().unwrap_or_default().trim().to_string();
                let thread = b["threadId"].as_i64().unwrap_or(0);
                let why = match b["reason"].as_str().unwrap_or_default() {
                    "exception" => {
                        let name = clean(&b["text"]);
                        if PLAIN.contains(&name.rsplit('.').next().unwrap_or_default()) {
                            self.ask(id, "continue", json!({"threadId": thread}), Want::Nothing);
                            return;
                        }
                        let said = b["description"].as_str().filter(|s| !s.ends_with("exception: no description")).unwrap_or_default();
                        Why::Error(name, said.trim().into())
                    }
                    "step" => Why::Step,
                    "pause" => Why::Pause,
                    _ => Why::Break,
                };
                if let Some((p, _)) = self.once.take() {
                    self.told(&p);
                }
                // (All the threads are paused, and it may tell of another one.)
                let thread = self.sess[k].paused.take().filter(|_| why == Why::Pause).unwrap_or(thread);
                let key = self.next;
                self.next += 1;
                self.stops.push(Stop { key, sess: id, thread, since: Instant::now(), why, frames: Vec::new(), at: 0, scopes: Vec::new(), vars: HashMap::new(), asked: HashSet::new(), watched: HashMap::new() });
                self.ask(id, "stackTrace", json!({"threadId": thread}), Want::Frames(key));
            }
            "continued" => {
                // (Of the last step, it may come after the next stop: then
                // that one's thread is another, or it was asked by us.)
                if b["allThreadsContinued"] != json!(true) {
                    let t = b["threadId"].as_i64();
                    self.stops.retain(|s| s.sess != id || Some(s.thread) != t);
                }
            }
            "breakpoint" => {
                let x = &b["breakpoint"];
                if let (Some(p), Some(l), Some(sure)) = (x["source"]["path"].as_str(), x["line"].as_u64(), x["verified"].as_bool())
                    && let Some(b) = self.breaks.get_mut(Path::new(p)).and_then(|v| v.iter_mut().find(|b| b.line as u64 + 1 == l))
                {
                    b.sure = Some(sure);
                }
            }
            "output" => {
                let s = b["output"].as_str().unwrap_or_default();
                match b["category"].as_str() {
                    Some("telemetry") => {}
                    Some("important") => {
                        // (A place's condition that can't be told.)
                        let first = s.trim_start_matches("pydevd:").trim().lines().next().unwrap_or_default().replace("Error while evaluating expression in conditional breakpoint", t("Условие точки остановки не вычисляется", "A breakpoint's condition can't be told"));
                        let l = format!("{first}: {}", last(s));
                        self.say(Say::Wrong, l.clone());
                        out.push(News::Wrong(l));
                    }
                    _ => self.say(Say::Line, s.trim_end().into()),
                }
            }
            _ => {}
        }
    }

    fn answer(&mut self, id: u64, m: &Value, out: &mut Vec<News>) {
        let Some(s) = self.sess.iter_mut().find(|s| s.id == id) else { return };
        let ok = m["success"] == json!(true);
        let run = s.run;
        let b = &m["body"];
        if m["command"] == "initialize" {
            let mut a = s.attach.clone();
            a["django"] = json!(true);
            a["justMyCode"] = json!(!self.library);
            a["variablePresentation"] = json!({"special": "hide", "function": "hide", "class": "hide", "protected": "inline"});
            let id = s.link.ask("attach", a);
            s.wants.insert(id, Want::Nothing);
            return;
        }
        let Some(w) = m["request_seq"].as_u64().and_then(|n| s.wants.remove(&n)) else { return };
        let list = |k: &str| b[k].as_array().cloned().unwrap_or_default();
        let stop = |v: &mut Vec<Stop>, key: u64| v.iter().position(|s| s.key == key);
        match w {
            Want::Nothing => {}
            Want::Breaks(p, lines) => {
                if let Some(v) = self.breaks.get_mut(&p) {
                    for (l, x) in lines.iter().zip(list("breakpoints")) {
                        if let Some(b) = v.iter_mut().find(|b| b.line == *l) {
                            b.sure = x["verified"].as_bool();
                        }
                    }
                }
            }
            Want::Frames(key) => {
                let Some(i) = stop(&mut self.stops, key) else { return };
                let library = self.library;
                let mut v: Vec<Frame> = list("stackFrames")
                    .iter()
                    .filter(|f| library || f["presentationHint"] != "subtle")
                    .filter_map(|f| {
                        let path = PathBuf::from(f["source"]["path"].as_str()?);
                        let name = f["name"].as_str()?.replace("(Current frame)", "").replace("Django Template", t("Шаблон", "Template")).trim().to_string();
                        path.is_file().then(|| Frame { id: f["id"].as_i64().unwrap_or(0), name, path: crate::os::real(&path), line: f["line"].as_u64().unwrap_or(1).saturating_sub(1) as usize })
                    })
                    .collect();
                // (How it was all begun tells nothing.)
                while v.len() > 1 && v.last().is_some_and(|f| f.path.ends_with("manage.py")) {
                    v.pop();
                }
                // (Told to pause, that thread may not have come to it yet.)
                let s = &mut self.stops[i];
                if s.why == Why::Pause && v.is_empty() && s.since.elapsed() < Duration::from_millis(1500) {
                    let thread = s.thread;
                    self.ask(id, "stackTrace", json!({"threadId": thread}), Want::Frames(key));
                    return;
                }
                s.frames = v;
                out.push(News::Stopped);
                if i + 1 == self.stops.len() {
                    self.look();
                }
            }
            Want::Scopes(key) => {
                let Some(i) = stop(&mut self.stops, key) else { return };
                let s = &mut self.stops[i];
                s.scopes = list("scopes").iter().map(|v| Var::of(v, "name", "")).collect();
                s.vars.clear();
                if let Some(f) = s.scopes.first().map(|s| s.inner)
                    && i + 1 == self.stops.len()
                {
                    self.open(f);
                }
            }
            Want::Vars(key, inner) => {
                if let Some(i) = stop(&mut self.stops, key) {
                    // (A template has these for its own.)
                    let own = |v: &Var| !["True", "False", "None", "DEFAULT_MESSAGE_LEVELS"].contains(&v.name.as_str());
                    self.stops[i].vars.insert(inner, list("variables").iter().map(|v| Var::of(v, "name", "value")).filter(own).collect());
                }
            }
            Want::Eval(key, what) => {
                let r = if ok { Ok(Var::of(b, "", "result")) } else { Err(last(m["message"].as_str().unwrap_or("?"))) };
                match what {
                    Ask::Watch(e) => {
                        if let Some(i) = stop(&mut self.stops, key) {
                            let r = r.map(|v| Var { name: e.clone(), eval: Some(e.clone()), value: if v.value.is_empty() { "None".into() } else { v.value }, ..v });
                            self.stops[i].watched.insert(e, r);
                        }
                    }
                    Ask::Hover(k, at) => {
                        if let Ok(v) = r {
                            out.push(News::Hover(k, at, if v.kind.is_empty() { v.value } else { format!("{}  ({})", v.value, v.kind) }));
                        }
                    }
                    Ask::Console | Ask::Set => {
                        match r {
                            Ok(v) if v.value.is_empty() => {}
                            Ok(v) => self.say(Say::Answer, v.value),
                            Err(e) => {
                                if what == Ask::Set {
                                    out.push(News::Wrong(e.clone()));
                                }
                                self.say(Say::Wrong, e);
                            }
                        }
                        if self.stop().is_some_and(|s| s.key == key) {
                            self.look();
                        }
                    }
                }
            }
            Want::Threads(from) => {
                let v = list("threads");
                let n = |t: &Value| t["name"].as_str().unwrap_or_default().to_string();
                // (A site's requests have threads of their own; that it has
                // begun one, the debugger learns in a moment.)
                let t = if run == Run::Site { v.iter().rfind(|t| !["MainThread", "django-main-thread"].contains(&n(t).as_str())) } else { v.first() };
                match t.and_then(|t| t["id"].as_i64()) {
                    Some(t) => {
                        s.paused = Some(t);
                        self.ask(id, "pause", json!({"threadId": t}), Want::Nothing);
                    }
                    None if from.elapsed() < Duration::from_millis(700) => self.ask(id, "threads", json!({}), Want::Threads(from)),
                    None => out.push(News::Idle),
                }
            }
        }
    }
}

/// The whole name with what it's of: `self.name` where `name` is.
pub fn whole_name(line: &str, col: usize) -> Option<String> {
    let v: Vec<char> = line.chars().collect();
    let word = |c: &char| c.is_alphanumeric() || *c == '_';
    let mut z = col;
    while v.get(z).is_some_and(word) {
        z += 1;
    }
    let mut a = col.min(v.len());
    while a > 0 && (word(&v[a - 1]) || (v[a - 1] == '.' && a > 1 && word(&v[a - 2]))) {
        a -= 1;
    }
    let s: String = v.get(a..z)?.iter().collect();
    (s.starts_with(|c: char| c.is_alphabetic() || c == '_') && !(a > 0 && v[a - 1] == '.')).then_some(s)
}

/// The values said by the lines: each name's by the last line, not after
/// `now`, that has it.
pub fn by_lines(lines: &[(usize, String)], now: usize, vars: &[Var]) -> Vec<(usize, String)> {
    let mut out: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for v in vars.iter().take(80).filter(|v| !v.value.is_empty() && v.name != "self" && v.name != "cls" && v.name.chars().all(|c| c.is_alphanumeric() || c == '_')) {
        let has = |s: &str| {
            s.match_indices(&v.name).any(|(i, _)| {
                let word = |c: char| c.is_alphanumeric() || c == '_';
                !s[..i].ends_with(|c| word(c) || c == '.' || c == '"' || c == '\'') && !s[i + v.name.len()..].starts_with(word)
            })
        };
        if let Some((l, _)) = lines.iter().rfind(|(l, s)| *l <= now && has(s)) {
            let mut s: String = v.value.chars().take(60).collect::<String>().replace('\n', " ");
            if v.value.chars().count() > 60 {
                s.push('…');
            }
            out.entry(*l).or_default().push(format!("{} = {s}", v.name));
        }
    }
    out.into_iter().map(|(l, v)| (l, v.join("   "))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Kind;

    fn at(b: &Buffer, lines: &[usize]) -> Vec<Break> {
        lines.iter().map(|l| Break { line: *l, on: true, text: line_text(b, *l), ..Default::default() }).collect()
    }

    #[test]
    fn places_go_with_their_lines() {
        const TEXT: &str = "a = 1\nif a:\n    b = 2\n    c = 3\nd = 4\n";
        let run = |lines: &[usize], f: &dyn Fn(&mut Buffer)| {
            let mut b = Buffer::new(TEXT);
            let mut v = at(&b, lines);
            f(&mut b);
            let all = std::mem::take(&mut b.shifts);
            shift(&mut v, &b, &all);
            v.iter().map(|x| (x.line, x.text.clone())).collect::<Vec<_>>()
        };
        let is = |v: &[(usize, &str)]| v.iter().map(|x| (x.0, x.1.to_string())).collect::<Vec<_>>();
        let put = |b: &mut Buffer, r: std::ops::Range<usize>, s: &str| _ = b.apply(vec![(r, s.into())], Kind::Other);
        // A line put before, in the middle of the text and at the line's own start.
        assert_eq!(run(&[2], &|b| put(b, 0..0, "x\n")), is(&[(3, "b = 2")]));
        assert_eq!(run(&[2], &|b| { let s = b.line_start(2); put(b, s..s, "\n") }), is(&[(3, "b = 2")]));
        assert_eq!(run(&[2], &|b| { let s = b.line_indent(2); put(b, s..s, "\n    ") }), is(&[(3, "b = 2")]));
        // After the line's end it stays; written into, it stays.
        assert_eq!(run(&[2], &|b| { let e = b.line_end(2); put(b, e..e, "\n    ") }), is(&[(2, "b = 2")]));
        assert_eq!(run(&[2], &|b| { let e = b.line_end(2); put(b, e..e, "0") }), is(&[(2, "b = 20")]));
        assert_eq!(run(&[2], &|b| { let e = b.line_indent(2); put(b, e..e, "x") }), is(&[(2, "xb = 2")]));
        // Taken out: it goes; the next one's comes up.
        assert_eq!(run(&[2, 3], &|b| { let r = b.line_start(2)..b.line_start(3); put(b, r, "") }), is(&[(2, "c = 3")]));
        assert_eq!(run(&[4], &|b| { let r = b.line_start(1)..b.line_start(4); put(b, r, "") }), is(&[(1, "d = 4")]));
        // Two lines change places, both written anew.
        assert_eq!(run(&[2], &|b| { let r = b.line_start(2)..b.line_end(3); put(b, r, "    c = 3\n    b = 2") }), is(&[(3, "b = 2")]));
        // Joined with the line over it.
        assert_eq!(run(&[2], &|b| { let r = b.line_end(1)..b.line_indent(2); put(b, r, " ") }), is(&[(1, "if a: b = 2")]));
        // Undone.
        assert_eq!(run(&[4], &|b| { put(b, 0..0, "x\ny\n"); b.undo(); }), is(&[(4, "d = 4")]));
        let b = Buffer::new(&format!("# new\n# new\n{TEXT}"));
        let mut v = at(&Buffer::new(TEXT), &[0, 4]);
        settle(&mut v, &b);
        assert_eq!(v.iter().map(|x| x.line).collect::<Vec<_>>(), [2, 6]);
    }

    #[test]
    fn names_and_values() {
        let l = "    x = self.item.name + f(b).c";
        assert_eq!(whole_name(l, 18).as_deref(), Some("self.item.name"));
        assert_eq!(whole_name(l, 13).as_deref(), Some("self.item"));
        assert_eq!(whole_name(l, 4).as_deref(), Some("x"));
        assert_eq!(whole_name(l, 30), None);
        let v = |n: &str, x: &str| Var { name: n.into(), value: x.into(), kind: String::new(), eval: None, inner: 0 };
        let lines: Vec<(usize, String)> = ["def f(a, b):", "    c = a.b", "    d = \"c\"", "    return c"].iter().enumerate().map(|(i, s)| (i + 10, s.to_string())).collect();
        let got = by_lines(&lines, 12, &[v("a", "1"), v("b", "2"), v("c", "3"), v("self", "x"), v("d", "4")]);
        assert_eq!(got, [(10, "b = 2".into()), (11, "a = 1   c = 3".into()), (12, "d = 4".into())]);
    }

    #[test]
    fn finds_its_version() {
        let d = std::env::temp_dir().join(format!("verstak-dap-{}", std::process::id()));
        let py = d.join("bin/python");
        std::fs::create_dir_all(py.parent().unwrap()).unwrap();
        for (cfg, v) in [("home = /x\nversion_info = 3.14.2\n", "3.14"), ("version = 3.9.21\n", "3.9")] {
            std::fs::write(d.join("pyvenv.cfg"), cfg).unwrap();
            assert_eq!(version(&py).as_deref(), Some(v));
        }
        let (at, steps) = get(&d, &py);
        assert!(at.ends_with(Path::new("debug").join("3.9").join("debugpy")) && !steps.is_empty());
        std::fs::create_dir_all(&at).unwrap();
        std::fs::write(at.join("__main__.py"), "").unwrap();
        assert!(get(&d, &py).1.is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }
}
