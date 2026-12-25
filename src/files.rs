//! The project's files: listing, search in them, reading and writing.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::Arc;
use std::time::SystemTime;

use ignore::WalkBuilder;
use regex::Regex;

pub struct Text {
    pub text: String,
    /// Its lines end with \r\n (all of them: put back on saving).
    pub crlf: bool,
    pub time: Option<SystemTime>,
}

pub const MAX_OPEN: u64 = 100_000_000;

pub fn time(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

/// Err: why it can't be edited as text.
pub fn read(path: &Path) -> Result<Text, String> {
    let e = |e: std::io::Error| e.to_string();
    let meta = std::fs::metadata(path).map_err(e)?;
    if !meta.is_file() {
        return Err(crate::t("это не файл", "not a file").into());
    }
    if meta.len() > MAX_OPEN {
        return Err(crate::t("файл больше 100 МБ", "the file is over 100 MB").into());
    }
    let time = meta.modified().ok();
    let text = String::from_utf8(std::fs::read(path).map_err(e)?).map_err(|_| crate::t("это не текст в UTF-8", "not UTF-8 text").to_string())?;
    if text.contains('\0') {
        return Err(crate::t("это двоичный файл", "a binary file").into());
    }
    let n = text.matches('\n').count();
    let crlf = n > 0 && text.matches("\r\n").count() == n;
    Ok(Text { text: if crlf { text.replace("\r\n", "\n") } else { text }, crlf, time })
}

pub fn write(path: &Path, text: &str, crlf: bool) -> std::io::Result<Option<SystemTime>> {
    if crlf { std::fs::write(path, text.replace('\n', "\r\n"))? } else { std::fs::write(path, text)? }
    Ok(time(path))
}

#[derive(Clone, PartialEq, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub dir: bool,
}

/// Folders first, by name.
pub fn list(dir: &Path) -> Vec<Entry> {
    let mut v: Vec<Entry> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| Entry { path: e.path(), name: e.file_name().to_string_lossy().into_owned(), dir: e.path().is_dir() })
        .filter(|e| e.name != ".git")
        .collect();
    v.sort_by_key(|e| (!e.dir, e.name.to_lowercase()));
    v
}

pub fn walk(root: &Path) -> impl Iterator<Item = PathBuf> {
    WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .filter_entry(|e| !matches!(e.file_name().to_str(), Some(".git" | "node_modules")))
        .build()
        .flatten()
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .map(|e| e.into_path())
}

/// Every file but the ignored ones, as paths from the root.
pub fn all(root: PathBuf, ctx: egui::Context) -> Receiver<Vec<String>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut v: Vec<String> = walk(&root).take(200_000).filter_map(|p| Some(p.strip_prefix(&root).ok()?.to_string_lossy().into_owned())).collect();
        v.sort();
        let _ = tx.send(v);
        ctx.request_repaint();
    });
    rx
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub path: PathBuf,
    pub line: usize,
    /// Characters in the line.
    pub from: usize,
    pub to: usize,
    pub text: String,
}

pub const MAX_HITS: usize = 5000;

/// Looks through the project; `now` moved on stops it.
pub fn search(root: PathBuf, re: Regex, now: Arc<AtomicU64>, ctx: egui::Context) -> Receiver<Vec<Hit>> {
    let me = now.fetch_add(1, Ordering::SeqCst) + 1;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut n = 0;
        for path in walk(&root) {
            if now.load(Ordering::SeqCst) != me || n >= MAX_HITS {
                return;
            }
            if std::fs::metadata(&path).is_ok_and(|m| m.len() > 3_000_000) {
                continue;
            }
            let Ok(t) = read(&path) else { continue };
            let mut hits = Vec::new();
            for (i, l) in t.text.split('\n').enumerate() {
                for m in re.find_iter(l).filter(|m| !m.is_empty()) {
                    hits.push(Hit { path: path.clone(), line: i, from: l[..m.start()].chars().count(), to: l[..m.end()].chars().count(), text: l.to_string() });
                }
            }
            hits.truncate(MAX_HITS - n);
            n += hits.len();
            if !hits.is_empty() {
                if tx.send(hits).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        }
        ctx.request_repaint();
    });
    rx
}

/// The branch checked out in the folder.
pub fn branch(root: &Path) -> Option<String> {
    let dir = root.ancestors().find(|d| d.join(".git").is_dir())?;
    let head = std::fs::read_to_string(dir.join(".git/HEAD")).ok()?;
    let head = head.trim();
    Some(head.strip_prefix("ref: refs/heads/").map(String::from).unwrap_or_else(|| head.chars().take(8).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_writes_searches() {
        let d = std::env::temp_dir().join(format!("verstak-files-{}", std::process::id()));
        std::fs::create_dir_all(d.join("node_modules/x")).unwrap();
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::write(d.join(".gitignore"), "out.js\n").unwrap();
        std::fs::write(d.join("node_modules/x/a.js"), "needle").unwrap();
        std::fs::write(d.join("out.js"), "needle").unwrap();
        std::fs::write(d.join("bin"), [0xff, 0, 1]).unwrap();
        let f = d.join("src/a.js");
        std::fs::write(&f, "раз\r\nдва needle\r\n").unwrap();
        let t = read(&f).unwrap();
        assert!(t.crlf && t.text == "раз\nдва needle\n");
        write(&f, &t.text, true).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), "раз\r\nдва needle\r\n".as_bytes());
        assert!(read(&d.join("bin")).is_err() && read(&d).is_err());
        let hits: Vec<Hit> = search(d.clone(), Regex::new("needle").unwrap(), Default::default(), Default::default()).iter().flatten().collect();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!((hits[0].line, hits[0].from, hits[0].to), (1, 4, 10));
        assert_eq!(all(d.clone(), Default::default()).recv().unwrap(), [".gitignore", "bin", if cfg!(windows) { "src\\a.js" } else { "src/a.js" }]);
        assert!(list(&d)[0].dir);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
