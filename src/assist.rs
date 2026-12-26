//! What the editor knows about the code: hints while typing, what's wrong,
//! where a thing is made and used, renaming, fixes, formatting. Language
//! servers know most of it, `django::scan` the rest.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

use serde_json::{Value, json};

use super::*;
use crate::django::scan::{self, Facts};
use crate::lsp::{Enc, Kind, News, Server, Start, snippet, uri};
use crate::os;
use crate::proc::Step;
use crate::view::{Level, Mark};

/// What's installed for it, to the version: tried together.
const PY: &[&str] = &["ty==1.5.0", "ruff==0.17.8"];
/// What Django's classes are, for ty: without it a model's fields aren't
/// known. Kept apart: nothing is added to the project.
const STUBS: &[&str] = &["django-stubs==6.1.4", "django-stubs-ext==6.1.4"];
const NODE: &str = "nodejs-wheel==24.19.0";
const WEB: &[(&str, &str)] = &[("typescript", "7.1.2"), ("vscode-langservers-extracted", "4.10.0")];
/// Longer texts are left alone.
const MOST: usize = 1_000_000;

type Files = BTreeMap<PathBuf, SystemTime>;

#[derive(Default)]
struct Slot {
    server: Option<Server>,
    fails: u32,
    when: Option<Instant>,
    /// What it said when it fell.
    words: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Wrong {
    range: Value,
    pub level: Level,
    pub text: String,
    pub code: String,
    raw: Value,
}

/// The text the caret is in, as the servers have it.
#[derive(Clone, PartialEq, Debug)]
struct Here {
    doc: usize,
    /// The file's (or the cell's) number.
    key: u64,
    path: PathBuf,
    lang: Lang,
    /// Lines before it: of a notebook, all its cells are one text.
    lead: usize,
}

struct Item {
    label: String,
    sign: char,
    detail: String,
    about: String,
    insert: String,
    snippet: bool,
    /// From where the typed text is taken over.
    start: usize,
    tail: usize,
    rank: u8,
    sort: String,
    filter: String,
    /// The server's own words, to ask for more or to change more.
    raw: Option<(Kind, Value)>,
    asked: bool,
}

pub struct Popup {
    key: u64,
    /// The caret's place it's for.
    at: usize,
    start: usize,
    items: Vec<Item>,
    /// Those that fit what's typed, best first.
    fit: Vec<usize>,
    sel: usize,
    moved: bool,
    /// The list is a part: asked again as more is typed.
    part: bool,
    waits: bool,
    /// How many are of our own; the rest, while it waits, are of the last
    /// answer: the list doesn't blink, and Enter finds it.
    own: usize,
    before: String,
}

struct Hover {
    key: u64,
    at: usize,
    rect: Rect,
    text: String,
    /// The debugger's: what it is right now.
    value: String,
    wrong: Vec<(Level, String)>,
}

struct Sign {
    key: u64,
    label: String,
    /// The argument being written, in characters of the label.
    now: Range<usize>,
}

#[derive(Clone)]
enum Do {
    Go(PathBuf, Value, Enc),
    Fix(Kind, Value),
}

pub struct Choices {
    title: String,
    rows: Vec<(String, String, Do)>,
    sel: usize,
    keys: Keys,
}

/// What was pressed for the list in this frame.
#[derive(Default)]
struct Keys {
    by: isize,
    enter: bool,
    esc: bool,
}

enum Want {
    Hints { key: u64 },
    More { label: String },
    Added { key: u64 },
    Hover { key: u64, at: usize },
    Sign { key: u64 },
    Define,
    Refs { word: String },
    Rename,
    Format { doc: u64, rev: u64, save: bool },
    Fixes { kind: Kind },
    Fix,
    Pull(PathBuf),
    Nothing,
}

#[derive(Default)]
pub struct Assist {
    slots: BTreeMap<Kind, Slot>,
    tools: BTreeMap<Kind, Start>,
    looked: Option<Instant>,
    sent: HashMap<(Kind, PathBuf), u64>,
    wants: HashMap<(Kind, u64), Want>,
    /// The hints last asked for; older answers are late.
    asked: Option<(Kind, u64)>,
    pub wrong: HashMap<PathBuf, BTreeMap<Kind, Vec<Wrong>>>,
    pub popup: Option<Popup>,
    hover: Option<Hover>,
    sign: Option<Sign>,
    pub choices: Option<Choices>,
    fixes_left: usize,
    back: Vec<(PathBuf, usize)>,
    pub facts: Arc<Facts>,
    facts_n: u64,
    files: Arc<Files>,
    facts_rx: Option<Receiver<Option<(Facts, Files)>>>,
    scanned: Option<Instant>,
    /// A letter just typed; the text and the caret before it.
    typed: Option<char>,
    was: (u64, u64, usize),
    /// Formatting before a save: until when it's waited for.
    saving: Option<(u64, Instant)>,
}

/// Which servers a text is shown to; the first is asked for hints.
fn kinds(l: Lang) -> &'static [Kind] {
    match l {
        Lang::Python => &[Kind::Ty, Kind::Ruff],
        Lang::Html => &[Kind::Html],
        Lang::Css => &[Kind::Css],
        Lang::Json => &[Kind::Json],
        Lang::Js | Lang::Ts | Lang::Tsx => &[Kind::Ts],
        Lang::Plain => &[],
    }
}

fn lang_id(l: Lang, p: &Path) -> &'static str {
    let ext = p.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    match (l, ext.as_str()) {
        (Lang::Css, "scss") => "scss",
        (Lang::Css, "less") => "less",
        (Lang::Js, "jsx") => "javascriptreact",
        (Lang::Python, _) => "python",
        (Lang::Html, _) => "html",
        (Lang::Css, _) => "css",
        (Lang::Json, _) => "json",
        (Lang::Js, _) => "javascript",
        (Lang::Ts, _) => "typescript",
        (Lang::Tsx, _) => "typescriptreact",
        (Lang::Plain, _) => "plaintext",
    }
}

pub(super) fn tools_dir() -> PathBuf {
    if cfg!(test) {
        return std::env::var_os("VERSTAK_TOOLS").unwrap_or("/no/such".into()).into();
    }
    std::env::var_os("VERSTAK_TOOLS").map(PathBuf::from).unwrap_or_else(|| dirs::data_local_dir().unwrap_or_default().join("verstak").join("tools"))
}

fn exe(dir: &Path, name: &str) -> PathBuf {
    dir.join(if cfg!(windows) { format!("Scripts/{name}.exe") } else { format!("bin/{name}") })
}

/// (Tests have only what they're given.)
fn on_path(name: &str) -> Option<PathBuf> {
    if cfg!(test) { None } else { os::find(name) }
}

fn pins() -> String {
    format!("{} {} {NODE} {WEB:?}", PY.join(" "), STUBS.join(" "))
}

/// The servers there are, and how each is started.
fn tools(root: &Path, python: Option<&Path>) -> BTreeMap<Kind, Start> {
    let mut v = BTreeMap::new();
    let dir = tools_dir();
    let venv = python.and_then(|p| p.parent()?.parent());
    let there = |p: PathBuf| Some(p).filter(|p| p.is_file());
    let mut add = |k, program, args: &[&str], settings| {
        v.insert(k, Start { program, args: args.iter().map(|a| a.to_string()).collect(), root: root.into(), settings, stamp: None });
    };
    if let Some(p) = there(exe(&dir.join("py"), "ty")).or_else(|| on_path("ty")) {
        let mut env = json!({"extra-paths": [dir.join("stubs")]});
        if let Some(v) = venv {
            env["python"] = json!(v);
        }
        add(Kind::Ty, p, &["server"], json!({"ty": {"configuration": {"environment": env}}, "configuration": {"environment": env}}));
    }
    // (The project's own ruff knows its rules best.)
    if let Some(p) = venv.and_then(|v| there(exe(v, "ruff"))).or_else(|| there(exe(&dir.join("py"), "ruff"))).or_else(|| on_path("ruff")) {
        let s = json!({"configurationPreference": "filesystemFirst", "lint": {"select": ["E4", "E7", "E9", "F"]}});
        add(Kind::Ruff, p, &["server"], json!({"settings": s, "ruff": s}));
    }
    let mods = dir.join("web/node_modules");
    if let Some(node) = os::find("node").or_else(|| there(exe(&dir.join("py"), "node"))) {
        let all = json!({"provideFormatter": true, "embeddedLanguages": {"css": true, "javascript": false}, "html": {}, "css": {"validate": true}, "scss": {"validate": true}, "less": {"validate": true}, "json": {"validate": {"enable": true}}});
        for (k, name) in [(Kind::Html, "html"), (Kind::Css, "css"), (Kind::Json, "json")] {
            if let Some(p) = there(mods.join(format!("vscode-langservers-extracted/bin/vscode-{name}-language-server"))) {
                add(k, node.clone(), &[&p.to_string_lossy(), "--stdio"], all.clone());
            }
        }
    }
    let own = std::fs::read_dir(mods.join("@typescript")).into_iter().flatten().flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("typescript-")));
    if let Some(p) = own.and_then(|d| there(d.join("lib").join(if cfg!(windows) { "tsc.exe" } else { "tsc" }))) {
        add(Kind::Ts, p, &["--lsp", "--stdio"], json!({}));
    }
    // (Packages put in or taken out, by whatever means: ty looks anew.)
    if let (Some(s), Some(venv)) = (v.get_mut(&Kind::Ty), venv) {
        let libs = std::fs::read_dir(venv.join("lib")).into_iter().flatten().flatten().map(|e| e.path().join("site-packages")).chain([venv.join("Lib/site-packages")]);
        s.stamp = libs.filter_map(|d| d.metadata().ok()?.modified().ok()).max();
    }
    v
}

/// The sign and the colour of a kind of thing.
fn sign(n: u64) -> char {
    match n {
        2..=4 => 'm',
        5 | 10 | 20 => 'f',
        7 | 8 | 13 | 22 | 25 => 'k',
        9 | 17 | 19 => 'p',
        14 => 'w',
        12 | 16 | 21 => 'v',
        15 => 't',
        _ => 'v',
    }
}

fn sign_look(c: char) -> (&'static str, Color32) {
    match c {
        'm' => ("ƒ", look::VIOLET),
        'f' => ("≡", look::BLUE),
        'k' => ("C", look::ORANGE),
        'p' => ("▤", look::TEAL),
        'w' => ("a", look::GRAY),
        't' => ("%", look::GREEN),
        _ => ("x", look::GREEN),
    }
}

/// How well what's typed fits a name (less is better).
fn fits(typed: &str, name: &str) -> Option<u8> {
    if typed.is_empty() || name.starts_with(typed) {
        return Some(0);
    }
    let (a, b) = (typed.to_lowercase(), name.to_lowercase());
    if b.starts_with(&a) {
        return Some(1);
    }
    // (Within, from a word's start: `set` in `queryset` isn't one.)
    if a.chars().count() > 1
        && let Some(i) = b.find(&a)
    {
        let prev = b[..i].chars().last();
        return Some(if prev.is_some_and(|c| !c.is_alphanumeric()) { 2 } else { 3 });
    }
    let mut it = b.chars();
    // (Letters in order, the first being the name's own.)
    (a.chars().next() == b.trim_start_matches('_').chars().next() && a.chars().all(|c| it.any(|x| x == c))).then_some(4)
}

fn doc_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(doc_text).collect::<Vec<_>>().join("\n\n"),
        Value::Object(o) => match (o.get("language").and_then(Value::as_str), o.get("value").and_then(Value::as_str)) {
            (Some(l), Some(s)) => format!("```{l}\n{s}\n```"),
            (_, Some(s)) => s.into(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

fn word(c: char, l: Lang) -> bool {
    c.is_alphanumeric() || c == '_' || (c == '$' && l != Lang::Python) || (c == '-' && matches!(l, Lang::Css | Lang::Html))
}

/// What a server says is wrong, unless Django's the one it doesn't know.
fn judged(kind: Kind, v: &Value, facts: &Facts, text: &str, ty: bool) -> Option<Wrong> {
    let code = match &v["code"] {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    let said = v["message"].as_str().unwrap_or("").to_string();
    let mut level = match v["severity"].as_u64().unwrap_or(1) {
        1 => Level::Error,
        2 => Level::Warning,
        _ => Level::Note,
    };
    match kind {
        Kind::Ty => {
            if level == Level::Note {
                return None;
            }
            if code.contains("attribute") {
                static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
                let re = RE.get_or_init(|| regex::Regex::new(r"[Aa]ttribute `(\w+)`").unwrap());
                let name = re.captures(&said).map(|c| c.get(1).unwrap().as_str());
                // (`short.short_description = …` is Django's way too.)
                if said.contains("on type `def ") || name.is_some_and(|n| facts.made(n, text)) {
                    return None;
                }
            }
            // (May be None: worth a look, not an error.)
            if code.contains("union") || code.contains("possibly") {
                level = Level::Warning;
            }
        }
        Kind::Ruff => {
            if ty && (code == "F821" || code.is_empty() || code == "invalid-syntax") {
                return None;
            }
            level = if code == "F821" || code.is_empty() || code == "invalid-syntax" { Level::Error } else { Level::Warning };
        }
        // (What's Django's was blanked out: what's left may look broken.)
        Kind::Html if text.contains("{%") || text.contains("{{") => return None,
        _ => {}
    }
    Some(Wrong { range: v["range"].clone(), level, text: said, code, raw: v.clone() })
}

impl Assist {
    fn caps(&self, k: Kind) -> Option<&crate::lsp::Caps> {
        self.slots.get(&k)?.server.as_ref()?.caps.as_ref()
    }
    fn enc(&self, k: Kind) -> Enc {
        self.caps(k).map(|c| c.enc).unwrap_or_default()
    }
    fn server(&mut self, k: Kind) -> Option<&mut Server> {
        self.slots.get_mut(&k)?.server.as_mut()
    }
    fn ask(&mut self, k: Kind, method: &str, params: Value, w: Want) -> Option<u64> {
        let id = self.server(k)?.ask(method, params);
        self.wants.insert((k, id), w);
        Some(id)
    }
    /// Everything is started anew (packages have changed).
    pub fn restart(&mut self) {
        self.slots.clear();
        self.tools.clear();
        self.sent.clear();
        self.wants.clear();
        self.wrong.clear();
        self.looked = None;
        self.quiet();
    }
    /// Another folder.
    pub fn moved(&mut self) {
        *self = Assist { facts_n: self.facts_n + 1, ..Default::default() };
    }
    /// There's somebody to ask about the language: a server, or what we read
    /// from the project ourselves.
    pub fn knows(&self, l: Lang) -> bool {
        matches!(l, Lang::Python | Lang::Html) || kinds(l).iter().any(|k| self.tools.contains_key(k))
    }

    pub fn valued(&mut self, key: u64, at: usize, s: String) {
        if let Some(h) = self.hover.as_mut().filter(|h| (h.key, h.at) == (key, at)) {
            h.value = s;
        }
    }
    #[cfg(test)]
    pub fn value(&self) -> Option<String> {
        self.hover.as_ref().map(|h| h.value.clone()).filter(|v| !v.is_empty())
    }
    pub fn quiet(&mut self) {
        (self.popup, self.hover, self.sign, self.choices) = (None, None, None, None);
    }
    #[cfg(test)]
    pub fn labels(&self) -> Vec<String> {
        self.popup.as_ref().map(|p| p.fit.iter().map(|i| p.items[*i].label.clone()).collect()).unwrap_or_default()
    }
    #[cfg(test)]
    pub fn told(&self) -> (Option<String>, Option<String>) {
        (self.hover.as_ref().map(|h| h.text.clone()), self.sign.as_ref().map(|s| s.label.clone()))
    }
    #[cfg(test)]
    pub fn ready(&self, k: Kind) -> bool {
        self.caps(k).is_some()
    }
    fn sort(p: &mut Popup, b: &Buffer) {
        let at = b.caret().head;
        let mut typed: HashMap<usize, String> = HashMap::new();
        let mut v: Vec<(u8, u8, &str, &str, usize)> = Vec::new();
        for (i, x) in p.items.iter().enumerate() {
            let t = typed.entry(x.start).or_insert_with(|| b.slice(x.start.min(at)..at));
            if let Some(f) = fits(t, &x.filter) {
                v.push((f, x.rank, &x.sort, &x.label, i));
            }
        }
        v.sort();
        let mut seen = HashSet::new();
        p.fit = v.into_iter().filter(|x| seen.insert(x.3)).map(|x| x.4).collect();
        p.sel = 0;
        p.moved = false;
    }
}

impl App {
    fn root(&self) -> Option<PathBuf> {
        self.ide.project.manage.clone().or(self.folder.clone()).or_else(|| self.docs.iter().find_map(|d| Some(d.path.as_ref()?.parent()?.to_path_buf())))
    }

    fn spot(&self) -> Option<Here> {
        if self.ide.orm.front {
            return None;
        }
        let d = self.docs.get(self.active)?;
        match &d.nb {
            None => Some(Here { doc: self.active, key: d.id, path: d.path.clone()?, lang: d.s.lang, lead: 0 }),
            Some(n) if n.cell().kind == crate::notebook::Kind::Code => Some(Here { doc: self.active, key: n.cell().key, path: self.cells_path(d)?, lang: Lang::Python, lead: self.cells_text(n).1 }),
            Some(_) => None,
        }
    }

    /// The name a notebook's cells have for the servers: no such file is made.
    fn cells_path(&self, d: &Doc) -> Option<PathBuf> {
        Some(self.root()?.join(format!("verstak_cells_{}.py", d.id)))
    }

    /// The code of all cells as one text; the lines before the chosen one's.
    fn cells_text(&self, n: &Notebook) -> (String, usize) {
        let mut out: String = self.assist.facts.imports().iter().map(|l| format!("{l}\n")).collect();
        let mut lead = 0;
        for (i, c) in n.cells.iter().enumerate() {
            if i == n.focus {
                lead = out.matches('\n').count();
            }
            if c.kind == crate::notebook::Kind::Code {
                // (`!pip …` isn't Python; its line stays one.)
                for l in c.text().split('\n') {
                    let own = l.trim_start().starts_with(['!', '%']);
                    out += if own { "pass" } else { l };
                    out.push('\n');
                }
            }
        }
        (out, lead)
    }

    fn rev(&self, d: &Doc) -> u64 {
        use std::hash::{Hash, Hasher};
        match &d.nb {
            None => d.b.rev,
            Some(n) => {
                let mut h = std::hash::DefaultHasher::new();
                self.assist.facts_n.hash(&mut h);
                n.cells.iter().for_each(|c| (c.key, c.b.rev).hash(&mut h));
                h.finish()
            }
        }
    }

    /// The servers get the texts as they're now.
    fn sync(&mut self) {
        let mut open = HashSet::new();
        for i in 0..self.docs.len() {
            let d = &self.docs[i];
            let (path, lang) = match &d.nb {
                Some(_) => (self.cells_path(d), Lang::Python),
                None => (d.path.clone(), d.s.lang),
            };
            let Some(path) = path else { continue };
            if d.b.rope.len_bytes() > MOST {
                continue;
            }
            open.insert(path.clone());
            let rev = self.rev(d);
            let mut text = None;
            for k in kinds(lang) {
                // (Ruff has nothing to say of cells.)
                if d.nb.is_some() && *k == Kind::Ruff {
                    continue;
                }
                if self.assist.slots.get(k).is_none_or(|s| s.server.is_none()) || self.assist.sent.get(&(*k, path.clone())) == Some(&rev) {
                    continue;
                }
                let text = text.get_or_insert_with(|| match &d.nb {
                    Some(n) => self.cells_text(n).0,
                    None if lang == Lang::Html => scan::blank(&d.b.rope.to_string()),
                    None => d.b.rope.to_string(),
                });
                let s = self.assist.slots.get_mut(k).and_then(|s| s.server.as_mut()).unwrap();
                s.text(&path, lang_id(lang, &path), text);
                self.assist.sent.insert((*k, path.clone()), rev);
                if s.caps.as_ref().is_some_and(|c| c.pull) && *k == Kind::Ts && self.settings.check {
                    let p = json!({"textDocument": {"uri": uri(&path)}});
                    self.assist.ask(*k, "textDocument/diagnostic", p, Want::Pull(path.clone()));
                }
            }
        }
        for (k, s) in &mut self.assist.slots {
            let Some(s) = &mut s.server else { continue };
            for p in s.docs().filter(|p| !open.contains(*p)).cloned().collect::<Vec<_>>() {
                s.close(&p);
                self.assist.sent.remove(&(*k, p.clone()));
                self.assist.wrong.remove(&p);
            }
        }
    }

    pub(super) fn assist_news(&mut self, ctx: &egui::Context) {
        self.look_at_files(ctx);
        let on = self.settings.hints || self.settings.check;
        let Some(root) = self.root().filter(|_| on) else {
            if !self.assist.slots.is_empty() {
                self.assist.restart();
            }
            return;
        };
        if self.assist.looked.is_none_or(|l| l.elapsed() > Duration::from_secs(3)) {
            self.assist.looked = Some(Instant::now());
            let now = tools(&root, self.ide.project.python.as_deref());
            // (Another venv, another program: the old one goes.)
            let a = &mut self.assist;
            for k in a.tools.keys().filter(|k| now.get(k) != a.tools.get(k)).copied().collect::<Vec<_>>() {
                a.slots.remove(&k);
                a.sent.retain(|(x, _), _| *x != k);
            }
            a.tools = now;
        }
        let need: HashSet<Kind> = self.docs.iter().filter(|d| d.path.is_some() || d.nb.is_some()).flat_map(|d| kinds(if d.nb.is_some() { Lang::Python } else { d.s.lang })).copied().collect();
        for k in need {
            let Some(start) = self.assist.tools.get(&k).cloned() else { continue };
            let slot = self.assist.slots.entry(k).or_default();
            // (One that keeps falling is left alone after a few times.)
            if slot.server.is_none() && slot.fails < 4 && slot.when.is_none_or(|w| w.elapsed() > Duration::from_secs(slot.fails as u64 * 2)) {
                slot.when = Some(Instant::now());
                match Server::start(&start, ctx) {
                    Ok(s) => slot.server = Some(s),
                    Err(e) => (slot.fails, slot.words) = (9, format!("{}: {e}", start.program.display())),
                }
            }
        }
        self.sync();
        let all: Vec<(Kind, News)> = self.assist.slots.iter_mut().filter_map(|(k, s)| Some(s.server.as_mut()?.news().into_iter().map(|n| (*k, n)))).flatten().collect();
        for (k, n) in all {
            match n {
                News::Ready => self.assist.sent.retain(|(x, _), _| *x != k || k != Kind::Ts),
                News::Ended(words) => {
                    let a = &mut self.assist;
                    a.sent.retain(|(x, _), _| *x != k);
                    a.wants.retain(|(x, _), _| *x != k);
                    a.wrong.values_mut().for_each(|w| _ = w.remove(&k));
                    if let Some(s) = a.slots.get_mut(&k) {
                        s.server = None;
                        s.fails += 1;
                        s.words = words.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("").chars().take(300).collect();
                    }
                }
                News::Wrong(p, v) => self.found_wrong(k, p, v),
                News::Edit(e) => _ = self.change(&e, self.assist.enc(k)),
                News::Answer(id, r) => {
                    if let Some(w) = self.assist.wants.remove(&(k, id)) {
                        self.answered(ctx, k, id, w, r);
                    }
                }
            }
        }
        if let Some((id, until)) = self.assist.saving {
            if Instant::now() > until {
                self.assist.saving = None;
                self.save(id, false, ctx);
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
    }

    /// The project's files: what's changed is told to the servers and read.
    fn look_at_files(&mut self, ctx: &egui::Context) {
        let a = &mut self.assist;
        if let Some(rx) = &a.facts_rx {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) | Ok(None) => a.facts_rx = None,
                Ok(Some((facts, files))) => {
                    a.facts_rx = None;
                    let mut changes = Vec::new();
                    if a.facts_n > 0 && !a.files.is_empty() {
                        for (p, t) in &files {
                            match a.files.get(p) {
                                None => changes.push(json!({"uri": uri(p), "type": 1})),
                                Some(x) if x != t => changes.push(json!({"uri": uri(p), "type": 2})),
                                _ => {}
                            }
                        }
                        changes.extend(a.files.keys().filter(|p| !files.contains_key(*p)).map(|p| json!({"uri": uri(p), "type": 3})));
                    }
                    (a.facts, a.files) = (Arc::new(facts), Arc::new(files));
                    a.facts_n += 1;
                    if !changes.is_empty() {
                        for s in a.slots.values_mut().filter_map(|s| s.server.as_mut()) {
                            s.tell("workspace/didChangeWatchedFiles", json!({"changes": changes}));
                        }
                    }
                }
            }
        }
        let Some(f) = &self.folder else { return };
        if a.facts_rx.is_none() && a.scanned.is_none_or(|s| s.elapsed() > Duration::from_secs(4)) && (a.scanned.is_none() || ctx.input(|i| i.focused)) {
            a.scanned = Some(Instant::now());
            let (tx, rx) = channel();
            let (f, old, ctx) = (f.clone(), a.files.clone(), ctx.clone());
            std::thread::spawn(move || {
                let files: Files = files::walk(&f).filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p))).map(|(t, p)| (p, t)).collect();
                let news = files != *old;
                let _ = tx.send(news.then(|| (Facts::read(&f), files)));
                if news {
                    ctx.request_repaint();
                }
            });
            a.facts_rx = Some(rx);
        }
    }

    /// A file of ours was just written: looked at without waiting.
    pub(super) fn assist_saved(&mut self) {
        self.assist.scanned = None;
    }

    fn found_wrong(&mut self, k: Kind, p: PathBuf, v: Vec<Value>) {
        if !self.settings.check {
            return;
        }
        // (Cells have a freer Python, and tell what's wrong when run.)
        let Some(d) = self.docs.iter().find(|d| d.nb.is_none() && d.path.as_ref() == Some(&p)) else { return };
        let text = d.b.rope.to_string();
        let ty = self.assist.slots.get(&Kind::Ty).is_some_and(|s| s.server.is_some());
        let facts = self.assist.facts.clone();
        let list = v.iter().filter_map(|v| judged(k, v, &facts, &text, ty)).take(500).collect();
        self.assist.wrong.entry(p).or_default().insert(k, list);
    }

    /// What's wrong in the text, by place.
    fn wrongs(&self, d: &Doc) -> Vec<(Range<usize>, &Wrong)> {
        if d.nb.is_some() || !self.settings.check {
            return Vec::new();
        }
        let Some(all) = d.path.as_ref().and_then(|p| self.assist.wrong.get(p)) else { return Vec::new() };
        let mut v: Vec<_> = all.iter().flat_map(|(k, w)| w.iter().map(|w| (self.assist.enc(*k), w))).filter_map(|(e, w)| Some((e.range(&d.b.rope, &w.range, 0)?, w))).collect();
        v.sort_by_key(|x| (x.0.start, x.1.level));
        v
    }

    pub(super) fn marks(&self) -> Vec<Mark> {
        self.docs.get(self.active).map(|d| self.wrongs(d).into_iter().map(|(r, w)| Mark { r, level: w.level }).collect()).unwrap_or_default()
    }

    // ---- while typing

    /// Keys that belong to what's shown over the text. Before the text's own.
    pub(super) fn assist_keys(&mut self, ctx: &egui::Context) {
        let here = self.spot();
        let key = here.as_ref().map_or(0, |h| h.key);
        let b = self.docs.get(self.active).map(|d| d.text());
        self.assist.was = b.map_or((0, 0, 0), |b| (key, b.rev, b.caret().head));
        self.assist.typed = ctx.input(|i| {
            i.events.iter().rev().find_map(|e| match e {
                egui::Event::Text(t) => t.chars().next_back(),
                _ => None,
            })
        });
        let Some(h) = here else {
            self.assist.quiet();
            return;
        };
        let none = Modifiers::NONE;
        if self.assist.choices.is_some() {
            self.assist.popup = None;
            return;
        }
        // (Moved by a command, not by typing: the list was for another place.)
        let at = self.assist.was.2;
        if self.assist.popup.as_ref().is_some_and(|p| p.at != at) {
            self.assist.popup = None;
        }
        let shown = self.assist.popup.as_ref().is_some_and(|p| !p.fit.is_empty() && p.key == key);
        if !shown {
            // (One still awaited isn't wanted any more either.)
            if ctx.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Enter)) {
                self.assist.popup = None;
            }
            if (self.assist.sign.is_some() || self.assist.hover.is_some()) && ctx.input_mut(|i| i.consume_key(none, Key::Escape)) {
                (self.assist.sign, self.assist.hover) = (None, None);
            }
            return;
        }
        let p = self.assist.popup.as_mut().unwrap();
        let n = p.fit.len();
        let step = ctx.input_mut(|i| {
            let mut s = 0isize;
            for (k, by) in [(Key::ArrowDown, 1), (Key::ArrowUp, -1), (Key::PageDown, 9), (Key::PageUp, -9)] {
                s += i.count_and_consume_key(none, k) as isize * by;
            }
            s
        });
        if step != 0 {
            p.moved = true;
            p.sel = if step.abs() == 1 { (p.sel as isize + step).rem_euclid(n as isize) as usize } else { (p.sel as isize + step).clamp(0, n as isize - 1) as usize };
        }
        if ctx.input_mut(|i| i.consume_key(none, Key::Escape)) {
            self.assist.popup = None;
            return;
        }
        let it = &p.items[p.fit[p.sel]];
        let at = b_caret(&self.docs[h.doc]);
        let typed = self.docs[h.doc].text().slice(it.start.min(at)..at);
        // (All of it typed already: Enter is a new line.)
        let whole = !p.moved && typed == it.label && (it.insert.is_empty() || it.insert == it.label);
        if whole && ctx.input(|i| i.key_pressed(Key::Enter)) {
            self.assist.popup = None;
            return;
        }
        let tab = ctx.input_mut(|i| i.consume_key(none, Key::Tab));
        if tab && !p.moved && h.lang == Lang::Html {
            let mut done = false;
            self.docs[h.doc].with_text(false, |e| done = e.expand(at));
            if done {
                self.assist.popup = None;
                return;
            }
        }
        if tab || ctx.input_mut(|i| i.consume_key(none, Key::Enter)) {
            self.accept(self.assist.popup.as_ref().unwrap().sel);
        }
    }

    /// Hints for what's before the caret.
    fn suggest(&mut self, by_hand: bool, sign: Option<char>) {
        let old = self.assist.popup.take();
        if let Some((k, id)) = self.assist.asked.take()
            && self.assist.wants.remove(&(k, id)).is_some()
            && let Some(s) = self.assist.server(k)
        {
            s.forget(id);
        }
        let Some(h) = self.spot().filter(|_| self.settings.hints || by_hand) else { return };
        let facts = self.assist.facts.clone();
        let d = &mut self.docs[h.doc];
        let name = d.path.as_ref().and_then(|p| facts.templates.iter().find(|t| &t.path == p)).map(|t| t.name.as_str());
        let (b, s) = match &mut d.nb {
            Some(n) => {
                let c = n.cell_mut();
                (&c.b, &c.s)
            }
            None => (&d.b, &d.s),
        };
        if b.carets.len() > 1 || !b.caret().empty() {
            return;
        }
        let at = b.caret().head;
        let before = b.slice(at.saturating_sub(6000)..at);
        let after = b.slice(at..(at + 200).min(b.len()));
        let own = if h.lang == Lang::Css { None } else { scan::hints(h.lang, &before, &after, &facts, name) };
        let only = own.as_ref().is_some_and(|o| o.only);
        let mut start = at;
        while b.before(start).is_some_and(|c| word(c, h.lang)) {
            start -= 1;
        }
        // (In words of a comment or a string there's nothing to hint.)
        let in_words = matches!(h.lang, Lang::Python | Lang::Js | Lang::Ts | Lang::Tsx) && s.in_text(b.rope.char_to_byte(at)) && sign != Some('/');
        let mut items = Vec::new();
        for (i, o) in own.into_iter().flat_map(|o| o.list.into_iter().map(move |x| (o.typed, x))).enumerate() {
            let (typed, x) = o;
            items.push(Item { sort: format!("{i:04}"), filter: x.label.clone(), start: at - typed.min(at), snippet: !x.insert.is_empty(), label: x.label, sign: x.sign, detail: x.detail, about: String::new(), insert: x.insert, tail: x.tail, rank: x.rank, raw: None, asked: false });
        }
        start = items.iter().map(|i| i.start).fold(start, usize::min);
        let mut p = Popup { key: h.key, at, start, items, fit: Vec::new(), sel: 0, moved: false, part: false, waits: false, own: 0, before };
        p.own = p.items.len();
        // (After a dot all there is is asked for, whatever is typed of it: what
        // has been left out can't be told from what isn't there.)
        let ask_at = if h.lang == Lang::Python && b.before(start) == Some('.') { start } else { at };
        let place = |e: Enc| e.place(&b.rope, ask_at, h.lead);
        if !only && (!in_words || by_hand) && let Some(k) = kinds(h.lang).first().copied().filter(|k| self.assist.caps(*k).is_some_and(|c| c.complete)) {
            let caps = self.assist.caps(k).unwrap();
            let how = match sign.filter(|c| caps.triggers.contains(c)) {
                Some(c) => json!({"triggerKind": 2, "triggerCharacter": c}),
                None => json!({"triggerKind": 1}),
            };
            let q = json!({"textDocument": {"uri": uri(&h.path)}, "position": place(caps.enc), "context": how});
            self.sync();
            p.waits = true;
            if let Some(o) = old.filter(|o| sign.is_none() && o.key == h.key && o.start == p.start) {
                p.items.extend(o.items.into_iter().skip(o.own));
            }
            let id = self.assist.ask(k, "textDocument/completion", q, Want::Hints { key: h.key });
            self.assist.asked = id.map(|id| (k, id));
        }
        Assist::sort(&mut p, self.docs[h.doc].text());
        self.assist.popup = Some(p);
    }

    fn took_hints(&mut self, k: Kind, key: u64, r: Value) {
        let Some(h) = self.spot().filter(|h| h.key == key) else { return };
        let Some(mut p) = self.assist.popup.take().filter(|p| p.key == key) else { return };
        let enc = self.assist.enc(k);
        let facts = self.assist.facts.clone();
        let b = self.docs[h.doc].text();
        p.waits = false;
        let had = p.fit.get(p.sel).filter(|_| p.moved).map(|i| p.items[*i].label.clone());
        p.items.truncate(p.own);
        let list = if r.is_array() { r.as_array() } else { r["items"].as_array() };
        let list = list.map(Vec::as_slice).unwrap_or_default();
        let known: HashSet<&str> = list.iter().filter_map(|v| v["label"].as_str()).collect();
        let mut at = b.caret().head;
        while b.before(at).is_some_and(|c| word(c, h.lang)) {
            at -= 1;
        }
        let object = known.contains("DoesNotExist");
        p.part = r["isIncomplete"] == json!(true) && !(h.lang == Lang::Python && b.before(at) == Some('.'));
        if h.lang == Lang::Python && b.before(at) == Some('.') {
            for (i, x) in scan::members(&p.before, &known, &facts).into_iter().enumerate() {
                p.items.push(Item { sort: format!("{i:04}"), filter: x.label.clone(), start: at, label: x.label, sign: x.sign, detail: x.detail, about: String::new(), insert: String::new(), snippet: false, tail: 0, rank: 1, raw: None, asked: false });
            }
        }
        let fields: HashSet<&str> = if object { facts.models.iter().flat_map(|m| &m.fields).map(|f| f.name.as_str()).collect() } else { HashSet::new() };
        for v in list {
            let Some(label) = v["label"].as_str() else { continue };
            let edit = &v["textEdit"];
            let range = if edit["range"].is_object() { &edit["range"] } else { &edit["insert"] };
            let start = enc.at(&b.rope, &range["start"], h.lead).filter(|s| *s <= at).unwrap_or(at);
            let insert = edit["newText"].as_str().or(v["insertText"].as_str()).unwrap_or("");
            let detail = v["detail"].as_str().or(v["labelDetails"]["description"].as_str()).unwrap_or("").trim_start_matches("bound method ");
            // (`Manager[Author, …].get(pk: int)`: from the name on.)
            let detail = detail.split_once(&format!(".{label}(")).map_or(detail.to_string(), |d| format!("({}", d.1));
            let rank = match label {
                l if l.starts_with("__") => 9,
                l if fields.contains(l) => 0,
                l if l.starts_with('_') => 6,
                "id" | "pk" if object => 1,
                "DoesNotExist" | "MultipleObjectsReturned" | "NotUpdated" => 5,
                // (`asave` after `save`.)
                l if l.strip_prefix('a').is_some_and(|x| known.contains(x)) => 4,
                _ => 2,
            };
            p.items.push(Item {
                label: label.trim().into(),
                sign: if rank == 0 || (rank == 1 && object) { 'f' } else { sign(v["kind"].as_u64().unwrap_or(0)) },
                detail: detail.lines().next().unwrap_or("").into(),
                about: doc_text(&v["documentation"]),
                insert: insert.into(),
                snippet: v["insertTextFormat"] == json!(2),
                start,
                tail: 0,
                rank,
                sort: v["sortText"].as_str().unwrap_or(label).into(),
                filter: v["filterText"].as_str().unwrap_or(label).trim().into(),
                raw: Some((k, v.clone())),
                asked: false,
            });
        }
        p.start = p.items.iter().map(|i| i.start).fold(p.start, usize::min);
        Assist::sort(&mut p, b);
        if let Some(i) = had.and_then(|l| p.fit.iter().position(|i| p.items[*i].label == l)) {
            (p.sel, p.moved) = (i, true);
        }
        self.assist.popup = Some(p);
    }

    fn accept(&mut self, sel: usize) {
        let (Some(h), Some(mut p)) = (self.spot(), self.assist.popup.take()) else { return };
        let Some(i) = p.fit.get(sel).copied() else { return };
        let it = p.items.swap_remove(i);
        let text = if it.insert.is_empty() { it.label.clone() } else { it.insert.clone() };
        let (text, mark) = if it.snippet { snippet(&text) } else { (text.clone(), text.chars().count()..text.chars().count()) };
        let enc = it.raw.as_ref().map(|r| self.assist.enc(r.0)).unwrap_or_default();
        let none = Vec::new();
        let more = it.raw.as_ref().and_then(|r| r.1["additionalTextEdits"].as_array()).unwrap_or(&none);
        self.docs[h.doc].with_text(false, |e| {
            let at = e.b.caret().head;
            let l = e.b.line_of(at);
            let lead = e.b.slice(e.b.line_start(l)..e.b.line_indent(l));
            let main = it.start.min(at)..(at + it.tail).min(e.b.len());
            // (Lines of a snippet go under the line it's in.)
            let shift = |n: usize| n + text.chars().take(n).filter(|c| *c == '\n').count() * lead.chars().count();
            let (a, z) = (shift(mark.start), shift(mark.end));
            // `title=` where there's a `=` already.
            let mut text = text.replace('\n', &format!("\n{lead}"));
            if text.ends_with('=') && e.b.char(main.end) == Some('=') {
                text.pop();
            }
            let mut edits: Vec<(Range<usize>, String)> = more.iter().filter_map(|m| Some((enc.range(&e.b.rope, &m["range"], h.lead)?, m["newText"].as_str()?.to_string()))).filter(|m| m.0.end <= main.start || m.0.start >= main.end).collect();
            edits.push((main.clone(), text));
            edits.sort_by_key(|m| (m.0.start, m.0.end));
            let n = edits.iter().position(|m| m.0 == main).unwrap();
            let places = e.b.apply(edits, crate::buffer::Kind::Other);
            let s = places[n].start;
            e.b.carets_after(vec![Caret { anchor: s + a, head: s + z }]);
            e.sync();
        });
        // An import may come with it, told only when asked.
        if let Some((k, raw)) = it.raw
            && more_later(&raw)
            && self.assist.caps(k).is_some_and(|c| c.resolve)
        {
            self.assist.ask(k, "completionItem/resolve", raw, Want::Added { key: h.key });
        }
        self.assist.was = (0, 0, 0);
        self.assist.typed = None;
        // (`main.models` after a dot, a field's `=`: what's next is asked by typing.)
    }

    /// After the text has taken its keys: hints come, follow, go.
    pub(super) fn assist_text(&mut self, ctx: &egui::Context) {
        let Some(h) = self.spot() else { return };
        let d = &mut self.docs[h.doc];
        let view = match &mut d.nb {
            Some(n) => &mut n.cell_mut().view,
            None => &mut d.view,
        };
        let (under, jump) = (view.under.clone(), view.jump.take());
        let b = d.text();
        let (rev, at, one) = (b.rev, b.caret().head, b.carets.len() == 1 && b.caret().empty());
        let (key0, rev0, at0) = self.assist.was;
        let same = key0 == h.key;
        let changed = same && rev != rev0;
        let typed = self.assist.typed.take().filter(|_| changed && at > at0);
        if jump.is_some() {
            self.assist.quiet();
            self.define(ctx);
            return;
        }
        // The list follows what's typed.
        let mut anew = None;
        if let Some(p) = &mut self.assist.popup {
            let gone = p.key != h.key || !one || at < p.start || (!changed && same && at != at0);
            p.at = at;
            let broke = !gone && changed && !b.rope.slice(p.start..at).chars().all(|c| word(c, h.lang) || p.items.iter().any(|i| i.filter.contains(c)));
            if gone || broke {
                self.assist.popup = None;
            } else if changed {
                if p.part && typed.is_some() {
                    anew = Some(None);
                } else {
                    Assist::sort(p, b);
                    if p.fit.is_empty() && !p.waits {
                        self.assist.popup = None;
                    }
                }
            }
        }
        if let Some(ch) = typed.filter(|_| one) {
            let k = kinds(h.lang).first().copied();
            let caps = k.and_then(|k| self.assist.caps(k));
            let trigger = caps.is_some_and(|c| c.triggers.contains(&ch));
            let w = word(ch, h.lang);
            // (Of a name, its first letter; digits are numbers.)
            let first = w && !ch.is_ascii_digit() && self.assist.popup.is_none() && !(at > 1 && b.char(at.saturating_sub(2)).is_some_and(|c| c.is_ascii_digit()) && !b.char(at.saturating_sub(2)).is_some_and(|c| word(c, h.lang) && !c.is_ascii_digit()));
            let ours = match h.lang {
                Lang::Python => matches!(ch, '(' | '"' | '\'' | ',' | '.') || (ch == '_' && b.slice(at.saturating_sub(2)..at) == "__"),
                Lang::Html => matches!(ch, '%' | '|' | '"' | '\'' | '.' | ' ' | ':' | '/'),
                _ => false,
            };
            if trigger || ours {
                anew = Some(Some(ch));
            } else if first {
                anew = Some(None);
            }
            let signs = caps.is_some_and(|c| c.signs.contains(&ch));
            if signs || self.assist.sign.is_some() {
                self.ask_sign(&h);
            }
        } else if self.assist.sign.is_some() && (changed || (same && at != at0) || !same) {
            if same { self.ask_sign(&h) } else { self.assist.sign = None }
        }
        if let Some(sign) = anew {
            self.suggest(false, sign);
            // (Asked by a sign, without anything of ours: only what's told.)
            if sign.is_some_and(|c| c == ' ' || c == ',') && self.assist.popup.as_ref().is_some_and(|p| p.items.is_empty() && !p.waits) {
                self.assist.popup = None;
            }
        }
        if changed {
            self.assist.hover = None;
        }
        self.hover(ctx, &h, under);
        self.show_popup(ctx, &h);
        self.show_told(ctx, &h);
    }

    fn ask_sign(&mut self, h: &Here) {
        let Some(k) = kinds(h.lang).first().copied().filter(|k| self.assist.caps(*k).is_some_and(|c| !c.signs.is_empty())) else { return };
        let b = self.docs[h.doc].text();
        let q = json!({"textDocument": {"uri": uri(&h.path)}, "position": self.assist.enc(k).place(&b.rope, b.caret().head, h.lead)});
        self.sync();
        self.assist.ask(k, "textDocument/signatureHelp", q, Want::Sign { key: h.key });
    }

    fn hover(&mut self, ctx: &egui::Context, h: &Here, under: Option<(usize, Rect)>) {
        let pos = ctx.input(|i| i.pointer.hover_pos());
        if let Some(o) = &self.assist.hover
            && (o.key != h.key || !pos.is_some_and(|p| o.rect.expand(3.0).contains(p)))
        {
            self.assist.hover = None;
        }
        let Some((at, rect)) = under else { return };
        // (Not under a list or a menu.)
        if self.assist.popup.as_ref().is_some_and(|p| !p.fit.is_empty()) || pos.is_some_and(|p| ctx.layer_id_at(p).is_some_and(|l| l.order != egui::Order::Background)) {
            return;
        }
        let d = &self.docs[h.doc];
        let b = d.text();
        let w = b.word_at(at);
        if self.assist.hover.as_ref().is_some_and(|o| o.at == w.start || o.at == at) {
            return;
        }
        let wrong: Vec<(Level, String)> = self.wrongs(d).into_iter().filter(|(r, _)| r.contains(&at) || (r.is_empty() && r.start == at)).map(|(_, w)| (w.level, if w.code.is_empty() { w.text.clone() } else { format!("{}  ({})", w.text, w.code) })).collect();
        let name = b.char(at).is_some_and(|c| word(c, h.lang));
        let at = if name { w.start } else { at };
        if !name && wrong.is_empty() {
            return;
        }
        self.assist.hover = Some(Hover { key: h.key, at, rect, text: String::new(), value: String::new(), wrong });
        if name {
            self.debug_hover(h.key, at);
        }
        if name && let Some(k) = kinds(h.lang).first().copied().filter(|k| self.assist.caps(*k).is_some_and(|c| c.hover)) {
            let q = json!({"textDocument": {"uri": uri(&h.path)}, "position": self.assist.enc(k).place(&self.docs[h.doc].text().rope, at, h.lead)});
            self.assist.ask(k, "textDocument/hover", q, Want::Hover { key: h.key, at });
        }
    }

    fn caret_at(&self, h: &Here) -> Option<Rect> {
        let d = &self.docs[h.doc];
        d.nb.as_ref().map_or(&d.view, |n| &n.cell().view).caret_at
    }

    fn show_popup(&mut self, ctx: &egui::Context, h: &Here) {
        let Some(caret) = self.caret_at(h) else { return };
        let s = self.scheme();
        let size = self.settings.font * 0.95;
        let at = b_caret(&self.docs[h.doc]);
        let Some(p) = &mut self.assist.popup else { return };
        if p.fit.is_empty() {
            return;
        }
        const ROW: f32 = 22.0;
        let font = FontId::monospace(size);
        let cw = ctx.fonts_mut(|f| f.glyph_width(&font, '0'));
        let n = p.fit.len();
        let wide = p.fit.iter().take(200).map(|i| p.items[*i].label.chars().count() + p.items[*i].detail.chars().count().min(34) + 3).max().unwrap_or(0) as f32 * cw * 0.95 + 44.0;
        let screen = ctx.content_rect();
        let wide = wide.clamp(240.0, 560.0).min(screen.width() - 20.0);
        let high = n.min(10) as f32 * ROW;
        let below = caret.bottom() + 3.0 + high + 14.0 < screen.bottom();
        let x = (caret.left() - (at - p.items[p.fit[p.sel]].start.min(at)) as f32 * cw - 34.0).clamp(screen.left() + 4.0, (screen.right() - wide - 14.0).max(4.0));
        let top = if below { caret.bottom() + 3.0 } else { caret.top() - high - 15.0 };
        let (mut hit, mut about) = (None, None);
        let list = egui::Area::new("hints".into()).fixed_pos(pos2(x, top)).order(egui::Order::Foreground).constrain(false).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).inner_margin(5.0).show(ui, |ui| {
                ui.set_width(wide);
                ui.spacing_mut().item_spacing.y = 0.0;
                // (The chosen one in sight.)
                let id = Id::new(("hints-top", p.key));
                let mut from = ui.data(|d| d.get_temp::<usize>(id)).unwrap_or(0);
                from = from.min(p.sel).max((p.sel + 1).saturating_sub(10)).min(n.saturating_sub(10));
                let wheel = ui.input(|i| if i.pointer.hover_pos().is_some_and(|q| Rect::from_min_size(pos2(x, top), vec2(wide, high + 10.0)).contains(q)) { i.smooth_scroll_delta.y } else { 0.0 });
                if wheel != 0.0 {
                    let by = if wheel > 0.0 { -1 } else { 1 };
                    p.sel = (p.sel as isize + by).clamp(0, n as isize - 1) as usize;
                    p.moved = true;
                    ui.input_mut(|i| i.smooth_scroll_delta.y = 0.0);
                }
                ui.data_mut(|d| d.insert_temp(id, from));
                for k in from..(from + 10).min(n) {
                    let it = &p.items[p.fit[k]];
                    let (r, resp) = ui.allocate_exact_size(vec2(wide, ROW), Sense::click());
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &it.label));
                    let q = ui.painter().with_clip_rect(r);
                    if k == p.sel {
                        q.rect_filled(r, 4.0, c(s.select));
                    } else if resp.hovered() {
                        q.rect_filled(r, 4.0, mix(c(s.surface), c(s.text), 0.06));
                    }
                    let (glyph, col) = sign_look(it.sign);
                    let m = Rect::from_center_size(pos2(r.left() + 13.0, r.center().y), vec2(17.0, 17.0));
                    q.rect_filled(m, 4.0, col.gamma_multiply(0.22));
                    q.text(m.center(), Align2::CENTER_CENTER, glyph, FontId::proportional(11.5), mix(col, c(s.text), 0.25));
                    let g = q.layout_no_wrap(it.label.clone(), font.clone(), c(s.text));
                    let left = r.left() + 30.0;
                    let room = r.right() - left - g.size().x - 18.0;
                    q.galley(pos2(left, r.center().y - g.size().y / 2.0), g, c(s.text));
                    if !it.detail.is_empty() && room > 24.0 {
                        let g = look::elided(ui, &it.detail, FontId::proportional(12.0), c(s.weak), room);
                        q.galley(pos2(r.right() - 6.0 - g.size().x, r.center().y - g.size().y / 2.0), g, c(s.weak));
                    }
                    if resp.clicked() {
                        hit = Some(k);
                    }
                }
                if n > 10 {
                    let t = (high - 24.0) * from as f32 / (n - 10) as f32;
                    ui.painter().rect_filled(Rect::from_min_size(pos2(x + wide + 7.0, top + 5.0 + t), vec2(2.5, 24.0)), 1.0, c(s.weak).gamma_multiply(0.5));
                }
            });
        });
        // What the chosen one is, beside the list.
        let it = &mut p.items[p.fit[p.sel]];
        if it.about.is_empty() && !it.asked && p.moved {
            it.asked = true;
            about = it.raw.clone();
        }
        let label = it.label.clone();
        let text = clipped(&it.about, 900);
        let full = it.detail.clone();
        let r = list.response.rect;
        let room = screen.right() - r.right();
        if p.moved && (!text.trim().is_empty() || full.chars().count() > 34) {
            let (w, x) = if room > 250.0 { (room.min(400.0) - 24.0, r.right() + 4.0) } else if r.left() > 250.0 { (r.left().min(400.0) - 24.0, r.left() - r.left().min(400.0) + 2.0) } else { (0.0, 0.0) };
            if w > 0.0 {
                egui::Area::new("hint-about".into()).fixed_pos(pos2(x, r.top())).order(egui::Order::Foreground).interactable(false).show(ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_width(w);
                        if !full.is_empty() {
                            ui.label(RichText::new(clipped(&full, 200)).monospace().size(size * 0.9));
                        }
                        if !text.trim().is_empty() {
                            crate::markdown::markdown(ui, &text);
                        }
                    });
                });
            }
        }
        if let Some((k, raw)) = about
            && self.assist.caps(k).is_some_and(|c| c.resolve)
        {
            self.assist.ask(k, "completionItem/resolve", raw, Want::More { label });
        }
        if let Some(k) = hit {
            self.accept(k);
            self.refocus = true;
        } else if ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|q| !r.contains(q))) {
            self.assist.popup = None;
        }
    }

    /// The call being written; what the thing under the pointer is.
    fn show_told(&mut self, ctx: &egui::Context, h: &Here) {
        let s = self.scheme();
        let font = FontId::monospace(self.settings.font * 0.92);
        if let (Some(g), Some(caret)) = (self.assist.sign.as_ref().filter(|g| g.key == h.key), self.caret_at(h)) {
            egui::Area::new("sign".into()).pivot(Align2::LEFT_BOTTOM).fixed_pos(caret.left_top() - vec2(20.0, 5.0)).order(egui::Order::Foreground).interactable(false).show(ctx, |ui| {
                egui::Frame::popup(ui.style()).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
                    ui.set_max_width(640.0);
                    let mut job = egui::text::LayoutJob::default();
                    let f = |col| egui::TextFormat { font_id: font.clone(), color: col, ..Default::default() };
                    let part = |r: Range<usize>| g.label.chars().skip(r.start).take(r.len()).collect::<String>();
                    let n = g.label.chars().count();
                    job.append(&part(0..g.now.start), 0.0, f(c(s.weak)));
                    job.append(&part(g.now.clone()), 0.0, egui::TextFormat { underline: Stroke::new(1.0, c(s.accent)), ..f(c(s.text)) });
                    job.append(&part(g.now.end..n.max(g.now.end)), 0.0, f(c(s.weak)));
                    ui.label(job);
                });
            });
        }
        let Some(o) = self.assist.hover.as_ref().filter(|o| !o.text.trim().is_empty() || !o.wrong.is_empty() || !o.value.is_empty()) else { return };
        egui::Area::new("hover".into()).fixed_pos(o.rect.left_bottom() + vec2(0.0, 4.0)).order(egui::Order::Tooltip).interactable(false).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(560.0);
                if !o.value.is_empty() {
                    ui.add(egui::Label::new(RichText::new(clipped(&o.value, 600)).font(font.clone()).color(crate::view::AMBER)).wrap());
                    if !o.text.trim().is_empty() || !o.wrong.is_empty() {
                        ui.separator();
                    }
                }
                for (l, w) in &o.wrong {
                    ui.horizontal_top(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 3.5, l.colour());
                        ui.add(egui::Label::new(w).wrap());
                    });
                }
                if !o.text.trim().is_empty() {
                    if !o.wrong.is_empty() {
                        ui.separator();
                    }
                    crate::markdown::markdown(ui, &clipped(&o.text, 1400));
                }
            });
        });
    }

    // ---- asked for

    pub(super) fn assist_run(&mut self, cmd: Cmd, ctx: &egui::Context) {
        match cmd {
            Cmd::Hints => {
                self.suggest(true, None);
                self.assist.typed = None;
                if self.spot().is_some_and(|h| self.lacking(h.lang)) {
                    self.say(t("Подсказки для этого языка не установлены: «Код: установить подсказки»", "Hints for this language aren't installed: “Code: set up hints”"));
                }
            }
            Cmd::Define => self.define(ctx),
            Cmd::Back => {
                if let Some((p, at)) = self.assist.back.pop()
                    && self.open(&p)
                {
                    self.docs[self.active].with_text(true, |e| e.b.set_caret(Caret::at(at.min(e.b.len()))));
                    self.refocus = true;
                }
            }
            Cmd::References => {
                let word = self.word();
                self.ask_here("textDocument/references", |c| c.refs, json!({"context": {"includeDeclaration": true}}), Want::Refs { word });
            }
            Cmd::Rename => {
                let Some(h) = self.spot() else { return };
                if self.docs[h.doc].nb.is_some() {
                    return self.say(t("В блокноте переименовать везде нельзя: замените поиском (Ctrl+H)", "Not in a notebook: replace by searching (Ctrl+H)"));
                }
                let word = self.word();
                if word.is_empty() {
                    return self.say(t("Поставьте курсор на имя", "Put the caret on a name"));
                }
                if self.able(&h, |c| c.rename).is_none() {
                    return self.unable(&h);
                }
                self.ask = Some(Ask::Word { was: word.clone(), text: word, fresh: true });
            }
            Cmd::Fixes => self.ask_fixes(),
            Cmd::Format => {
                if !self.format(false) {
                    match self.spot() {
                        Some(h) if h.lang == Lang::Html => self.say(t("Шаблоны Django не форматируются: их теги пострадали бы", "Django's templates aren't formatted: their tags would suffer")),
                        Some(h) => self.unable(&h),
                        None => {}
                    }
                }
            }
            Cmd::NextWrong | Cmd::PrevWrong => {
                let Some(d) = self.docs.get(self.active) else { return };
                let at = d.b.caret().range().start;
                let all: Vec<Range<usize>> = self.wrongs(d).into_iter().map(|w| w.0).collect();
                let to = if cmd == Cmd::NextWrong { all.iter().find(|r| r.start > at).or(all.first()) } else { all.iter().rev().find(|r| r.start < at).or(all.last()) };
                match to.map(|r| r.start) {
                    Some(p) => {
                        self.docs[self.active].with_text(true, |e| e.b.set_caret(Caret::at(p)));
                        self.refocus = true;
                    }
                    None => self.say(t("Ошибок не найдено", "No problems found")),
                }
            }
            Cmd::FormatOnSave => {
                self.settings.format_on_save ^= true;
                save("settings.json", &self.settings);
                self.say(if self.settings.format_on_save { t("Форматирование при сохранении включено", "Formatting on save is on") } else { t("Форматирование при сохранении выключено", "Formatting on save is off") });
            }
            Cmd::SetUpHints => self.set_up(ctx),
            _ => {}
        }
    }

    fn word(&self) -> String {
        let Some(b) = self.docs.get(self.active).map(|d| d.text()) else { return String::new() };
        let r = b.word_at(b.caret().head);
        b.slice(r).chars().filter(|c| c.is_alphanumeric() || matches!(c, '_' | '$')).collect()
    }

    fn able(&self, h: &Here, can: impl Fn(&crate::lsp::Caps) -> bool) -> Option<Kind> {
        kinds(h.lang).iter().copied().find(|k| self.assist.caps(*k).is_some_and(&can))
    }

    fn unable(&mut self, h: &Here) {
        self.say(if self.lacking(h.lang) { t("Сначала установите подсказки: меню справа внизу", "Set up the hints first: the menu at the bottom right") } else { t("Для этого языка так нельзя", "Not for this language") });
    }

    /// Asks about the caret's place whoever can answer.
    fn ask_here(&mut self, method: &str, can: impl Fn(&crate::lsp::Caps) -> bool, more: Value, w: Want) -> bool {
        let Some(h) = self.spot() else { return false };
        let Some(k) = self.able(&h, can) else {
            self.unable(&h);
            return false;
        };
        let b = self.docs[h.doc].text();
        let mut q = json!({"textDocument": {"uri": uri(&h.path)}, "position": self.assist.enc(k).place(&b.rope, b.caret().head, h.lead)});
        for (k, v) in more.as_object().into_iter().flatten() {
            q[k] = v.clone();
        }
        self.sync();
        self.assist.ask(k, method, q, w).is_some()
    }

    fn define(&mut self, ctx: &egui::Context) {
        let Some(h) = self.spot() else { return };
        let b = self.docs[h.doc].text();
        let at = b.caret().head;
        let l = b.line_of(at);
        let line = b.slice(b.line_start(l)..b.line_end(l));
        let own = scan::place(h.lang, &line, at - b.line_start(l), &self.assist.facts);
        if !own.is_empty() {
            let v = own.into_iter().map(|(p, l)| (p, json!({"line": l, "character": 0}), Enc::Utf32)).collect();
            return self.go(v, ctx);
        }
        self.ask_here("textDocument/definition", |c| c.define, json!({}), Want::Define);
    }

    fn go(&mut self, mut v: Vec<(PathBuf, Value, Enc)>, _: &egui::Context) {
        v.dedup_by(|a, b| a.0 == b.0 && a.1["line"] == b.1["line"]);
        if v.is_empty() {
            return self.say(t("Определение не найдено", "The definition isn't found"));
        }
        if v.len() == 1 {
            let (p, at, e) = v.remove(0);
            return self.go_to(&p, &at, e);
        }
        let root = self.folder.clone().unwrap_or_default();
        let rows = v.into_iter().map(|(p, at, e)| (p.strip_prefix(&root).unwrap_or(&p).to_string_lossy().into_owned(), format!("{}", at["line"].as_u64().unwrap_or(0) + 1), Do::Go(p, at, e))).collect();
        self.assist.choices = Some(Choices { title: t("Определения", "Definitions").into(), rows, sel: 0, keys: Keys::default() });
    }

    fn go_to(&mut self, p: &Path, at: &Value, e: Enc) {
        // (Where to come back.)
        if let Some(d) = self.docs.get(self.active)
            && let (Some(p), None) = (&d.path, &d.nb)
        {
            self.assist.back.push((p.clone(), d.b.caret().head));
        }
        // A cell of a notebook: which one has the line.
        if let Some(i) = self.docs.iter().position(|d| d.nb.is_some() && self.cells_path(d).as_deref() == Some(p)) {
            let first = self.assist.facts.imports().len();
            let mut l = (at["line"].as_u64().unwrap_or(0) as usize).saturating_sub(first);
            let Some(n) = &mut self.docs[i].nb else { return };
            for k in 0..n.cells.len() {
                let c = &mut n.cells[k];
                if c.kind != crate::notebook::Kind::Code {
                    continue;
                }
                if l < c.b.lines() {
                    let to = e.at(&c.b.rope, &json!({"line": l, "character": at["character"]}), 0).unwrap_or(0);
                    c.b.set_caret(Caret::at(to));
                    c.view.reveal = true;
                    (n.focus, n.reveal) = (k, true);
                    self.show_doc(i);
                    return;
                }
                l -= c.b.lines();
            }
            return;
        }
        if self.open(p) {
            let d = &mut self.docs[self.active];
            if d.nb.is_none() {
                d.with_text(true, |x| {
                    let mut to = e.at(&x.b.rope, at, 0).unwrap_or(0);
                    let l = x.b.line_of(to);
                    if to == x.b.line_start(l) {
                        to = x.b.line_indent(l);
                    }
                    x.b.set_caret(Caret::at(to));
                });
            }
            self.refocus = true;
        }
    }

    fn ask_fixes(&mut self) {
        let Some(h) = self.spot() else { return };
        self.sync();
        self.assist.fixes_left = 0;
        self.assist.choices = None;
        for k in kinds(h.lang) {
            if !self.assist.caps(*k).is_some_and(|c| c.fixes) {
                continue;
            }
            let e = self.assist.enc(*k);
            let b = self.docs[h.doc].text();
            let r = b.caret().range();
            let l = b.line_of(r.start);
            // (What's wrong anywhere in the line counts.)
            let (a, z) = (b.line_start(l), b.line_end(b.line_of(r.end)));
            let near: Vec<&Wrong> = self.assist.wrong.get(&h.path).and_then(|w| w.get(k)).into_iter().flatten().filter(|w| e.range(&b.rope, &w.range, 0).is_some_and(|x| x.start <= z && x.end >= a)).collect();
            // (At the caret, else where the first of them is.)
            let on = near.iter().find(|w| e.range(&b.rope, &w.range, 0).is_some_and(|x| x.start <= r.end && x.end >= r.start)).or(near.first());
            let range = on.map_or(json!({"start": e.place(&b.rope, r.start, h.lead), "end": e.place(&b.rope, r.end, h.lead)}), |w| w.range.clone());
            let q = json!({"textDocument": {"uri": uri(&h.path)}, "range": range, "context": {"diagnostics": near.iter().map(|w| w.raw.clone()).collect::<Vec<_>>(), "triggerKind": 1}});
            if self.assist.ask(*k, "textDocument/codeAction", q, Want::Fixes { kind: *k }).is_some() {
                self.assist.fixes_left += 1;
            }
        }
        if self.assist.fixes_left == 0 {
            self.unable(&h);
        }
    }

    /// Asks to format the file; false: nobody can.
    fn format(&mut self, save: bool) -> bool {
        let Some(h) = self.spot() else { return false };
        let d = &self.docs[h.doc];
        if d.nb.is_some() || (h.lang == Lang::Html && [&"{%", &"{{"].iter().any(|s| d.b.rope.to_string().contains(**s))) {
            return false;
        }
        let Some(k) = self.able(&h, |c| c.format) else { return false };
        let (doc, rev) = (d.id, d.b.rev);
        let q = json!({"textDocument": {"uri": uri(&h.path)}, "options": {"tabSize": if d.unit == "\t" { 4 } else { d.unit.len() }, "insertSpaces": d.unit != "\t"}});
        self.sync();
        if self.assist.ask(k, "textDocument/formatting", q, Want::Format { doc, rev, save }).is_none() {
            return false;
        }
        if save {
            self.assist.saving = Some((doc, Instant::now() + Duration::from_millis(1500)));
        }
        true
    }

    /// Ctrl+S: formatted first, when that's wanted and can be.
    pub(super) fn save_here(&mut self, ctx: &egui::Context) {
        let Some(id) = self.docs.get(self.active).map(|d| d.id) else { return };
        if self.assist.saving.is_some_and(|s| s.0 == id) {
            return;
        }
        if !(self.settings.format_on_save && self.docs[self.active].path.is_some() && self.format(true)) {
            self.save(id, false, ctx);
        }
    }

    fn answered(&mut self, ctx: &egui::Context, k: Kind, id: u64, w: Want, r: Result<Value, String>) {
        let e = self.assist.enc(k);
        let failed = r.as_ref().err().cloned();
        let r = r.unwrap_or(Value::Null);
        let place = |v: &Value| {
            let p = v["targetUri"].as_str().or(v["uri"].as_str())?;
            let r = if v["targetSelectionRange"].is_object() { &v["targetSelectionRange"] } else { &v["range"] };
            Some((crate::lsp::path(p)?, r.clone()))
        };
        match w {
            Want::Hints { key } => {
                if self.assist.asked == Some((k, id)) {
                    self.took_hints(k, key, r);
                }
            }
            Want::More { label } => {
                if let Some(i) = self.assist.popup.as_mut().and_then(|p| p.items.iter_mut().find(|i| i.label == label && i.raw.is_some())) {
                    i.about = doc_text(&r["documentation"]);
                    if let Some(d) = r["detail"].as_str() {
                        i.detail = d.replace('\n', " ");
                    }
                }
            }
            Want::Added { key } => {
                let Some(h) = self.spot().filter(|h| h.key == key) else { return };
                let Some(more) = r["additionalTextEdits"].as_array() else { return };
                self.docs[h.doc].with_text(false, |x| {
                    let edits = more.iter().filter_map(|m| Some((e.range(&x.b.rope, &m["range"], h.lead)?, m["newText"].as_str()?.to_string()))).collect::<Vec<_>>();
                    let at = x.b.caret().head;
                    let l = x.b.line_start(x.b.line_of(at));
                    // (Above only: below, places have moved since.)
                    if !edits.is_empty() && edits.iter().all(|m| m.0.end <= l) {
                        x.around_carets(edits);
                    }
                });
            }
            Want::Hover { key, at } => {
                if let Some(o) = self.assist.hover.as_mut().filter(|o| o.key == key && o.at == at) {
                    o.text = doc_text(&r["contents"]);
                }
            }
            Want::Sign { key } => {
                let n = r["activeSignature"].as_u64().unwrap_or(0) as usize;
                let s = &r["signatures"][n];
                self.assist.sign = s["label"].as_str().filter(|_| failed.is_none()).map(|label| {
                    let i = s["activeParameter"].as_u64().or(r["activeParameter"].as_u64()).unwrap_or(0) as usize;
                    let now = match &s["parameters"][i]["label"] {
                        Value::Array(a) => {
                            // (Counted as columns are: in UTF-16, or in what was agreed.)
                            let rope = ropey::Rope::from_str(&label.replace('\n', " "));
                            let f = |v: Option<&Value>| e.at(&rope, &json!({"line": 0, "character": v}), 0).unwrap_or(0);
                            f(a.first())..f(a.get(1))
                        }
                        Value::String(p) => label.find(p.as_str()).map_or(0..0, |b| {
                            let a = label[..b].chars().count();
                            a..a + p.chars().count()
                        }),
                        _ => 0..0,
                    };
                    Sign { key, label: label.replace('\n', " "), now }
                });
            }
            Want::Define => {
                let v: Vec<_> = match &r {
                    Value::Array(a) => a.iter().filter_map(place).collect(),
                    Value::Object(_) => place(&r).into_iter().collect(),
                    _ => Vec::new(),
                };
                self.go(v.into_iter().map(|(p, r)| (p, r["start"].clone(), e)).collect(), ctx);
            }
            Want::Refs { word } => {
                let v: Vec<_> = r.as_array().into_iter().flatten().filter_map(place).collect();
                self.show_refs(v, word, e);
            }
            Want::Rename => match failed {
                Some(f) => self.say(format!("{}: {f}", t("Не переименовано", "Not renamed"))),
                None if r.is_null() => self.say(t("Это имя переименовать нельзя", "This name can't be renamed")),
                None => match self.change(&r, e) {
                    Ok((n, m)) => {
                        let more = if self.ide.project.manage.is_some() { t(" Имена в шаблонах и в кавычках остались прежними: проверьте поиском.", " Names in templates and in quotes are as they were: check by searching.") } else { "" };
                        self.say(format!("{}: {n}, {}: {m}.{more}", t("Заменено мест", "Places changed"), t("файлов", "files")));
                    }
                    Err(x) => self.say(format!("{}: {x}", t("Не переименовано", "Not renamed"))),
                },
            },
            Want::Format { doc, rev, save } => {
                let i = self.pos(doc).filter(|i| self.docs[*i].b.rev == rev);
                if let (Some(i), Some(v)) = (i, r.as_array()) {
                    let d = &mut self.docs[i];
                    let text = changed(&d.b.rope, v, e);
                    replace(d, &text);
                } else if let Some(f) = failed.filter(|_| !save) {
                    // (Most often: the code has an error in it.)
                    self.say(format!("{}: {f}", t("Не отформатировано", "Not formatted")));
                }
                if save && self.assist.saving.take_if(|s| s.0 == doc).is_some() {
                    self.save(doc, false, ctx);
                }
            }
            Want::Fixes { kind } => {
                self.assist.fixes_left = self.assist.fixes_left.saturating_sub(1);
                let rows: Vec<_> = r.as_array().into_iter().flatten().filter(|a| a["disabled"].is_null()).filter_map(|a| Some((a["title"].as_str()?.to_string(), if kinds(Lang::Python).contains(&kind) { kind.name().split(' ').next().unwrap_or("").to_string() } else { String::new() }, Do::Fix(kind, a.clone())))).collect();
                if !rows.is_empty() {
                    let c = self.assist.choices.get_or_insert_with(|| Choices { title: t("Исправления", "Fixes").into(), rows: Vec::new(), sel: 0, keys: Keys::default() });
                    c.rows.extend(rows);
                } else if self.assist.fixes_left == 0 && self.assist.choices.is_none() {
                    self.say(t("Здесь исправлять нечего", "Nothing to fix here"));
                }
            }
            Want::Fix => self.fix(k, r, false),
            Want::Pull(p) => {
                if let Some(v) = r["items"].as_array() {
                    self.found_wrong(k, p, v.clone());
                }
            }
            Want::Nothing => {}
        }
    }

    fn fix(&mut self, k: Kind, a: Value, first: bool) {
        if first && a["edit"].is_null() && !a["data"].is_null() && self.assist.caps(k).is_some_and(|c| c.fix_resolve) {
            self.assist.ask(k, "codeAction/resolve", a, Want::Fix);
            return;
        }
        if a["edit"].is_object()
            && let Err(e) = self.change(&a["edit"], self.assist.enc(k))
        {
            self.say(e);
        }
        // (A bare command, or one within an action.)
        let cmd = if a["command"].is_string() { &a } else { &a["command"] };
        if let Some(c) = cmd["command"].as_str() {
            self.assist.ask(k, "workspace/executeCommand", json!({"command": c, "arguments": cmd["arguments"]}), Want::Nothing);
        }
        self.refocus = true;
    }

    pub(super) fn rename_to(&mut self, was: &str, to: &str) {
        if to.is_empty() || to == was {
            return;
        }
        self.ask_here("textDocument/rename", |c| c.rename, json!({"newName": to}), Want::Rename);
    }

    /// Changes in many files at once: open ones in their tabs (not saved),
    /// others on the disk. How many places and files.
    fn change(&mut self, v: &Value, e: Enc) -> Result<(usize, usize), String> {
        let mut all: BTreeMap<PathBuf, Vec<Value>> = BTreeMap::new();
        let path = |u: &str| crate::lsp::path(u).ok_or(format!("{u}?"));
        for d in v["documentChanges"].as_array().into_iter().flatten() {
            if d["kind"].is_string() {
                return Err(t("нужно переносить файлы", "files would have to be moved").into());
            }
            all.entry(path(d["textDocument"]["uri"].as_str().unwrap_or(""))?).or_default().extend(d["edits"].as_array().cloned().unwrap_or_default());
        }
        if all.is_empty() {
            for (u, x) in v["changes"].as_object().into_iter().flatten() {
                all.entry(path(u)?).or_default().extend(x.as_array().cloned().unwrap_or_default());
            }
        }
        all.retain(|_, x| !x.is_empty());
        // (Somebody else's files stay as they are.)
        let root = self.root().unwrap_or_default();
        let top = self.folder.clone().unwrap_or(root);
        let foreign = |p: &PathBuf| !self.docs.iter().any(|d| d.path.as_ref() == Some(p)) && (!p.starts_with(&top) || p.strip_prefix(&top).unwrap().components().any(|c| matches!(c.as_os_str().to_str(), Some(".venv" | "venv" | "env" | "node_modules" | "site-packages"))));
        if let Some(p) = all.keys().find(|p| foreign(p)) {
            return Err(format!("{} {}", p.display(), t("— не файл проекта", "isn't the project's")));
        }
        // First everything is read and made, then written.
        let mut disk = Vec::new();
        for (p, edits) in &all {
            if !self.docs.iter().any(|d| d.path.as_ref() == Some(p)) {
                let old = files::read(p)?;
                let text = changed(&ropey::Rope::from_str(&old.text), edits, e);
                disk.push((p.clone(), text, old.crlf));
            }
        }
        for (p, text, crlf) in disk {
            files::write(&p, &text, crlf).map_err(|x| format!("{}: {x}", p.display()))?;
        }
        for d in &mut self.docs {
            let Some(edits) = d.path.as_ref().filter(|_| d.nb.is_none()).and_then(|p| all.get(p)) else { continue };
            let mut v: Vec<(Range<usize>, String)> = edits.iter().filter_map(|m| Some((e.range(&d.b.rope, &m["range"], 0)?, m["newText"].as_str()?.to_string()))).collect();
            v.sort_by_key(|m| (m.0.start, m.0.end));
            d.ed().around_carets(v);
        }
        self.assist_saved();
        Ok((all.values().map(Vec::len).sum(), all.len()))
    }

    /// Where it's used: in the side panel, as what a search finds.
    fn show_refs(&mut self, v: Vec<(PathBuf, Value)>, word: String, e: Enc) {
        if v.is_empty() {
            return self.say(t("Использований не найдено", "No uses found"));
        }
        let mut hits = Vec::new();
        let mut texts: HashMap<PathBuf, Option<ropey::Rope>> = HashMap::new();
        for (p, r) in v {
            let rope = texts.entry(p.clone()).or_insert_with(|| self.docs.iter().find(|d| d.path.as_ref() == Some(&p)).map(|d| d.b.rope.clone()).or_else(|| Some(ropey::Rope::from_str(&files::read(&p).ok()?.text))));
            let Some(rope) = rope else { continue };
            let Some(x) = e.range(rope, &r, 0) else { continue };
            let line = rope.char_to_line(x.start);
            let s = rope.line_to_char(line);
            hits.push(Hit { path: p, line, from: x.start - s, to: x.end.max(x.start) - s, text: rope.line(line).to_string().trim_end().into() });
        }
        hits.sort_by(|a, b| (&a.path, a.line, a.from).cmp(&(&b.path, b.line, b.from)));
        self.search.now.fetch_add(1, Ordering::SeqCst);
        self.search.rx = None;
        (self.search.hits, self.search.query, self.search.done, self.search.bad) = (hits, word, true, false);
        self.side = Some(Side::Search);
    }

    /// The list's keys, before the text under it is drawn: else Enter would
    /// break the line too, and the fix would land in a text that has moved.
    pub(super) fn choices_keys(&mut self, ctx: &egui::Context) {
        let Some(p) = &mut self.assist.choices else { return };
        // (Typed on: the text isn't the one the list is for.)
        if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Text(_) | egui::Event::Paste(_) | egui::Event::Cut))) {
            self.assist.choices = None;
            return;
        }
        let none = Modifiers::NONE;
        p.keys = ctx.input_mut(|i| Keys {
            by: i.count_and_consume_key(none, Key::ArrowDown) as isize - i.count_and_consume_key(none, Key::ArrowUp) as isize,
            enter: i.consume_key(none, Key::Enter),
            esc: i.consume_key(none, Key::Escape),
        });
    }

    pub(super) fn choices_ui(&mut self, ctx: &egui::Context) {
        let Some(mut p) = self.assist.choices.take() else { return };
        let Keys { by, enter, esc } = std::mem::take(&mut p.keys);
        p.sel = (p.sel as isize + by).rem_euclid(p.rows.len() as isize) as usize;
        let mut hit = enter.then_some(p.sel);
        let s = self.scheme();
        let width = 620f32.min(ctx.content_rect().width() - 40.0);
        let area = egui::Area::new("choices".into()).anchor(Align2::CENTER_TOP, [0.0, 90.0]).order(egui::Order::Foreground).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(width);
                ui.weak(&p.title);
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                    for (i, (name, more, _)) in p.rows.iter().enumerate() {
                        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
                        if i == p.sel {
                            ui.painter().rect_filled(r, 4.0, c(s.select));
                            if by != 0 {
                                resp.scroll_to_me(None);
                            }
                        } else if resp.hovered() {
                            ui.painter().rect_filled(r, 4.0, c(s.surface));
                        }
                        let g = ui.painter().layout_no_wrap(more.clone(), FontId::proportional(12.0), c(s.weak));
                        let room = r.width() - g.size().x - 26.0;
                        ui.painter().galley(pos2(r.right() - 8.0 - g.size().x, r.center().y - g.size().y / 2.0), g, c(s.weak));
                        let g = look::elided(ui, name, FontId::proportional(14.0), c(s.text), room);
                        ui.painter().galley(pos2(r.left() + 8.0, r.center().y - g.size().y / 2.0), g, c(s.text));
                        if resp.clicked() {
                            hit = Some(i);
                        }
                    }
                });
            });
        });
        let away = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|q| !area.response.rect.contains(q)));
        match hit {
            Some(i) => {
                self.refocus = true;
                match p.rows.swap_remove(i).2 {
                    Do::Go(path, at, e) => self.go_to(&path, &at, e),
                    Do::Fix(k, a) => self.fix(k, a, true),
                }
            }
            None if esc || away => self.refocus = true,
            None => self.assist.choices = Some(p),
        }
    }

    // ---- what's installed

    /// Whether the language could have hints, but has no server here.
    fn lacking(&self, l: Lang) -> bool {
        self.assist.looked.is_some() && kinds(l).iter().any(|k| !self.assist.tools.contains_key(k))
    }

    /// The programs that know the languages: to a folder of verstak's own.
    fn set_up(&mut self, ctx: &egui::Context) {
        let uv = crate::django::uv::path();
        let dir = tools_dir();
        let py = dir.join("py");
        let python = crate::django::python_in(&py).to_string_lossy().into_owned();
        // (Installed over a running one, on Windows it can't be replaced.)
        self.assist.restart();
        self.settings.hints_later = false;
        self.refocus = true;
        let (web, mark, d) = (dir.join("web"), dir.join("installed.txt"), dir.clone());
        let mut steps = vec![Step::make(t("Папка", "Folder"), move || {
            std::fs::create_dir_all(&web).map_err(|e| e.to_string())?;
            let deps: serde_json::Map<String, Value> = WEB.iter().map(|(n, v)| (n.to_string(), json!(v))).collect();
            std::fs::write(web.join("package.json"), json!({"private": true, "dependencies": deps}).to_string()).map_err(|e| e.to_string())
        })];
        steps.push(Step::run(t("Окружение", "Environment"), &d, uv.clone(), &["venv", "--allow-existing", "--quiet", "py"]));
        let mut all = vec!["pip", "install", "--python", &python];
        all.extend(PY);
        // (Node.js too, when there's none.)
        let npm = os::find("npm").filter(|_| os::find("node").is_some());
        if npm.is_none() {
            all.push(NODE);
        }
        steps.push(Step::run("Python: ty, ruff", &d, uv.clone(), &all));
        let mut all = vec!["pip", "install", "--python", &python, "--no-deps", "--upgrade", "--target", "stubs"];
        all.extend(STUBS);
        steps.push(Step::run("Django", &d, uv, &all));
        steps.push(Step::run("HTML, CSS, JavaScript, TypeScript", &d.join("web"), npm.unwrap_or(exe(&py, "npm")), &["install", "--no-audit", "--no-fund", "--ignore-scripts"]));
        steps.push(Step::make(t("Готово", "Done"), move || {
            // (Of no use here, and it would be offered in `import`.)
            let _ = std::fs::remove_dir_all(mark.with_file_name("stubs").join("mypy_django_plugin"));
            std::fs::write(&mark, pins()).map_err(|e| e.to_string())
        }));
        // (The steps run in the folder: it must be there before.)
        let _ = std::fs::create_dir_all(d.join("web"));
        self.task(t("Подсказки и проверка кода", "Code hints and checks"), crate::django::uv::with(steps), ctx);
    }

    /// Once, over the text: there are hints to be had.
    pub(super) fn offer_ui(&mut self, ui: &mut Ui) {
        let Some(l) = self.docs.get(self.active).map(|d| if d.nb.is_some() { Lang::Python } else { d.s.lang }) else { return };
        if (cfg!(test) && std::env::var_os("VERSTAK_TOOLS").is_none()) || self.settings.hints_later || !(self.settings.hints || self.settings.check) || !self.lacking(l) || self.ide.task.as_ref().is_some_and(|t| t.done.is_none()) {
            return;
        }
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.label(t("Подсказки и проверка ошибок ещё не установлены (около 55 МБ из интернета).", "Code hints and checks aren't installed yet (about 55 MB from the internet)."));
            if ui.button(t("Установить", "Install")).clicked() {
                self.set_up(&ctx);
            }
            if ui.button(t("Не сейчас", "Not now")).clicked() {
                self.settings.hints_later = true;
                self.refocus = true;
                save("settings.json", &self.settings);
            }
        });
    }

    /// How many problems, and the menu of it all. (From right to left.)
    pub(super) fn assist_status(&mut self, ui: &mut Ui) {
        let Some(d) = self.docs.get(self.active) else { return };
        let lang = if d.nb.is_some() { Lang::Python } else { d.s.lang };
        if kinds(lang).is_empty() {
            return;
        }
        let ctx = ui.ctx().clone();
        let lacking = self.lacking(lang);
        let on = self.settings.hints || self.settings.check;
        let fell: Vec<String> = kinds(lang).iter().filter_map(|k| self.assist.slots.get(k).filter(|s| s.server.is_none() && s.fails > 3).map(|s| format!("{}: {}", k.name(), s.words))).collect();
        let col = if !on || lacking { self.scheme().weak } else if fell.is_empty() { self.scheme().text } else { [225, 95, 85] };
        let r = ui.add(egui::Label::new(RichText::new(t("Код", "Code")).color(c(col))).sense(Sense::click())).on_hover_text(t("Подсказки, проверка, форматирование", "Hints, checks, formatting"));
        let mut cmd = None;
        egui::Popup::menu(&r).show(|ui| {
            ui.set_min_width(300.0);
            for k in kinds(lang) {
                let state = match self.assist.slots.get(k) {
                    _ if !self.assist.tools.contains_key(k) => t("не установлен", "not installed"),
                    Some(s) if s.server.as_ref().is_some_and(|s| s.caps.is_some()) => t("работает", "running"),
                    Some(s) if s.fails > 3 => t("не запускается", "doesn't start"),
                    _ => "…",
                };
                ui.weak(format!("{}: {state}", k.name()));
            }
            for f in &fell {
                ui.colored_label(ide::RED, f);
            }
            ui.separator();
            let mut changed = ui.checkbox(&mut self.settings.hints, t("Подсказывать при наборе", "Suggest while typing")).changed();
            changed |= ui.checkbox(&mut self.settings.check, t("Проверять ошибки", "Check for problems")).changed();
            changed |= ui.checkbox(&mut self.settings.format_on_save, t("Форматировать при сохранении", "Format on save")).changed();
            if changed {
                save("settings.json", &self.settings);
                self.assist.restart();
            }
            ui.separator();
            for x in [Cmd::Define, Cmd::References, Cmd::Rename, Cmd::Fixes, Cmd::Format] {
                let row = keys::ALL.iter().find(|r| r.0 == x).unwrap();
                if ui.add(egui::Button::new(keys::name(row)).shortcut_text(keys::keys(row))).clicked() {
                    cmd = Some(x);
                }
            }
            ui.separator();
            let old = std::fs::read_to_string(tools_dir().join("installed.txt")).is_ok_and(|s| s != pins());
            if (lacking || old) && ui.button(if old { t("Обновить подсказки", "Update the hints") } else { t("Установить подсказки", "Install the hints") }).clicked() {
                cmd = Some(Cmd::SetUpHints);
            }
            if ui.button(t("Перезапустить серверы", "Restart the servers")).clicked() {
                self.assist.restart();
            }
        });
        if let Some(x) = cmd {
            self.run(x, &ctx);
        }
        let d = &self.docs[self.active.min(self.docs.len() - 1)];
        let all = self.wrongs(d);
        if all.is_empty() {
            return;
        }
        let mut hit = false;
        for l in [Level::Note, Level::Warning, Level::Error] {
            let n = all.iter().filter(|w| w.1.level == l).count();
            if n > 0 {
                let r = ui.add(egui::Label::new(RichText::new(format!("● {n}")).color(l.colour())).sense(Sense::click())).on_hover_text(os::keys(t("Показать списком; F8 — к следующей", "Show the list; F8: to the next one")));
                hit |= r.clicked();
            }
        }
        if hit {
            let p = d.path.clone().unwrap_or_default();
            let rows = all.iter().map(|(r, w)| (w.text.lines().next().unwrap_or("").to_string(), format!("{}  {}", w.code, d.b.line_of(r.start) + 1), Do::Go(p.clone(), Enc::Utf32.place(&d.b.rope, r.start, 0), Enc::Utf32))).collect();
            self.assist.choices = Some(Choices { title: t("Что не так", "What's wrong").into(), rows, sel: 0, keys: Keys::default() });
        }
    }
}

fn b_caret(d: &Doc) -> usize {
    d.text().caret().head
}

/// An item that may bring changes elsewhere, not told yet.
fn more_later(raw: &Value) -> bool {
    raw["additionalTextEdits"].is_null() && !raw["data"].is_null()
}

fn clipped(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => {
            let cut = &s[..i];
            // (A block of code left open is closed.)
            format!("{cut}…{}", if cut.matches("```").count() % 2 == 1 { "\n```" } else { "" })
        }
        None => s.into(),
    }
}

/// The text with a server's edits made (each by the places of the old one).
fn changed(r: &ropey::Rope, edits: &[Value], e: Enc) -> String {
    let mut v: Vec<(Range<usize>, &str)> = edits.iter().filter_map(|m| Some((e.range(r, &m["range"], 0)?, m["newText"].as_str()?))).collect();
    v.sort_by_key(|m| (m.0.start, m.0.end));
    let mut out = r.clone();
    for (x, w) in v.into_iter().rev() {
        out.remove(x.clone());
        out.insert(x.start, w);
    }
    out.to_string()
}

/// Gives the text its new state line by line: the carets keep their places.
fn replace(d: &mut Doc, text: &str) {
    let text = text.replace("\r\n", "\n");
    let old = d.b.rope.to_string();
    if old == text {
        return;
    }
    let edits = line_edits(&d.b.rope, &old, &text);
    d.ed().around_carets(edits);
}

/// What to replace (by characters) to have `text` instead of `old`.
fn line_edits(r: &ropey::Rope, old: &str, text: &str) -> Vec<(Range<usize>, String)> {
    let one = |h: &crate::git::Hunk| {
        let (x, s) = crate::git::undo(text, old, h);
        (r.byte_to_char(x.start)..r.byte_to_char(x.end), s)
    };
    crate::git::hunks(text, old).iter().map(one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_state_line_by_line() {
        let mut rnd = crate::buffer::tests::rng(11);
        for _ in 0..3000 {
            let mut make = || (0..rnd(7)).map(|_| ["я", "b", "", "c"][rnd(4)]).collect::<Vec<_>>().join("\n");
            let (a, b) = (make(), make());
            let mut r = ropey::Rope::from_str(&a);
            let edits = line_edits(&r, &a, &b);
            assert!(edits.windows(2).all(|w| w[0].0.end <= w[1].0.start), "{a:?} {b:?} {edits:?}");
            for (x, s) in edits.into_iter().rev() {
                r.remove(x.clone());
                r.insert(x.start, &s);
            }
            assert_eq!(r.to_string(), b, "{a:?}");
        }
    }

    #[test]
    fn names_fit() {
        assert_eq!(fits("ti", "title"), Some(0));
        assert_eq!(fits("TI", "title"), Some(1));
        assert_eq!(fits("name", "first_name"), Some(2));
        assert_eq!(fits("slr", "select_related"), Some(4));
        assert_eq!(fits("xt", "text"), Some(3));
        assert_eq!(fits("zq", "title"), None);
    }

    #[test]
    fn judges() {
        let f = Facts::default();
        let v = |code: &str, sev: u8, m: &str| json!({"code": code, "severity": sev, "message": m, "range": {}});
        let j = |k, v: &Value, text: &str| judged(k, v, &f, text, true).map(|w| w.level);
        assert_eq!(j(Kind::Ty, &v("missing-attribute", 1, "Object of type `A` has no attribute `titl`"), ""), Some(Level::Error));
        assert_eq!(j(Kind::Ty, &v("missing-attribute", 1, "Object of type `A` has no attribute `get_x_display`"), ""), None);
        assert_eq!(j(Kind::Ty, &v("missing-attribute", 1, "Object of type `A` has no attribute `n`"), "a.annotate(n=Count(1))"), None);
        assert_eq!(j(Kind::Ty, &v("missing-union-attribute", 1, "Attribute `x` is not defined on `None`"), ""), Some(Level::Warning));
        assert_eq!(j(Kind::Ruff, &v("F821", 1, "Undefined name `x`"), ""), None);
        assert_eq!(j(Kind::Ruff, &v("F401", 2, "unused"), ""), Some(Level::Warning));
        assert_eq!(j(Kind::Html, &v("css", 1, "x"), "{% x %}"), None);
    }

    #[test]
    fn formats_in_place() {
        let r = ropey::Rope::from_str("a\nb\nc\n");
        let e = [json!({"range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 1}}, "newText": "xx"}), json!({"range": {"start": {"line": 0, "character": 1}, "end": {"line": 0, "character": 1}}, "newText": "!"})];
        assert_eq!(changed(&r, &e, Enc::Utf16), "a!\nxx\nc\n");
        assert!(clipped("```\nabcdef", 6).ends_with("\n```"));
    }
}
