//! The project's repository, by the system's own git: what has changed, the
//! history, the branches; and what's done to them. Nothing here asks
//! anything: a program that wants a password fails, and that's shown.

use std::collections::HashSet;
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::proc::{self, Step, find};
use crate::t;

pub fn program() -> Option<PathBuf> {
    // (On a Mac without the developer's tools `git` is there only to offer
    // them, in a window, each time.)
    if cfg!(target_os = "macos") && find("git").is_some_and(|p| p == Path::new("/usr/bin/git")) && !crate::os::command("xcode-select").arg("-p").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()) {
        return None;
    }
    find("git")
}

/// What every call of git gets: no questions, no editor, messages that can
/// be told apart, nothing of a repository Verstak itself was started from.
const ENV: &[(&str, &str)] = &[("GIT_TERMINAL_PROMPT", "0"), ("GIT_EDITOR", "true"), ("GIT_MERGE_AUTOEDIT", "no"), ("LANGUAGE", "en")];
const FOREIGN: &[&str] = &["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX", "GIT_LITERAL_PATHSPECS"];

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut c = proc::command(Path::new("git"), dir);
    c.envs(ENV.iter().copied());
    for k in FOREIGN {
        c.env_remove(k);
    }
    c.args(args);
    c
}

/// Runs git; its output, or what it said was wrong.
pub fn run(dir: &Path, args: &[&str]) -> Result<String, String> {
    with(dir, args, None).map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// Something only looked at: no locks taken, no program of the repository's
/// own choice started.
fn ask(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut all = vec!["--no-optional-locks", "-c", "core.fsmonitor=false"];
    all.extend(args);
    run(dir, &all)
}

/// `paths`: given on the input, as they are (`[id].html` is a name).
fn with(dir: &Path, args: &[&str], paths: Option<&[String]>) -> Result<Vec<u8>, String> {
    let mut c = command(dir, args);
    if paths.is_some() {
        c.args(["--pathspec-from-file=-", "--pathspec-file-nul"]).env("GIT_LITERAL_PATHSPECS", "1").stdin(Stdio::piped());
    }
    let mut child = c.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("git: {e}"))?;
    if let (Some(p), Some(mut i)) = (paths, child.stdin.take()) {
        let all = p.join("\0");
        std::thread::spawn(move || i.write_all(all.as_bytes()));
    }
    let o = child.wait_with_output().map_err(|e| e.to_string())?;
    if o.status.success() {
        return Ok(o.stdout);
    }
    // (What a hook or `commit` has to say may be in either.)
    let said = [&o.stderr, &o.stdout].map(|b| String::from_utf8_lossy(b).lines().map(proc::plain).collect::<Vec<_>>().join("\n").trim().to_string());
    let said = said.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
    Err(if said.is_empty() { format!("git {}: {}", args.first().unwrap_or(&""), o.status) } else { said })
}

/// A file that differs from the last commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    /// From the repository's root, with `/`.
    pub path: String,
    /// Its name before.
    pub was: Option<String>,
    /// What the next commit has of it, and what's changed since: git's letters.
    pub x: char,
    pub y: char,
    pub conflict: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tick {
    No,
    /// The commit has an earlier state of it.
    Part,
    Yes,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum How {
    Changed,
    New,
    Gone,
    Conflict,
}

impl File {
    pub fn tick(&self) -> Tick {
        match (self.x, self.y) {
            _ if self.conflict => Tick::No,
            ('.' | '?', _) => Tick::No,
            (_, '.') => Tick::Yes,
            _ => Tick::Part,
        }
    }
    pub fn how(&self) -> How {
        if self.conflict {
            How::Conflict
        } else if self.y == 'D' || (self.x == 'D' && self.y == '.') {
            How::Gone
        } else if matches!(self.x, '?' | 'A') || self.y == 'A' {
            How::New
        } else {
            How::Changed
        }
    }
    /// The last commit doesn't have it.
    pub fn new(&self) -> bool {
        matches!(self.x, '?' | 'A' | 'R' | 'C') || self.y == 'A'
    }
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
    pub fn folder(&self) -> &str {
        self.path.rsplit_once('/').map_or("", |x| x.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub id: String,
    pub parents: Vec<String>,
    pub who: String,
    /// Seconds since 1970.
    pub when: i64,
    pub message: String,
    /// The remote doesn't have it yet.
    pub ours: bool,
}

impl Commit {
    pub fn title(&self) -> &str {
        self.message.lines().next().unwrap_or("")
    }
    pub fn short(&self) -> &str {
        &self.id[..self.id.len().min(8)]
    }
}

/// Something begun and waiting for an end.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Doing {
    Merge,
    Rebase,
    Pick,
    Revert,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub root: PathBuf,
    /// The repository's own folder.
    pub dir: PathBuf,
    /// The last commit (None: there's none yet).
    pub head: Option<String>,
    /// None: a commit is checked out, not a branch.
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub files: Vec<File>,
    pub doing: Option<Doing>,
    /// The branches here and the remotes' (`origin/main`), the latest first.
    pub branches: Vec<String>,
    pub far: Vec<String>,
    pub remotes: Vec<String>,
    /// The last commits, `log_all`: there are no more.
    pub log: Vec<Commit>,
    pub log_all: bool,
    pub stashes: Vec<String>,
    /// The author's name and address are known to git.
    pub named: bool,
    /// How to bring together what has diverged is set by the user.
    pub pull_set: bool,
    /// The references as they were: the same ones, the same history.
    refs: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum No {
    /// There's no git.
    Git,
    /// The folder isn't in a repository.
    Repo,
    Other(String),
}

/// `git status --porcelain=v2 --branch -z`.
fn status(out: &str, s: &mut State) {
    let mut it = out.split('\0');
    while let Some(l) = it.next() {
        if let Some(h) = l.strip_prefix("# branch.") {
            let (k, v) = h.split_once(' ').unwrap_or((h, ""));
            match k {
                "oid" => s.head = Some(v.to_string()).filter(|v| v != "(initial)"),
                "head" => s.branch = Some(v.to_string()).filter(|v| v != "(detached)"),
                "upstream" => s.upstream = Some(v.into()),
                "ab" => {
                    let n: Vec<usize> = v.split(' ').filter_map(|n| n[1..].parse().ok()).collect();
                    if let [a, b] = n[..] {
                        (s.ahead, s.behind) = (a, b);
                    }
                }
                _ => {}
            }
            continue;
        }
        let (kind, rest) = l.split_once(' ').unwrap_or((l, ""));
        // (How many fields go before the path.)
        let skip = match kind {
            "1" => 7,
            "2" => 8,
            "u" => 9,
            "?" => 0,
            _ => continue,
        };
        let Some(path) = rest.splitn(skip + 1, ' ').nth(skip) else { continue };
        let mut xy = if kind == "?" { "??" } else { rest }.chars();
        let (x, y) = (xy.next().unwrap_or('.'), xy.next().unwrap_or('.'));
        let was = if kind == "2" { it.next().map(String::from) } else { None };
        s.files.push(File { path: path.into(), was, x, y, conflict: kind == "u" });
    }
    s.files.sort_by(|a, b| (!a.conflict, a.folder(), a.name()).cmp(&(!b.conflict, b.folder(), b.name())));
}

/// `git log -z` in the format of `look`.
fn log(out: &str, ours: &HashSet<&str>) -> Vec<Commit> {
    let one = |l: &str| {
        let mut p = l.splitn(5, '\x1f');
        let id = p.next()?.to_string();
        let parents = p.next()?.split(' ').filter(|s| !s.is_empty()).map(String::from).collect();
        let (who, when, message) = (p.next()?.into(), p.next()?.parse().ok()?, p.next()?.trim().to_string());
        Some(Commit { ours: ours.contains(id.as_str()), id, parents, who, when, message })
    };
    out.split('\0').filter_map(one).collect()
}

/// What the folder's repository is like. `was`: the last answer, so that
/// what hasn't changed isn't asked again; `deep`: how many commits to show.
pub fn look(folder: &Path, was: Option<&State>, deep: usize) -> Result<State, No> {
    let was = was.filter(|w| w.dir.join("HEAD").is_file());
    let mut s = State::default();
    match was {
        Some(w) => (s.root, s.dir) = (w.root.clone(), w.dir.clone()),
        None => {
            if program().is_none() {
                return Err(No::Git);
            }
            let out = ask(folder, &["rev-parse", "--show-toplevel", "--absolute-git-dir"]).map_err(|e| if e.contains("not a git repository") { No::Repo } else { No::Other(e) })?;
            let mut l = out.lines().map(|l| crate::os::real(Path::new(l)));
            (s.root, s.dir) = (l.next().unwrap_or_default(), l.next().unwrap_or_default());
        }
    }
    let root = s.root.clone();
    let q = |args: &[&str]| ask(&root, args);
    let out = q(&["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all"]).map_err(No::Other)?;
    s.refs = q(&["for-each-ref", "--sort=-committerdate", "--format=%(refname)%00%(objectname)%00%(symref)", "refs/heads", "refs/remotes", "refs/stash"]).map_err(No::Other)?;
    status(&out, &mut s);
    let has = |n: &str| s.dir.join(n).exists();
    s.doing = if has("rebase-merge") || has("rebase-apply") {
        Some(Doing::Rebase)
    } else if has("MERGE_HEAD") {
        Some(Doing::Merge)
    } else if has("CHERRY_PICK_HEAD") {
        Some(Doing::Pick)
    } else {
        has("REVERT_HEAD").then_some(Doing::Revert)
    };
    if let Some(w) = was
        && w.named
        && (&w.refs, &w.head, &w.branch, &w.upstream) == (&s.refs, &s.head, &s.branch, &s.upstream)
        && (w.log_all || w.log.len() >= deep)
    {
        let w = w.clone();
        return Ok(State { branches: w.branches, far: w.far, remotes: w.remotes, log: w.log, log_all: w.log_all, stashes: w.stashes, named: true, pull_set: w.pull_set, ..s });
    }
    for l in s.refs.lines() {
        let mut p = l.split('\0');
        let (name, sym) = (p.next().unwrap_or(""), p.nth(1).unwrap_or(""));
        if let Some(n) = name.strip_prefix("refs/heads/") {
            s.branches.push(n.into());
        } else if let Some(n) = name.strip_prefix("refs/remotes/").filter(|_| sym.is_empty()) {
            s.far.push(n.into());
        }
    }
    let lines = |r: Result<String, String>| r.unwrap_or_default().lines().map(String::from).collect::<Vec<_>>();
    s.remotes = lines(q(&["remote"]));
    if s.refs.contains("refs/stash\0") {
        s.stashes = lines(q(&["stash", "list", "--format=%gs"]));
    }
    if s.head.is_some() {
        let ours = match (&s.upstream, s.remotes.is_empty()) {
            (_, true) => String::new(),
            (Some(_), _) => q(&["rev-list", "-n", "1000", "@{upstream}..HEAD"]).unwrap_or_default(),
            _ => q(&["rev-list", "-n", "1000", "HEAD", "--not", "--remotes"]).unwrap_or_default(),
        };
        let n = (deep + 1).to_string();
        let out = q(&["log", "-z", "-n", &n, "--no-show-signature", "--format=%H%x1f%P%x1f%an%x1f%at%x1f%B"]).map_err(No::Other)?;
        s.log = log(&out, &ours.lines().collect());
        s.log_all = s.log.len() <= deep;
        s.log.truncate(deep);
    }
    let set = q(&["config", "--name-only", "--get-regexp", r"^(user\.(name|email)|pull\.(rebase|ff)|branch\..*\.rebase)$"]).unwrap_or_default();
    let known = |k: &str, env: &str| set.lines().any(|l| l == k) || std::env::var_os(env).is_some();
    s.named = known("user.name", "GIT_AUTHOR_NAME") && known("user.email", "GIT_AUTHOR_EMAIL");
    s.pull_set = set.lines().any(|l| !l.starts_with("user."));
    Ok(s)
}

/// A file's text in a commit (`rev` "" is what the next commit would have);
/// None: it isn't there. Err: it isn't text.
pub fn text(root: &Path, rev: &str, path: &str) -> Result<Option<String>, String> {
    let at = format!("{rev}:{path}");
    if ask(root, &["cat-file", "-e", &at]).is_err() {
        return Ok(None);
    }
    let b = with(root, &["cat-file", "blob", &at], None)?;
    plain(b).map(Some)
}

fn plain(b: Vec<u8>) -> Result<String, String> {
    let bad = || t("Это двоичный файл.", "It's a binary file.").to_string();
    let s = String::from_utf8(b).map_err(|_| bad())?;
    if s.contains('\0') { Err(bad()) } else { Ok(s.replace("\r\n", "\n")) }
}

/// The same of the folder's file.
pub fn text_now(path: &Path) -> Result<Option<String>, String> {
    if path.is_dir() {
        return Err(t("Это папка другого репозитория.", "It's another repository's folder.").into());
    }
    match std::fs::metadata(path) {
        Err(_) => Ok(None),
        Ok(m) if m.len() > 20_000_000 => Err(t("Файл слишком большой для сравнения.", "The file is too big to compare.").into()),
        Ok(_) => plain(std::fs::read(path).map_err(|e| e.to_string())?).map(Some),
    }
}

/// What a commit changed, next to its first parent.
pub fn files_of(root: &Path, c: &Commit) -> Result<Vec<File>, String> {
    let mut args = vec!["diff-tree", "-r", "-M", "-z", "--no-commit-id", "--name-status"];
    match c.parents.first() {
        Some(p) => args.extend([p.as_str(), c.id.as_str()]),
        None => args.extend(["--root", c.id.as_str()]),
    }
    let out = ask(root, &args)?;
    let mut it = out.split('\0').filter(|s| !s.is_empty());
    let mut v = Vec::new();
    while let (Some(k), Some(p)) = (it.next(), it.next()) {
        let x = k.chars().next().unwrap_or('M');
        let (path, was) = if matches!(x, 'R' | 'C') { (it.next().unwrap_or(p), Some(p.to_string())) } else { (p, None) };
        v.push(File { path: path.into(), was, x, y: '.', conflict: false });
    }
    Ok(v)
}

/// The steps things are done by.
pub fn step(title: impl Into<String>, root: &Path, args: &[&str]) -> Step {
    let (root, args): (PathBuf, Vec<String>) = (root.into(), args.iter().map(|a| a.to_string()).collect());
    Step::make(title, move || run(&root, &args.iter().map(String::as_str).collect::<Vec<_>>()).map(drop))
}

fn step_for(title: &str, root: &Path, args: &[&str], paths: Vec<String>) -> Step {
    let (root, args): (PathBuf, Vec<String>) = (root.into(), args.iter().map(|a| a.to_string()).collect());
    Step::make(title, move || if paths.is_empty() { Ok(()) } else { with(&root, &args.iter().map(String::as_str).collect::<Vec<_>>(), Some(&paths)).map(drop) })
}

/// One that talks to the remote: seen as it goes, can be stopped. A
/// password is asked by the system's own window or not at all.
pub fn far(title: &str, root: &Path, args: &[&str]) -> Step {
    let mut s = Step::run(title, root, "git", args);
    for (k, v) in ENV {
        s = s.env(k, v);
    }
    let own = std::env::var_os("GIT_SSH_COMMAND").is_some() || std::env::var_os("GIT_SSH").is_some() || run(root, &["config", "core.sshCommand"]).is_ok();
    if std::env::var_os("SSH_ASKPASS").is_some() {
        s.env("SSH_ASKPASS_REQUIRE", "force")
    } else if own {
        s
    } else {
        s.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes")
    }
}

pub fn add(root: &Path, paths: Vec<String>) -> Step {
    step_for("add", root, &["add", "-A"], paths)
}

pub fn unadd(root: &Path, files: &[File]) -> Step {
    let paths = files.iter().flat_map(|f| std::iter::once(f.path.clone()).chain(f.was.clone())).collect();
    step_for("reset", root, &["reset", "-q"], paths)
}

fn trash(p: &Path) -> Result<(), String> {
    if cfg!(test) {
        let d = std::env::temp_dir().join(format!("verstak-trash-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        return std::fs::rename(p, d.join(p.file_name().unwrap_or_default())).map_err(|e| e.to_string());
    }
    trash::delete(p).map_err(|e| e.to_string())
}

/// The files as in the last commit; as they are now, they go to the trash.
pub fn discard(root: &Path, files: Vec<File>) -> Step {
    let root = root.to_path_buf();
    Step::make("restore", move || {
        for f in &files {
            let p = root.join(&f.path);
            if p.symlink_metadata().is_ok() {
                trash(&p)?;
            }
        }
        let staged: Vec<File> = files.iter().filter(|f| f.x != '?' && f.new()).cloned().collect();
        let paths: Vec<String> = staged.iter().flat_map(|f| std::iter::once(f.path.clone()).chain(f.was.clone())).collect();
        if !paths.is_empty() {
            with(&root, &["reset", "-q"], Some(&paths))?;
        }
        // (Renamed: the old name comes back. Copied: it never went.)
        let back: Vec<String> = files.iter().filter_map(|f| if f.new() { f.was.clone() } else { Some(f.path.clone()) }).collect();
        if !back.is_empty() {
            with(&root, &["restore", "--source=HEAD", "--staged", "--worktree"], Some(&back))?;
        }
        Ok(())
    })
}

/// A line of `.gitignore` for exactly this file.
pub fn ignore(root: &Path, path: &str) -> Result<(), String> {
    let f = root.join(".gitignore");
    let mut s = std::fs::read_to_string(&f).unwrap_or_default();
    if !s.is_empty() && !s.ends_with('\n') {
        s.push('\n');
    }
    s.push('/');
    for ch in path.chars() {
        if "*?[]\\".contains(ch) {
            s.push('\\');
        }
        s.push(ch);
    }
    s.push('\n');
    std::fs::write(f, s).map_err(|e| e.to_string())
}

/// What a repository of a web project has no use for.
pub const IGNORE: &str = ".venv/\nvenv/\n__pycache__/\n*.pyc\n.env\n*.sqlite3\nnode_modules/\nstaticfiles/\nmedia/\n.idea/\n.vscode/\n.DS_Store\n";

/// A file that looks like passwords or data, which others shouldn't get.
pub fn private(path: &str) -> bool {
    let n = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    n == ".env" || (n.starts_with(".env.") && !["example", "sample", "template", "dist"].iter().any(|e| n.ends_with(e))) || [".sqlite3", ".pem", ".key", ".pfx", ".p12"].iter().any(|e| n.ends_with(e)) || n.starts_with("id_rsa") || n.starts_with("id_ed25519")
}

/// A name git takes for a branch.
pub fn branch_name(s: &str) -> String {
    let s: String = s.trim().chars().map(|c| if c.is_whitespace() || c.is_control() || "~^:?*[\\".contains(c) { '-' } else { c }).collect();
    s.replace("..", "-").replace("@{", "-").trim_matches(['/', '-', '.']).to_string()
}

/// The repository's address, of what was pasted: a page of GitHub's or a whole
/// command will do.
pub fn address(s: &str) -> String {
    let s = s.trim();
    // (A folder's name may have spaces; `--depth 1` has a number of its own.)
    let s = match s.strip_prefix("git clone ") {
        Some(c) => c.split_whitespace().find(|w| w.contains(['/', ':', '\\']) && !w.starts_with('-')).unwrap_or(""),
        None if s.starts_with('-') => "",
        None => s,
    };
    let bare = ["github.com/", "gitlab.com/", "bitbucket.org/", "codeberg.org/"].iter().any(|h| s.starts_with(h));
    let s = if bare { format!("https://{s}") } else { s.to_string() };
    for h in ["https://github.com/", "http://github.com/"] {
        if let Some(rest) = s.strip_prefix(h) {
            let v: Vec<&str> = rest.split(['/', '?', '#']).filter(|p| !p.is_empty()).take(2).collect();
            return if v.len() == 2 { format!("https://github.com/{}/{}", v[0], v[1]) } else { String::new() };
        }
    }
    s
}

/// The folder git would make for it.
pub fn folder_name(address: &str) -> String {
    let s = address.trim_end_matches(['/', '\\']);
    let s = s.strip_suffix("/.git").unwrap_or(s);
    let s = s.rsplit(['/', ':', '\\']).next().unwrap_or("");
    s.strip_suffix(".git").unwrap_or(s).to_string()
}

/// What went wrong, in words of what to do; None: git's own say it.
pub fn advice(said: &str) -> Option<&'static str> {
    let has = |w: &[&str]| w.iter().any(|w| said.contains(w));
    Some(if has(&["could not read Username", "could not read Password", "terminal prompts disabled", "Authentication failed", "Permission denied (publickey", "Host key verification failed", "Support for password authentication was removed"]) {
        t("Сервер не узнал вас: git нужен ключ или пароль. Один раз выполните это в терминале, там он сможет спросить.", "The server didn't recognize you: git needs a key or a password. Do it once in the terminal, where it can ask.")
    } else if has(&["[rejected]", "fetch first", "non-fast-forward"]) {
        t("На сервере есть коммиты, которых здесь нет. Сначала получите их, затем отправьте снова.", "The server has commits that aren't here. Pull them first, then push again.")
    } else if has(&["would be overwritten by"]) {
        t("Незакоммиченные изменения помешали. Закоммитьте их или отложите.", "Uncommitted changes are in the way. Commit them or put them aside.")
    } else if has(&["Automatic merge failed", "CONFLICT ("]) {
        t("Одни и те же строки изменены по-разному. Откройте отмеченные файлы и выберите, что оставить.", "The same lines were changed differently. Open the marked files and choose what to keep.")
    } else if has(&["is not fully merged"]) {
        t("В ветке есть коммиты, которых нет в текущей.", "The branch has commits the current one doesn't.")
    } else if has(&["Could not resolve host", "unable to access", "Connection timed out", "Connection refused", "Network is unreachable", "Could not resolve hostname"]) {
        t("Сервер недоступен: проверьте сеть и адрес.", "The server can't be reached: check the network and the address.")
    } else if has(&["Repository not found", "does not appear to be a git repository", "not found", "does not exist"]) && has(&["fatal: "]) {
        t("Такого репозитория нет, или он закрыт для вас. Проверьте адрес.", "There's no such repository, or it's closed to you. Check the address.")
    } else if has(&["index.lock"]) {
        t("С репозиторием работает другая программа git. Если её точно нет, удалите файл index.lock.", "Another git is at work in the repository. If there's surely none, delete the file index.lock.")
    } else if has(&["dubious ownership"]) {
        t("Папка принадлежит другому пользователю, и git ей не доверяет.", "The folder belongs to another user, and git doesn't trust it.")
    } else {
        return None;
    })
}

/// It would go through where git can ask for a password.
pub fn wants_terminal(said: &str) -> bool {
    ["could not read Username", "could not read Password", "terminal prompts disabled", "Authentication failed", "Permission denied (publickey", "Host key verification failed"].iter().any(|w| said.contains(w))
}

/// Lines that differ: the old ones, the new ones in their place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

/// (Lines are what's between `\n`: after the last one there's one more.)
pub fn hunks(a: &str, b: &str) -> Vec<Hunk> {
    let (a, b): (Vec<&str>, Vec<&str>) = (a.split('\n').collect(), b.split('\n').collect());
    let until = std::time::Instant::now() + std::time::Duration::from_millis(300);
    let ops = similar::capture_diff_slices_deadline(similar::Algorithm::Myers, &a, &b, Some(until));
    // (By what's alike: the places of what's only on one side aren't exact.)
    let mut v = Vec::new();
    let (mut i, mut j) = (0, 0);
    let same = ops.iter().filter(|o| o.tag() == similar::DiffTag::Equal).map(|o| (o.old_range(), o.new_range()));
    for (x, y) in same.chain(std::iter::once((a.len()..a.len(), b.len()..b.len()))) {
        if x.start > i || y.start > j {
            v.push(Hunk { old: i..x.start, new: j..y.start });
        }
        (i, j) = (x.end, y.end);
    }
    v
}

/// What to replace in the new text (a range of bytes) to have the hunk as
/// it was.
pub fn undo(old: &str, new: &str, h: &Hunk) -> (Range<usize>, String) {
    let lines: Vec<&str> = old.split('\n').collect();
    let mut text = lines[h.old.clone()].join("\n");
    let start = |n: usize| if n == 0 { Some(0) } else { new.match_indices('\n').nth(n - 1).map(|x| x.0 + 1) };
    match (start(h.new.start), start(h.new.end)) {
        (Some(a), Some(z)) => {
            if !h.old.is_empty() {
                text.push('\n');
            }
            (a..z, text)
        }
        // (Up to the very end: there's no `\n` after it.)
        (Some(a), None) if !h.old.is_empty() || a == 0 => (a..new.len(), text),
        (Some(a), None) => (a - 1..new.len(), String::new()),
        _ => (new.len()..new.len(), format!("\n{text}")),
    }
}

/// Two versions of the same lines, left by a merge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    /// The lines of the marks: `<<<<<<<`, `|||||||` if it's there, `=======`, `>>>>>>>`.
    pub from: usize,
    pub base: Option<usize>,
    pub mid: usize,
    pub to: usize,
    pub names: (String, String),
}

pub fn conflicts(text: &str) -> Vec<Conflict> {
    if !text.contains("<<<<<<< ") {
        return Vec::new();
    }
    let mut v = Vec::new();
    let (mut from, mut base, mut mid): (Option<(usize, &str)>, _, _) = (None, None, None);
    for (i, l) in text.split('\n').enumerate() {
        if let Some(n) = l.strip_prefix("<<<<<<< ") {
            (from, base, mid) = (Some((i, n)), None, None);
        } else if from.is_some() && mid.is_none() && l.starts_with("|||||||") {
            base = Some(i);
        } else if from.is_some() && mid.is_none() && l == "=======" {
            mid = Some(i);
        } else if let Some(n) = l.strip_prefix(">>>>>>>")
            && let (Some((f, a)), Some(m)) = (from, mid)
        {
            v.push(Conflict { from: f, base, mid: m, to: i, names: (a.trim().into(), n.trim().into()) });
            from = None;
        }
    }
    v
}

impl Conflict {
    /// The lines kept: the upper ones, the lower ones.
    pub fn kept(&self, upper: bool, lower: bool) -> Vec<Range<usize>> {
        let mut v = Vec::new();
        if upper {
            v.push(self.from + 1..self.base.unwrap_or(self.mid));
        }
        if lower {
            v.push(self.mid + 1..self.to);
        }
        v
    }
}

/// How long ago, or the day.
pub fn ago(when: i64, now: i64) -> String {
    let d = (now - when).max(0);
    let n = |n: i64, ru: &'static str, en: &'static str| format!("{n} {}", t(ru, en));
    match d {
        0..60 => t("только что", "just now").into(),
        60..3600 => n(d / 60, "мин назад", "min ago"),
        3600..86400 => n(d / 3600, "ч назад", "h ago"),
        86400..2592000 => n(d / 86400, "дн назад", "d ago"),
        _ => date(when),
    }
}

/// (Days to a date: Howard Hinnant's civil_from_days.)
fn date(when: i64) -> String {
    let z = when.div_euclid(86400) + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:02}.{m:02}.{}", doy - (153 * mp + 2) / 5 + 1, yoe + era * 400 + i64::from(m <= 2))
}

/// The tests' git: nothing of the user's settings, an author of its own.
#[cfg(test)]
pub fn for_tests() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        let f = std::env::temp_dir().join(format!("verstak-gitconfig-{}", std::process::id()));
        std::fs::write(&f, "[user]\n\tname = Tester\n\temail = tester@example.com\n[init]\n\tdefaultBranch = main\n").unwrap();
        std::env::set_var("GIT_CONFIG_GLOBAL", f);
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(name: &str) -> PathBuf {
        for_tests();
        let d = std::env::temp_dir().join(format!("verstak-git-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let d = crate::os::real(&d);
        run(&d, &["init", "-q", "-b", "main"]).unwrap();
        run(&d, &["config", "core.autocrlf", "false"]).unwrap();
        d
    }

    fn put(d: &Path, f: &str, s: &str) {
        let p = d.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    }

    fn go(s: Step) -> Result<(), String> {
        match s.what {
            proc::What::Do(f) => f(),
            _ => unreachable!(),
        }
    }

    fn commit(d: &Path, m: &str) {
        run(d, &["add", "-A"]).unwrap();
        run(d, &["commit", "-q", "-m", m]).unwrap();
    }

    fn by<'a>(s: &'a State, p: &str) -> &'a File {
        s.files.iter().find(|f| f.path == p).unwrap_or_else(|| panic!("{p}: {:?}", s.files))
    }

    #[test]
    fn looks_ticks_and_discards() {
        let d = repo("one");
        assert_eq!(look(&std::env::temp_dir(), None, 5), Err(No::Repo));
        put(&d, "a b.txt", "1\n2\n3\n");
        put(&d, "папка/[id].html", "x\n");
        put(&d, "папка/i.html", "x\n");
        let s = look(&d, None, 5).unwrap();
        assert_eq!((s.head.clone(), s.branch.as_deref(), s.files.len(), s.named), (None, Some("main"), 3, true));
        // Ticked before there's any commit, by its exact name; and unticked.
        go(add(&d, vec!["папка/[id].html".into()])).unwrap();
        let s = look(&d, Some(&s), 5).unwrap();
        assert_eq!((by(&s, "папка/[id].html").tick(), by(&s, "папка/i.html").tick()), (Tick::Yes, Tick::No));
        go(unadd(&d, &s.files[1..2])).unwrap();
        commit(&d, "первый\n\nподробно");
        put(&d, "a b.txt", "1\n2!\n3\n");
        go(add(&d, vec!["a b.txt".into()])).unwrap();
        put(&d, "a b.txt", "1\n2!!\n3\n");
        put(&d, "new.txt", "n");
        std::fs::rename(d.join("папка/i.html"), d.join("папка/j.html")).unwrap();
        go(add(&d, vec!["папка/i.html".into(), "папка/j.html".into()])).unwrap();
        let s = look(&d, Some(&s), 5).unwrap();
        assert_eq!((by(&s, "a b.txt").tick(), by(&s, "a b.txt").how()), (Tick::Part, How::Changed));
        assert_eq!(by(&s, "new.txt").how(), How::New);
        assert_eq!(by(&s, "папка/j.html").was.as_deref(), Some("папка/i.html"));
        assert_eq!((s.log.len(), s.log[0].title(), s.log[0].who.as_str(), s.log_all), (1, "первый", "Tester", true));
        assert_eq!(s.log[0].message, "первый\n\nподробно");
        assert_eq!(files_of(&d, &s.log[0]).unwrap().len(), 3);
        assert_eq!(text(&d, "HEAD", "a b.txt").unwrap().unwrap(), "1\n2\n3\n");
        assert_eq!(text(&d, "HEAD", "no").unwrap(), None);
        // All of it back as it was.
        go(discard(&d, s.files.clone())).unwrap();
        let s = look(&d, Some(&s), 5).unwrap();
        assert_eq!(s.files, []);
        assert_eq!(std::fs::read_to_string(d.join("a b.txt")).unwrap(), "1\n2\n3\n");
        assert!(d.join("папка/i.html").exists() && !d.join("new.txt").exists() && !d.join("папка/j.html").exists());
        // Left out by name.
        put(&d, "s[1].txt", "");
        ignore(&d, "s[1].txt").unwrap();
        let s = look(&d, Some(&s), 5).unwrap();
        assert_eq!(s.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), [".gitignore"]);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn merges_and_conflicts() {
        let d = repo("two");
        put(&d, "a.txt", "раз\nдва\nтри\n");
        commit(&d, "one");
        run(&d, &["switch", "-q", "-c", "side"]).unwrap();
        put(&d, "a.txt", "раз\nside\nтри\n");
        commit(&d, "side");
        run(&d, &["switch", "-q", "main"]).unwrap();
        put(&d, "a.txt", "раз\nmain\nтри\n");
        commit(&d, "main");
        let e = go(step("merge", &d, &["merge", "--no-edit", "side"])).unwrap_err();
        assert!(advice(&e).is_some(), "{e}");
        let s = look(&d, None, 5).unwrap();
        assert_eq!((s.doing, s.files[0].how(), s.files[0].tick()), (Some(Doing::Merge), How::Conflict, Tick::No));
        assert_eq!(s.branches.len(), 2);
        let text = std::fs::read_to_string(d.join("a.txt")).unwrap();
        let c = conflicts(&text);
        assert_eq!((c.len(), c[0].from, c[0].to, c[0].names.clone()), (1, 1, 5, ("HEAD".into(), "side".into())));
        assert_eq!((c[0].kept(true, false), c[0].kept(true, true)), (vec![2..3], vec![2..3, 4..5]));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn ahead_and_behind() {
        let (a, b) = (repo("far"), repo("near"));
        put(&a, "x", "1");
        commit(&a, "one");
        run(&b, &["remote", "add", "origin", a.to_str().unwrap()]).unwrap();
        run(&b, &["fetch", "-q"]).unwrap();
        run(&b, &["switch", "-q", "--track", "origin/main"]).ok();
        run(&b, &["reset", "-q", "--hard", "origin/main"]).unwrap();
        run(&b, &["branch", "-q", "-u", "origin/main"]).unwrap();
        put(&b, "y", "1");
        commit(&b, "ours");
        put(&a, "z", "1");
        commit(&a, "theirs");
        run(&b, &["fetch", "-q"]).unwrap();
        let s = look(&b, None, 1).unwrap();
        assert_eq!((s.ahead, s.behind, s.upstream.as_deref()), (1, 1, Some("origin/main")));
        assert_eq!((s.log.len(), s.log_all, s.log[0].ours, s.far.clone()), (1, false, true, vec!["origin/main".to_string()]));
        let s = look(&b, Some(&s), 5).unwrap();
        assert_eq!((s.log.len(), s.log[1].ours), (2, false));
        for d in [a, b] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    #[test]
    fn a_hunk_undone_is_as_it_was() {
        let mut rnd = crate::buffer::tests::rng(7);
        for _ in 0..4000 {
            let mut make = || (0..rnd(6)).map(|_| ["a", "b", "", "c"][rnd(4)]).collect::<Vec<_>>().join("\n");
            let (a, b) = (make(), make());
            let hs = hunks(&a, &b);
            // From the last one: those before it keep their places.
            let mut now = b.clone();
            for h in hs.iter().rev() {
                let (r, s) = undo(&a, &now, h);
                now.replace_range(r, &s);
            }
            assert_eq!(now, a, "{b:?} {hs:?}");
        }
    }

    #[test]
    fn small_things() {
        for (s, a, f) in [
            ("https://github.com/django/django", "https://github.com/django/django", "django"),
            (" git clone --depth 1 https://github.com/a/b.git ", "https://github.com/a/b.git", "b"),
            ("https://github.com/a/b/tree/main/src?x=1", "https://github.com/a/b", "b"),
            ("github.com/a/b", "https://github.com/a/b", "b"),
            ("git@example.com:team/site.git", "git@example.com:team/site.git", "site"),
            ("/srv/far.git/", "/srv/far.git/", "far"),
            ("https://github.com/a", "", ""),
            ("--upload-pack=x", "", ""),
            ("/my sites/one", "/my sites/one", "one"),
        ] {
            assert_eq!((address(s).as_str(), folder_name(&address(s)).as_str()), (a, f), "{s}");
        }
        assert_eq!(branch_name(" новая ветка: раз..два/ "), "новая-ветка--раз-два");
        assert!(private("a/.env") && private("db.sqlite3") && !private(".env.example") && !private("env.py"));
        assert_eq!((date(0), date(1_798_243_200), date(951_782_400)), ("01.01.1970".into(), "26.12.2026".into(), "29.02.2000".into()));
        assert!(advice("fatal: could not read Username for 'https://x'").is_some() && advice("?").is_none());
    }
}
