//! A language server's client: the program that knows a language, asked
//! by JSON-RPC over its stdin and stdout.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use ropey::Rope;
use serde_json::{Value, json};

use crate::{os, proc};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Kind {
    Ty,
    Ruff,
    Html,
    Css,
    Json,
    Ts,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Ty => "ty (Python)",
            Kind::Ruff => "ruff (Python)",
            Kind::Html => "HTML",
            Kind::Css => "CSS",
            Kind::Json => "JSON",
            Kind::Ts => "TypeScript / JavaScript",
        }
    }
}

/// What a line's columns are counted in.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Enc {
    Utf8,
    #[default]
    Utf16,
    Utf32,
}

impl Enc {
    fn width(self, c: char) -> usize {
        match self {
            Enc::Utf8 => c.len_utf8(),
            Enc::Utf16 => c.len_utf16(),
            Enc::Utf32 => 1,
        }
    }

    /// (`lead` lines come before the text in what the server has.)
    pub fn place(self, r: &Rope, at: usize, lead: usize) -> Value {
        let at = at.min(r.len_chars());
        let l = r.char_to_line(at);
        let col: usize = r.slice(r.line_to_char(l)..at).chars().map(|c| self.width(c)).sum();
        json!({"line": l + lead, "character": col})
    }

    /// The character at the server's place; None above the text.
    pub fn at(self, r: &Rope, v: &Value, lead: usize) -> Option<usize> {
        let l = (v["line"].as_u64()? as usize).checked_sub(lead)?;
        let col = v["character"].as_u64()? as usize;
        if l >= r.len_lines() {
            return Some(r.len_chars());
        }
        let s = r.line_to_char(l);
        let (mut n, mut w) = (0, 0);
        for c in r.line(l).chars() {
            if c == '\n' || w >= col {
                break;
            }
            w += self.width(c);
            n += 1;
        }
        Some(s + n)
    }

    pub fn range(self, r: &Rope, v: &Value, lead: usize) -> Option<std::ops::Range<usize>> {
        let (a, z) = (self.at(r, &v["start"], lead)?, self.at(r, &v["end"], lead)?);
        Some(a..z.max(a))
    }
}

pub fn uri(p: &Path) -> String {
    let s = p.to_string_lossy();
    let s = if cfg!(windows) { format!("/{}", s.replace('\\', "/")) } else { s.into_owned() };
    let mut out = String::from("file://");
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~:".contains(&b) { out.push(b as char) } else { out += &format!("%{b:02X}") }
    }
    out
}

pub fn path(uri: &str) -> Option<PathBuf> {
    let s = uri.strip_prefix("file://")?.as_bytes();
    let mut v = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let hex = (s[i] == b'%').then(|| std::str::from_utf8(s.get(i + 1..i + 3)?).ok().and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        v.push(hex.unwrap_or(s[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    let s = String::from_utf8(v).ok()?;
    if !cfg!(windows) {
        return Some(s.into());
    }
    let s = s.strip_prefix('/').unwrap_or(&s).replace('/', "\\");
    // (`c:` and `C:` are one disk.)
    let head = s.get(..1)?.to_uppercase();
    Some(format!("{head}{}", &s[1..]).into())
}

#[derive(Default)]
pub struct Caps {
    pub enc: Enc,
    /// Signs that ask for hints as they're typed.
    pub triggers: Vec<char>,
    pub signs: Vec<char>,
    /// More about an item is asked apart.
    pub resolve: bool,
    pub complete: bool,
    pub hover: bool,
    pub define: bool,
    pub refs: bool,
    pub rename: bool,
    pub format: bool,
    pub fixes: bool,
    pub fix_resolve: bool,
    /// What's wrong is asked for, not told.
    pub pull: bool,
}

impl Caps {
    fn of(v: &Value) -> Caps {
        let has = |k: &str| !v[k].is_null() && v[k] != json!(false);
        let signs = |v: &Value| v.as_array().into_iter().flatten().filter_map(|c| c.as_str()?.chars().next()).collect::<Vec<_>>();
        Caps {
            enc: match v["positionEncoding"].as_str() {
                Some("utf-32") => Enc::Utf32,
                Some("utf-8") => Enc::Utf8,
                _ => Enc::Utf16,
            },
            triggers: signs(&v["completionProvider"]["triggerCharacters"]),
            signs: signs(&v["signatureHelpProvider"]["triggerCharacters"]),
            resolve: v["completionProvider"]["resolveProvider"] == json!(true),
            complete: has("completionProvider"),
            hover: has("hoverProvider"),
            define: has("definitionProvider"),
            refs: has("referencesProvider"),
            rename: has("renameProvider"),
            format: has("documentFormattingProvider"),
            fixes: has("codeActionProvider"),
            fix_resolve: v["codeActionProvider"]["resolveProvider"] == json!(true),
            pull: has("diagnosticProvider"),
        }
    }
}

/// How a server is started.
#[derive(Clone, Debug, PartialEq)]
pub struct Start {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub root: PathBuf,
    /// Given at the start, and whenever the server asks.
    pub settings: Value,
    /// When what it reads was changed last: then it's started anew.
    pub stamp: Option<std::time::SystemTime>,
}

pub enum News {
    Ready,
    Answer(u64, Result<Value, String>),
    Wrong(PathBuf, Vec<Value>),
    /// Changes to files the server asks to make.
    Edit(Value),
    Ended(String),
}

pub struct Server {
    pub caps: Option<Caps>,
    settings: Value,
    tx: Sender<Value>,
    rx: Receiver<Result<Value, String>>,
    pid: u32,
    next: u64,
    /// Said before it was ready to listen.
    early: Vec<Value>,
    docs: HashMap<PathBuf, i64>,
}

impl Drop for Server {
    fn drop(&mut self) {
        os::kill(self.pid, true);
    }
}

pub fn send(o: &mut impl Write, v: &Value) -> std::io::Result<()> {
    let b = serde_json::to_vec(v)?;
    write!(o, "Content-Length: {}\r\n\r\n", b.len())?;
    o.write_all(&b)?;
    o.flush()
}

pub fn read(r: &mut impl BufRead) -> Option<Value> {
    let mut n = 0;
    loop {
        let mut l = String::new();
        if r.read_line(&mut l).ok()? == 0 {
            return None;
        }
        let l = l.trim();
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            n = v.trim().parse().ok()?;
        }
    }
    let mut b = vec![0; n];
    r.read_exact(&mut b).ok()?;
    Some(serde_json::from_slice(&b).unwrap_or(Value::Null))
}

impl Server {
    pub fn start(s: &Start, ctx: &egui::Context) -> std::io::Result<Self> {
        let mut c = proc::command(&s.program, &s.root);
        c.args(&s.args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        os::group(&mut c);
        let mut child = c.spawn()?;
        let pid = child.id();
        let (mut i, o, mut e) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let (tx, says) = channel::<Value>();
        std::thread::spawn(move || {
            while let Ok(v) = says.recv() {
                if send(&mut i, &v).is_err() {
                    break;
                }
            }
        });
        // (Only the last of its complaints are kept.)
        let words = std::thread::spawn(move || {
            let (mut all, mut b) = (Vec::new(), [0u8; 4096]);
            while let Ok(n) = e.read(&mut b)
                && n > 0
            {
                all.extend_from_slice(&b[..n]);
                let cut = all.len().saturating_sub(4000);
                all.drain(..cut);
            }
            String::from_utf8_lossy(&all).into_owned()
        });
        let (told, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut r = BufReader::new(o);
            while let Some(v) = read(&mut r) {
                if told.send(Ok(v)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
            let _ = child.wait();
            let _ = told.send(Err(words.join().unwrap_or_default()));
            ctx.request_repaint();
        });
        let root = uri(&s.root);
        let _ = tx.send(json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "processId": std::process::id(),
            "rootUri": root,
            "workspaceFolders": [{"uri": root, "name": s.root.file_name().unwrap_or_default().to_string_lossy()}],
            "initializationOptions": s.settings,
            "capabilities": {
                "general": {"positionEncodings": ["utf-32", "utf-8", "utf-16"]},
                "workspace": {"configuration": true, "workspaceFolders": true, "applyEdit": true, "workspaceEdit": {"documentChanges": true}},
                "textDocument": {
                    "synchronization": {"didSave": true},
                    "completion": {"completionItem": {"snippetSupport": true, "documentationFormat": ["markdown", "plaintext"], "resolveSupport": {"properties": ["documentation", "detail", "additionalTextEdits"]}}},
                    "hover": {"contentFormat": ["markdown", "plaintext"]},
                    "signatureHelp": {"signatureInformation": {"documentationFormat": ["markdown", "plaintext"], "parameterInformation": {"labelOffsetSupport": true}, "activeParameterSupport": true}},
                    "definition": {"linkSupport": true},
                    "rename": {"prepareSupport": false},
                    "codeAction": {"dataSupport": true, "resolveSupport": {"properties": ["edit"]}, "codeActionLiteralSupport": {"codeActionKind": {"valueSet": ["", "quickfix", "refactor", "source", "source.fixAll", "source.organizeImports"]}}},
                    "publishDiagnostics": {"relatedInformation": false, "codeDescriptionSupport": true, "dataSupport": true, "tagSupport": {"valueSet": [1, 2]}},
                },
            },
        }}));
        Ok(Server { caps: None, settings: s.settings.clone(), tx, rx, pid, next: 1, early: Vec::new(), docs: HashMap::new() })
    }

    fn say(&mut self, v: Value) {
        if self.caps.is_some() { _ = self.tx.send(v) } else { self.early.push(v) }
    }

    pub fn tell(&mut self, method: &str, params: Value) {
        self.say(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    pub fn ask(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next;
        self.next += 1;
        self.say(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        id
    }

    pub fn forget(&mut self, id: u64) {
        self.tell("$/cancelRequest", json!({"id": id}));
    }

    /// The text as it's now.
    pub fn text(&mut self, p: &Path, lang: &str, text: &str) {
        let u = uri(p);
        match self.docs.get_mut(p) {
            Some(v) => {
                *v += 1;
                let v = *v;
                self.tell("textDocument/didChange", json!({"textDocument": {"uri": u, "version": v}, "contentChanges": [{"text": text}]}));
            }
            None => {
                self.docs.insert(p.into(), 1);
                self.tell("textDocument/didOpen", json!({"textDocument": {"uri": u, "languageId": lang, "version": 1, "text": text}}));
            }
        }
    }

    pub fn close(&mut self, p: &Path) {
        if self.docs.remove(p).is_some() {
            self.tell("textDocument/didClose", json!({"textDocument": {"uri": uri(p)}}));
        }
    }

    pub fn docs(&self) -> impl Iterator<Item = &PathBuf> {
        self.docs.keys()
    }

    /// Settings by the name asked: `ruff.lint` is the `lint` of ruff's.
    fn setting(&self, section: &str) -> Value {
        let v = &self.settings;
        if v[section].is_null() { section.split('.').try_fold(v, |v, k| v.get(k)).cloned().unwrap_or(json!({})) } else { v[section].clone() }
    }

    pub fn news(&mut self) -> Vec<News> {
        let mut out = Vec::new();
        loop {
            let mut v = match self.rx.try_recv() {
                Ok(Ok(v)) => v,
                Ok(Err(words)) => {
                    out.push(News::Ended(words));
                    break;
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            };
            let id = v["id"].clone();
            match v["method"].as_str() {
                Some(m) if !id.is_null() => {
                    let r = match m {
                        "workspace/configuration" => v["params"]["items"].as_array().into_iter().flatten().map(|i| self.setting(i["section"].as_str().unwrap_or(""))).collect(),
                        "workspace/applyEdit" => {
                            out.push(News::Edit(v["params"]["edit"].take()));
                            json!({"applied": true})
                        }
                        _ => Value::Null,
                    };
                    let _ = self.tx.send(json!({"jsonrpc": "2.0", "id": id, "result": r}));
                }
                Some("textDocument/publishDiagnostics") => {
                    if let (Some(p), Value::Array(all)) = (v["params"]["uri"].as_str().and_then(path), v["params"]["diagnostics"].take()) {
                        out.push(News::Wrong(p, all));
                    }
                }
                Some(_) => {}
                None if id == json!(0) => {
                    self.caps = Some(Caps::of(&v["result"]["capabilities"]));
                    let _ = self.tx.send(json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
                    for e in std::mem::take(&mut self.early) {
                        let _ = self.tx.send(e);
                    }
                    out.push(News::Ready);
                }
                None => {
                    if let Some(id) = id.as_u64() {
                        out.push(News::Answer(id, if v["error"].is_object() { Err(v["error"]["message"].as_str().unwrap_or("?").into()) } else { Ok(v["result"].take()) }));
                    }
                }
            }
        }
        out
    }
}

/// `$1`, `${2:name}` taken out of a snippet: the text and what's selected
/// in it (the first stop; else `$0`).
pub fn snippet(s: &str) -> (String, std::ops::Range<usize>) {
    let mut out = String::new();
    let mut n = 0;
    let mut stops: Vec<(u32, std::ops::Range<usize>)> = Vec::new();
    // (Stops still open: a name within a name.)
    let mut open: Vec<(u32, usize)> = Vec::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\\' if it.peek().is_some_and(|c| "$}\\".contains(*c)) => {
                out.push(it.next().unwrap());
                n += 1;
            }
            '$' if it.peek().is_some_and(|c| c.is_ascii_digit() || *c == '{') => {
                let brace = it.next_if_eq(&'{').is_some();
                let mut k = 0;
                while let Some(d) = it.next_if(char::is_ascii_digit) {
                    k = k * 10 + d.to_digit(10).unwrap();
                }
                if !brace {
                    stops.push((k, n..n));
                } else if it.next_if_eq(&'}').is_some() {
                    stops.push((k, n..n));
                } else if it.next_if_eq(&'|').is_some() {
                    // Of choices, the first.
                    let from = n;
                    while let Some(c) = it.next_if(|c| *c != ',' && *c != '|') {
                        out.push(c);
                        n += 1;
                    }
                    for c in it.by_ref() {
                        if c == '}' {
                            break;
                        }
                    }
                    stops.push((k, from..n));
                } else {
                    it.next_if_eq(&':');
                    open.push((k, n));
                }
            }
            '}' if !open.is_empty() => {
                let (k, from) = open.pop().unwrap();
                stops.push((k, from..n));
            }
            c => {
                out.push(c);
                n += 1;
            }
        }
    }
    let first = stops.iter().filter(|s| s.0 > 0).min_by_key(|s| s.0).or(stops.iter().find(|s| s.0 == 0));
    let at = first.map_or(n..n, |s| s.1.clone());
    (out, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_by_encoding() {
        let r = Rope::from_str("a\nпр😀x\n");
        for (e, col) in [(Enc::Utf8, 8), (Enc::Utf16, 4), (Enc::Utf32, 3)] {
            let v = e.place(&r, 5, 2);
            assert_eq!(v, json!({"line": 3, "character": col}), "{e:?}");
            assert_eq!(e.at(&r, &v, 2), Some(5));
        }
        assert_eq!(Enc::Utf16.at(&r, &json!({"line": 0, "character": 99}), 0), Some(1), "no further than the line");
        assert_eq!(Enc::Utf16.at(&r, &json!({"line": 0, "character": 0}), 1), None);
        assert_eq!(Enc::Utf16.at(&r, &json!({"line": 9, "character": 0}), 0), Some(r.len_chars()));
    }

    #[test]
    fn uris() {
        let p = if cfg!(windows) { r"C:\мой сайт\a+b.py" } else { "/tmp/мой сайт/a+b.py" };
        let u = uri(Path::new(p));
        assert!(u.is_ascii() && !u.contains(' '), "{u}");
        assert_eq!(path(&u).unwrap(), Path::new(p));
        assert_eq!(path("https://x"), None);
    }

    #[test]
    fn snippets() {
        assert_eq!(snippet("color: $0;"), ("color: ;".into(), 7..7));
        assert_eq!(snippet("<${1:div}>$2</$1>"), ("<div></>".into(), 1..4));
        assert_eq!(snippet("a\\$b"), ("a$b".into(), 3..3));
        assert_eq!(snippet("x: ${1|да,нет|} $"), ("x: да $".into(), 3..5));
    }

    #[test]
    fn messages() {
        let mut b = Vec::new();
        send(&mut b, &json!({"a": "ы"})).unwrap();
        send(&mut b, &json!(2)).unwrap();
        let mut r = std::io::Cursor::new(b);
        assert_eq!(read(&mut r), Some(json!({"a": "ы"})));
        assert_eq!(read(&mut r), Some(json!(2)));
        assert_eq!(read(&mut r), None);
    }
}
