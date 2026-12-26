//! Git in the window: the panel (what's changed, the commit, the history),
//! the branches' menu, the changes' signs by the text, a merge's conflicts.

use std::collections::VecDeque;

use super::*;
use crate::compare::{Asked, Compare, Of};
use crate::git::{self, Commit, Conflict, Doing, File, How, Hunk, No, State, Tick};
use crate::icons::Ic;
use crate::proc::{Job, Step};

/// Commits shown at first, and each time more are asked for.
const DEEP: usize = 30;
/// Files drawn in the list.
const MOST: usize = 400;

/// What's done when it has worked.
#[derive(Clone, Debug, PartialEq)]
enum After {
    Nothing,
    Committed,
    /// The last commit taken apart: its message goes back to the field.
    Undone(String),
    Say(&'static str),
}

struct Op {
    title: &'static str,
    steps: Vec<Step>,
    after: After,
    /// The same by hand, for the terminal.
    by_hand: Option<String>,
    /// It goes to the remote: long, can be stopped.
    far: bool,
}

/// A failure: what git said, and what may be done about it.
struct Wrong {
    said: String,
    by_hand: Option<String>,
    /// The branch that isn't merged: it may be deleted all the same.
    branch: Option<String>,
}

/// The old lines of a change, shown at its sign.
struct Peek {
    doc: u64,
    hunk: usize,
    at: egui::Pos2,
    fresh: bool,
}

type Side = Result<Option<String>, String>;

/// A file's text in the last commit, and what's changed since.
#[derive(Default)]
pub struct Since {
    /// For which commit and name.
    key: (String, String),
    rx: Option<Receiver<Side>>,
    base: Option<String>,
    /// The state of the text that `hunks` and `conflicts` are of.
    rev: u64,
    seen: (u64, Option<Instant>),
    took: Duration,
    pub hunks: Vec<Hunk>,
    pub conflicts: Vec<Conflict>,
}

pub struct Git {
    pub state: Option<Result<Arc<State>, No>>,
    rx: Option<(Instant, Receiver<Result<State, No>>)>,
    /// When it was last looked at, and how long that took.
    looked: Option<Instant>,
    took: Duration,
    soon: bool,
    deep: usize,
    pub message: String,
    amend: bool,
    /// The message put in by itself, not to be taken for the user's.
    given: String,
    job: Option<(Job, After, Option<String>, bool)>,
    queue: VecDeque<Op>,
    wrong: Option<Wrong>,
    /// Ticks clicked and not yet known to git.
    ticks: HashMap<String, bool>,
    /// The commit unfolded, and its files.
    commit: Option<(String, Option<Result<Vec<File>, String>>)>,
    commit_rx: Option<Receiver<Result<Vec<File>, String>>>,
    who: (String, String),
    /// …for this repository only.
    who_here: bool,
    /// By path: for the tree. Folders have what's in them.
    pub colours: HashMap<PathBuf, How>,
    peek: Option<Peek>,
}

impl Default for Git {
    fn default() -> Self {
        Git { state: None, rx: None, looked: None, took: Duration::ZERO, soon: true, deep: DEEP, message: String::new(), amend: false, given: String::new(), job: None, queue: VecDeque::new(), wrong: None, ticks: HashMap::new(), commit: None, commit_rx: None, who: Default::default(), who_here: false, colours: HashMap::new(), peek: None }
    }
}

impl Git {
    /// To be looked at again right away.
    pub fn soon(&mut self) {
        self.soon = true;
    }
    pub fn repo(&self) -> Option<Arc<State>> {
        self.state.as_ref()?.as_ref().ok().cloned()
    }
    pub fn busy(&self) -> bool {
        self.job.is_some() || !self.queue.is_empty()
    }
    #[cfg(test)]
    pub fn settled(&self) -> bool {
        !self.busy() && self.rx.is_none() && !self.soon && self.state.is_some()
    }
    #[cfg(test)]
    pub fn failed(&self) -> Option<&str> {
        self.wrong.as_ref().map(|w| w.said.as_str())
    }
}

/// What's asked for in the panel and the menus.
#[derive(Clone)]
pub enum Do {
    Init,
    Named,
    Tick(Vec<File>, bool),
    Commit { push: bool },
    Fetch,
    Pull,
    Push,
    Remote(String),
    Switch(String),
    AskBranch(Option<String>),
    Branch(String, Option<String>),
    Merge(String),
    Drop(String, bool),
    Stash,
    Unstash(usize),
    Abort,
    GoOn,
    Undo,
    Revert(Commit),
    AskDiscard(Vec<File>),
    Discard(Vec<File>),
    Take(File, bool),
    Ignore(File),
    Open(File),
    Compare(File),
    Show(Commit),
    CompareIn(Commit, File),
    ByHand(String),
}

/// The path from the repository's root, as git has it.
fn inside(root: &Path, p: &Path) -> Option<String> {
    let v: Vec<_> = p.strip_prefix(root).ok()?.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    (!v.is_empty()).then(|| v.join("/"))
}

pub fn colour(h: How) -> Color32 {
    match h {
        How::Changed => look::BLUE,
        How::New => look::GREEN,
        How::Gone => look::GRAY,
        How::Conflict => look::RED,
    }
}

fn letter(h: How) -> (&'static str, &'static str) {
    match h {
        How::Changed => ("M", t("изменён", "modified")),
        How::New => ("A", t("новый", "new")),
        How::Gone => ("D", t("удалён", "deleted")),
        How::Conflict => ("!", t("конфликт: выберите, что оставить", "a conflict: choose what to keep")),
    }
}

impl App {
    /// Each frame: what has come, what to ask next.
    pub(super) fn git_news(&mut self, ctx: &egui::Context) {
        let Some(folder) = self.folder.clone() else { return };
        if let Some((j, ..)) = &mut self.git.job
            && j.poll()
        {
            let (j, after, by_hand, _) = self.git.job.take().unwrap();
            self.git.soon = true;
            if j.done == Some(true) {
                match after {
                    After::Nothing => {}
                    After::Committed => {
                        self.git.message.clear();
                        self.git.given.clear();
                        self.git.amend = false;
                    }
                    After::Undone(m) => self.git.message = m,
                    After::Say(s) => self.say(s),
                }
            } else {
                self.git.queue.clear();
                self.git.ticks.clear();
                let said = j.lines.iter().filter(|l| !l.starts_with("$ ")).cloned().collect::<Vec<_>>().join("\n");
                let branch = said.contains("is not fully merged").then(|| said.split('\'').nth(1).map(String::from)).flatten();
                self.git.wrong = Some(Wrong { said, by_hand, branch });
            }
            // (Files may be others now.)
            self.dirs.clear();
            self.files_rx = Some(files::all(folder.clone(), ctx.clone()));
            self.check_disk();
        }
        if self.git.job.is_none()
            && let Some(op) = self.git.queue.pop_front()
        {
            // (What was being looked at is no longer so.)
            self.git.rx = None;
            self.git.job = Some((Job::start(op.title, op.steps, ctx), op.after, op.by_hand, op.far));
        }
        if let Some((from, rx)) = &self.git.rx
            && let Ok(s) = rx.try_recv()
        {
            (self.git.took, self.git.looked) = (from.elapsed(), Some(Instant::now()));
            self.git.rx = None;
            self.git_took(s.map(Arc::new), ctx);
        }
        let g = &mut self.git;
        let rest = Duration::from_secs(3).max(g.took * 10);
        if g.rx.is_none() && g.job.is_none() && (g.soon || (ctx.input(|i| i.focused) && g.looked.is_none_or(|l| l.elapsed() > rest))) {
            g.soon = false;
            let (tx, rx) = channel();
            let (was, deep, ctx) = (g.repo(), g.deep, ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(git::look(&folder, was.as_deref(), deep));
                ctx.request_repaint();
            });
            g.rx = Some((Instant::now(), rx));
        }
        if let Some(Ok(f)) = g.commit_rx.as_ref().map(|r| r.try_recv()) {
            g.commit_rx = None;
            if let Some(c) = &mut g.commit {
                c.1 = Some(f);
            }
        }
        self.git_since(ctx);
    }

    fn git_took(&mut self, s: Result<Arc<State>, No>, ctx: &egui::Context) {
        self.git.ticks.clear();
        let same = self.git.state.as_ref() == Some(&s);
        if !same {
            self.git.colours.clear();
            if let Ok(s) = &s {
                self.branch = s.branch.clone().or_else(|| Some(s.head.as_ref()?.chars().take(8).collect()));
                for f in &s.files {
                    let (p, h) = (s.root.join(&f.path), f.how());
                    for d in p.ancestors().skip(1).take_while(|d| *d != s.root) {
                        let e = self.git.colours.entry(d.into()).or_insert(How::Changed);
                        *e = if h == How::Conflict { h } else { *e };
                    }
                    self.git.colours.insert(p, h);
                }
                // A merge's own message, unless there's one already.
                if s.doing.is_some() && self.git.message.trim().is_empty() {
                    let m = ["MERGE_MSG", "SQUASH_MSG"].iter().find_map(|n| std::fs::read_to_string(s.dir.join(n)).ok()).unwrap_or_default();
                    self.git.given = m.lines().filter(|l| !l.starts_with('#')).collect::<Vec<_>>().join("\n").trim().into();
                    self.git.message = self.git.given.clone();
                } else if s.doing.is_none() && !self.git.given.is_empty() && self.git.message == self.git.given && !self.git.amend {
                    self.git.message.clear();
                    self.git.given.clear();
                }
            }
            self.git.state = Some(s);
        }
        for i in 0..self.docs.len() {
            self.compare_again(i, ctx);
        }
    }

    /// A comparison with what's in the folder follows it.
    fn compare_again(&mut self, i: usize, ctx: &egui::Context) {
        let Some(p) = self.docs[i].cmp.as_ref().filter(|c| c.of == Of::Now).map(|c| c.root.join(&c.path)) else { return };
        let now = self.docs.iter().find(|d| d.nb.is_none() && d.path.as_ref() == Some(&p)).map(|d| d.b.rope.to_string());
        if let Some(c) = &mut self.docs[i].cmp {
            c.read(now, ctx);
        }
    }

    /// The signs by the text: what's changed since the last commit.
    fn git_since(&mut self, ctx: &egui::Context) {
        let Some(s) = self.git.repo() else {
            for d in &mut self.docs {
                d.since = Since::default();
            }
            return;
        };
        let here = self.docs.get(self.active).map(|d| d.id);
        for d in &mut self.docs {
            let Some(p) = d.path.as_ref().filter(|_| d.nb.is_none()).and_then(|p| inside(&s.root, p)) else { continue };
            let was = s.files.iter().find(|f| f.path == p).and_then(|f| f.was.clone()).unwrap_or(p);
            let key = (s.head.clone().unwrap_or_default(), was);
            let x = &mut d.since;
            if x.key != key {
                x.key = key.clone();
                let (tx, rx) = channel();
                let (root, ctx) = (s.root.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let _ = tx.send(if key.0.is_empty() { Ok(None) } else { git::text(&root, &key.0, &key.1) });
                    ctx.request_repaint();
                });
                x.rx = Some(rx);
            }
            if let Some(Ok(b)) = x.rx.as_ref().map(|r| r.try_recv()) {
                x.rx = None;
                x.base = b.ok().flatten();
                x.rev = 0;
            }
            if x.rx.is_some() || x.rev == d.b.rev || Some(d.id) != here {
                continue;
            }
            // (While typing it waits for a pause: longer, where it's long.)
            if x.seen.0 != d.b.rev {
                x.seen = (d.b.rev, Some(Instant::now()));
            }
            let rest = Duration::from_millis(120).max(x.took * 5);
            if x.rev != 0 && x.seen.1.is_some_and(|w| w.elapsed() < rest) {
                ctx.request_repaint_after(rest);
                continue;
            }
            let from = Instant::now();
            let now = d.b.rope.to_string();
            x.hunks = x.base.as_ref().map(|b| git::hunks(b, &now)).unwrap_or_default();
            x.conflicts = git::conflicts(&now);
            (x.rev, x.took) = (d.b.rev, from.elapsed());
        }
    }

    /// The marks are of the text as it is now.
    fn since_now(&self) -> Option<&Since> {
        self.docs.get(self.active).filter(|d| d.nb.is_none() && d.cmp.is_none() && d.since.rev == d.b.rev).map(|d| &d.since)
    }

    pub(super) fn text_tints(&self) -> Vec<(std::ops::Range<usize>, Color32)> {
        let Some(x) = self.docs.get(self.active).map(|d| &d.since) else { return Vec::new() };
        let (up, low, line) = (look::BLUE.gamma_multiply(0.16), look::GREEN.gamma_multiply(0.16), look::ORANGE.gamma_multiply(0.22));
        let one = |c: &Conflict| {
            let mut v = vec![(c.from..c.from + 1, line), (c.from + 1..c.base.unwrap_or(c.mid), up), (c.mid..c.mid + 1, line), (c.mid + 1..c.to, low), (c.to..c.to + 1, line)];
            v.extend(c.base.map(|b| (b..c.mid, look::GRAY.gamma_multiply(0.14))));
            v
        };
        x.conflicts.iter().flat_map(one).collect()
    }

    /// To the next change of the text, or the one before.
    pub(super) fn go_change(&mut self, back: bool) {
        let Some(d) = self.docs.get_mut(self.active) else { return };
        if let Some(c) = &mut d.cmp {
            c.turn(back);
            return;
        }
        let here = d.b.line_of(d.b.caret().head);
        let v: Vec<usize> = if d.nb.is_some() { Vec::new() } else { d.since.hunks.iter().map(|h| h.new.start.min(d.b.lines() - 1)).collect() };
        let to = if back { v.iter().rev().find(|l| **l < here).or(v.last()) } else { v.iter().find(|l| **l > here).or(v.first()) };
        match to {
            Some(&l) => d.with_text(true, |e| e.b.set_caret(Caret::at(e.b.line_indent(l)))),
            None => self.say(t("С последнего коммита ничего не изменено", "Nothing's changed since the last commit")),
        }
        self.refocus = true;
    }

    /// The comparison's tab: one for a workspace, for whatever is clicked.
    fn compare(&mut self, root: PathBuf, path: String, was: Option<String>, of: Of, ctx: &egui::Context) {
        let c = Compare::new(root, path, was, of);
        let here = self.here();
        let at = self.docs.iter().position(|d| d.space == here && d.cmp.is_some());
        match at {
            Some(i) => {
                let same = self.docs[i].cmp.as_ref().is_some_and(|x| (&x.root, &x.path, &x.of) == (&c.root, &c.path, &c.of));
                if !same {
                    self.docs[i].cmp = Some(Box::new(c));
                }
                self.show_doc(i);
            }
            None => {
                self.blank();
                self.docs[self.active].cmp = Some(Box::new(c));
            }
        }
        let i = self.active;
        self.compare_again(i, ctx);
        if let Some(c) = self.docs[i].cmp.as_mut().filter(|c| c.of != Of::Now) {
            c.read(None, ctx);
        }
    }

    /// The open file next to what the last commit has.
    pub(super) fn compare_file(&mut self, ctx: &egui::Context) {
        let Some((s, p)) = self.git.repo().and_then(|s| Some((s.clone(), inside(&s.root, self.docs.get(self.active)?.path.as_ref()?)?))) else {
            self.say(t("Файл не в репозитории", "The file isn't in a repository"));
            return;
        };
        let was = s.files.iter().find(|f| f.path == p).and_then(|f| f.was.clone());
        self.compare(s.root.clone(), p, was, Of::Now, ctx);
    }

    /// Whether the file differs from the last commit's.
    pub(super) fn differs(&self, p: &Path) -> bool {
        self.git.colours.get(p).is_some_and(|h| *h != How::New)
    }

    pub(super) fn compare_ui(&mut self, ui: &mut Ui) {
        let (s, size) = (self.scheme(), self.settings.font);
        let Some(c) = self.docs.get_mut(self.active).and_then(|d| d.cmp.as_mut()) else { return };
        let asked = c.show(ui, s, size);
        let p = c.root.join(&c.path);
        if let Some(Asked::Open(l)) = asked {
            self.open_at(&p, l, 0, 0);
        }
    }

    fn ops(&mut self, op: Op) {
        self.git.wrong = None;
        self.git.queue.push_back(op);
    }

    fn op(&mut self, title: &'static str, steps: Vec<Step>, after: After) {
        self.ops(Op { title, steps, after, by_hand: None, far: false });
    }

    /// The project's open files, saved: git sees only the disk. Which they
    /// were; None: something is to be answered first.
    pub(super) fn git_saved(&mut self, root: &Path, ctx: &egui::Context) -> Option<Vec<String>> {
        let all: Vec<(u64, String)> = self.docs.iter().filter(|d| d.dirty()).filter_map(|d| Some((d.id, inside(root, d.path.as_ref()?)?))).collect();
        for (id, _) in &all {
            if !self.save(*id, false, ctx) {
                return None;
            }
        }
        Some(all.into_iter().map(|x| x.1).collect())
    }

    pub(super) fn git_do(&mut self, what: Do, ctx: &egui::Context) {
        if let Do::Init = what {
            let Some(f) = self.folder.clone() else { return };
            let make = f.clone();
            let ignore = Step::make("gitignore", move || {
                let p = make.join(".gitignore");
                if p.exists() { Ok(()) } else { std::fs::write(p, git::IGNORE).map_err(|e| e.to_string()) }
            });
            // (The first branch's name: the user's own choice, if there's one.)
            let first: &[&str] = if git::run(&f, &["config", "init.defaultBranch"]).is_ok() { &["init", "-q"] } else { &["init", "-q", "-b", "main"] };
            self.op(t("Создаю репозиторий", "Creating the repository"), vec![git::step("init", &f, first), ignore], After::Nothing);
            return;
        }
        let Some(s) = self.git.repo() else { return };
        let root = s.root.clone();
        match what {
            Do::Init => {}
            Do::Named => {
                let (n, e) = (self.git.who.0.trim().to_string(), self.git.who.1.trim().to_string());
                let at = if self.git.who_here { "--local" } else { "--global" };
                self.op(t("Запоминаю имя", "Keeping the name"), vec![git::step("name", &root, &["config", at, "user.name", &n]), git::step("email", &root, &["config", at, "user.email", &e])], After::Nothing);
            }
            Do::Tick(files, on) => {
                for f in &files {
                    self.git.ticks.insert(f.path.clone(), on);
                }
                let step = if on { git::add(&root, files.into_iter().map(|f| f.path).collect()) } else { git::unadd(&root, &files) };
                self.op(t("Отмечаю", "Ticking"), vec![step], After::Nothing);
            }
            Do::Commit { push } => {
                let m = self.git.message.trim().to_string();
                let clash = s.files.iter().any(|f| f.conflict);
                if m.is_empty() || clash || self.git.busy() {
                    return;
                }
                let Some(saved) = self.git_saved(&root, ctx) else { return };
                let ticked: Vec<&File> = s.files.iter().filter(|f| f.tick() != Tick::No).collect();
                let mut steps = Vec::new();
                if ticked.is_empty() && !self.git.amend && s.doing.is_none() {
                    // Nothing's chosen: everything.
                    let mut all: Vec<String> = s.files.iter().map(|f| f.path.clone()).collect();
                    all.extend(saved.into_iter().filter(|p| !s.files.iter().any(|f| f.path == *p)));
                    steps.push(git::add(&root, all));
                } else {
                    // (A ticked file, saved just now: as it's seen here.)
                    steps.push(git::add(&root, saved.into_iter().filter(|p| ticked.iter().any(|f| f.path == *p && f.tick() == Tick::Yes)).collect()));
                }
                let mut args = vec!["commit", "-q", "-m", &m];
                if self.git.amend {
                    args.push("--amend");
                }
                steps.push(git::step("commit", &root, &args));
                self.op(t("Коммичу", "Committing"), steps, After::Committed);
                if push {
                    self.git_push(&s, ctx);
                }
            }
            Do::Fetch => {
                let steps = vec![git::far("fetch", &root, &["fetch", "--all"])];
                self.ops(Op { title: t("Узнаю новости с сервера", "Asking the server for news"), steps, after: After::Nothing, by_hand: Some("git fetch".into()), far: true });
            }
            Do::Pull => {
                if self.git_saved(&root, ctx).is_none() {
                    return;
                }
                let mut args = vec!["pull", "--no-edit"];
                if !s.pull_set {
                    args.push("--no-rebase");
                }
                self.ops(Op { title: t("Получаю", "Pulling"), steps: vec![git::far("pull", &root, &args)], after: After::Say(t("Получено", "Pulled")), by_hand: Some(format!("git {}", args.join(" "))), far: true });
            }
            Do::Push => self.git_push(&s, ctx),
            Do::Remote(url) => {
                self.op(t("Запоминаю адрес", "Keeping the address"), vec![git::step("remote", &root, &["remote", "add", "origin", &url])], After::Nothing);
                let args = ["push", "-u", "origin", "HEAD"];
                self.ops(Op { title: t("Отправляю", "Pushing"), steps: vec![git::far("push", &root, &args)], after: After::Say(t("Отправлено", "Pushed")), by_hand: Some(format!("git {}", args.join(" "))), far: true });
            }
            Do::Switch(b) => {
                if self.git_saved(&root, ctx).is_none() {
                    return;
                }
                // (A remote's branch: the one here that follows it.)
                let own = if s.branches.contains(&b) { None } else { b.split_once('/').map(|x| x.1.to_string()) };
                let step = match own {
                    Some(o) if !s.branches.contains(&o) => git::step("switch", &root, &["switch", "-q", "--track", &b]),
                    Some(o) => git::step("switch", &root, &["switch", "-q", &o]),
                    None => git::step("switch", &root, &["switch", "-q", &b]),
                };
                self.op(t("Перехожу на ветку", "Switching the branch"), vec![step], After::Nothing);
            }
            Do::AskBranch(from) => self.ask = Some(Ask::Branch { from, text: String::new(), fresh: true }),
            Do::Branch(name, from) => {
                let name = git::branch_name(&name);
                if name.is_empty() {
                    return;
                }
                let mut args = vec!["switch", "-q", "-c", &name];
                if let Some(f) = &from {
                    if self.git_saved(&root, ctx).is_none() {
                        return;
                    }
                    args.push(f);
                }
                self.op(t("Создаю ветку", "Creating the branch"), vec![git::step("switch", &root, &args)], After::Nothing);
            }
            Do::Merge(b) => {
                if self.git_saved(&root, ctx).is_none() {
                    return;
                }
                self.op(t("Вливаю ветку", "Merging the branch"), vec![git::step("merge", &root, &["merge", "--no-edit", &b])], After::Say(t("Ветка влита", "The branch is merged")));
            }
            Do::Drop(b, force) => self.op(t("Удаляю ветку", "Deleting the branch"), vec![git::step("branch", &root, &["branch", "-q", if force { "-D" } else { "-d" }, &b])], After::Nothing),
            Do::Stash => {
                if self.git_saved(&root, ctx).is_none() {
                    return;
                }
                self.op(t("Откладываю", "Putting aside"), vec![git::step("stash", &root, &["stash", "push", "-q", "--include-untracked"])], After::Say(t("Изменения отложены; вернуть их можно там же", "The changes are put aside; they're brought back from the same menu")));
            }
            Do::Unstash(n) => {
                if self.git_saved(&root, ctx).is_none() {
                    return;
                }
                self.op(t("Возвращаю отложенное", "Bringing back"), vec![git::step("stash", &root, &["stash", "pop", "-q", &format!("stash@{{{n}}}")])], After::Nothing);
            }
            Do::Abort => {
                let what = match s.doing {
                    Some(Doing::Rebase) => "rebase",
                    Some(Doing::Pick) => "cherry-pick",
                    Some(Doing::Revert) => "revert",
                    _ => "merge",
                };
                self.op(t("Прерываю", "Aborting"), vec![git::step(what, &root, &[what, "--abort"])], After::Nothing);
            }
            Do::GoOn => {
                if self.git_saved(&root, ctx).is_none() {
                    return;
                }
                self.op(t("Продолжаю", "Going on"), vec![git::step("rebase", &root, &["rebase", "--continue"])], After::Nothing);
            }
            Do::Undo => {
                if let Some(c) = s.log.first().filter(|c| !c.parents.is_empty()) {
                    self.op(t("Отменяю коммит", "Undoing the commit"), vec![git::step("reset", &root, &["reset", "-q", "--soft", &c.parents[0]])], After::Undone(c.message.clone()));
                }
            }
            Do::Revert(c) => {
                if self.git_saved(&root, ctx).is_none() {
                    return;
                }
                let mut args = vec!["revert", "--no-edit"];
                if c.parents.len() > 1 {
                    args.extend(["-m", "1"]);
                }
                args.push(&c.id);
                self.op(t("Делаю обратный коммит", "Reverting the commit"), vec![git::step("revert", &root, &args)], After::Nothing);
            }
            Do::AskDiscard(f) => self.ask = Some(Ask::Discard(f)),
            Do::Discard(files) => {
                // (What's typed and not saved would come back over it.)
                if self.git_saved(&root, ctx).is_some() {
                    self.op(t("Возвращаю как было", "Restoring"), vec![git::discard(&root, files)], After::Nothing);
                }
            }
            Do::Take(f, ours) => self.op(t("Беру версию", "Taking the version"), vec![git::step("checkout", &root, &["checkout", "-q", if ours { "--ours" } else { "--theirs" }, "--", &f.path]), git::add(&root, vec![f.path])], After::Nothing),
            Do::Ignore(f) => {
                match git::ignore(&root, &f.path) {
                    Ok(()) => self.git.soon = true,
                    Err(e) => self.say(e),
                }
                self.dirs.clear();
                self.check_disk();
            }
            Do::Open(f) => _ = self.open(&root.join(&f.path)),
            Do::Compare(f) => self.compare(root, f.path, f.was, Of::Now, ctx),
            Do::Show(c) => {
                if self.git.commit.as_ref().is_some_and(|x| x.0 == c.id) {
                    self.git.commit = None;
                    return;
                }
                let (tx, rx) = channel();
                self.git.commit = Some((c.id.clone(), None));
                self.git.commit_rx = Some(rx);
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(git::files_of(&root, &c));
                    ctx.request_repaint();
                });
            }
            Do::CompareIn(c, f) => {
                let title = c.title().to_string();
                self.compare(root, f.path, f.was, Of::Commit { id: c.id, parent: c.parents.first().cloned(), title }, ctx);
            }
            Do::ByHand(line) => {
                self.git.wrong = None;
                self.type_in_terminal(&line, ctx);
            }
        }
    }

    fn git_push(&mut self, s: &State, _ctx: &egui::Context) {
        if s.remotes.is_empty() {
            self.ask = Some(Ask::Remote { url: String::new(), fresh: true });
            return;
        }
        let to = if s.remotes.iter().any(|r| r == "origin") { "origin".to_string() } else { s.remotes[0].clone() };
        let args = if s.upstream.is_some() { vec!["push"] } else { vec!["push", "-u", &to, "HEAD"] };
        self.ops(Op { title: t("Отправляю", "Pushing"), steps: vec![git::far("push", &s.root, &args)], after: After::Say(t("Отправлено", "Pushed")), by_hand: Some(format!("git {}", args.join(" "))), far: true });
    }

    /// The branches: to go to, to merge, to delete.
    pub(super) fn branches_menu(&self, ui: &mut Ui) -> Option<Do> {
        let s = self.git.repo()?;
        let mut out = None;
        ui.set_min_width(230.0);
        if ui.button(t("Новая ветка…", "New branch…")).clicked() {
            out = Some(Do::AskBranch(None));
        }
        ui.separator();
        egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
            for b in &s.branches {
                if s.branch.as_ref() == Some(b) {
                    ui.add_enabled(false, egui::Button::new(RichText::new(format!("✔ {b}")).strong()));
                    continue;
                }
                ui.menu_button(b, |ui| {
                    if ui.button(t("Перейти", "Switch to it")).clicked() {
                        out = Some(Do::Switch(b.clone()));
                    }
                    if let Some(now) = &s.branch
                        && ui.button(format!("{} «{now}»", t("Влить в", "Merge into"))).clicked()
                    {
                        out = Some(Do::Merge(b.clone()));
                    }
                    if ui.button(t("Удалить", "Delete")).clicked() {
                        out = Some(Do::Drop(b.clone(), false));
                    }
                });
            }
            // The remotes' that aren't here.
            let far: Vec<&String> = s.far.iter().filter(|f| f.split_once('/').is_none_or(|(_, n)| !s.branches.iter().any(|b| b == n))).collect();
            if !far.is_empty() {
                ui.separator();
                ui.weak(t("На сервере", "On the server"));
                for b in far {
                    if ui.button(b).clicked() {
                        out = Some(Do::Switch(b.clone()));
                    }
                }
            }
        });
        out
    }

    /// In the status line: the branch, a click opens its menu.
    pub(super) fn git_light(&mut self, ui: &mut Ui) {
        let Some(b) = self.branch.clone() else { return };
        let mut text = b;
        if let Some(s) = self.git.repo() {
            for (n, sign) in [(s.ahead, "↑"), (s.behind, "↓")] {
                if n > 0 {
                    text += &format!(" {sign}{n}");
                }
            }
        }
        let v = ui.visuals().weak_text_color();
        let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
        crate::icons::paint(ui, r, Ic::Branch, 13.0, v);
        ui.add_space(-4.0);
        let r = ui.add(egui::Label::new(RichText::new(text).weak()).selectable(false).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t("Ветки git", "Git's branches"));
        let mut what = None;
        egui::Popup::menu(&r).show(|ui| what = self.branches_menu(ui));
        if let Some(w) = what {
            let ctx = ui.ctx().clone();
            self.git_do(w, &ctx);
        }
        ui.separator();
    }

    pub(super) fn git_ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let mut act: Option<Do> = None;
        let state = match &self.git.state {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.weak(t("Смотрю…", "Looking…"));
                });
                return;
            }
            Some(Err(No::Git)) => {
                ui.label(t("Git не найден.", "Git isn't found."));
                let how = if cfg!(windows) { "winget install Git.Git" } else if cfg!(target_os = "macos") { "xcode-select --install" } else { "" };
                if how.is_empty() {
                    ui.weak(t("Установите пакет git: он есть в любом дистрибутиве.", "Install the package git: every distribution has it."));
                } else {
                    ui.weak(t("Установите его командой:", "Install it by the command:"));
                    ui.horizontal(|ui| {
                        ui.monospace(how);
                        if look::icon(ui, Ic::Copy, false, t("Скопировать", "Copy")).clicked() {
                            ctx.copy_text(how.into());
                        }
                    });
                }
                if ui.button(t("Проверить ещё раз", "Check again")).clicked() {
                    self.git.soon = true;
                }
                return;
            }
            Some(Err(No::Repo)) => {
                ui.label(t("В этой папке нет репозитория git.", "The folder has no git repository."));
                ui.weak(t("С ним видно, что изменено, и можно вернуться к любому сохранённому состоянию.", "With one you see what has changed and can go back to any state kept."));
                ui.add_space(4.0);
                if ui.add_enabled(!self.git.busy(), look::tinted(Ic::Branch, Some(t("Создать репозиторий", "Create a repository")), look::GREEN)).clicked() {
                    act = Some(Do::Init);
                }
                if ui.button(t("Клонировать другой…", "Clone another one…")).clicked() {
                    self.open_clone();
                }
                self.git_wrong(ui, &mut act);
                if let Some(a) = act {
                    self.git_do(a, &ctx);
                }
                return;
            }
            Some(Err(No::Other(e))) => {
                if let Some(a) = git::advice(e) {
                    ui.label(a);
                }
                ui.add(egui::Label::new(RichText::new(e).monospace().weak()).wrap());
                return;
            }
            Some(Ok(s)) => s.clone(),
        };
        let s = &*state;
        self.git_head(ui, s, &mut act);
        if self.folder.as_ref() != Some(&s.root) {
            ui.add(egui::Label::new(RichText::new(s.root.to_string_lossy()).weak().small()).truncate()).on_hover_text(t("Репозиторий больше открытой папки", "The repository is bigger than the open folder"));
        }
        self.git_wrong(ui, &mut act);
        if let Some(d) = s.doing {
            let (name, hint) = match d {
                Doing::Merge => (t("Идёт слияние", "A merge is going on"), t("Разберите конфликты, отметьте файлы и закоммитьте.", "Settle the conflicts, tick the files and commit.")),
                Doing::Rebase => (t("Идёт перенос коммитов (rebase)", "A rebase is going on"), t("Разберите конфликты, отметьте файлы и продолжайте.", "Settle the conflicts, tick the files and go on.")),
                Doing::Pick => (t("Идёт перенос коммита", "A cherry-pick is going on"), t("Разберите конфликты, отметьте файлы и закоммитьте.", "Settle the conflicts, tick the files and commit.")),
                Doing::Revert => (t("Идёт отмена коммита", "A revert is going on"), t("Разберите конфликты, отметьте файлы и закоммитьте.", "Settle the conflicts, tick the files and commit.")),
            };
            self.boxed(ui, look::ORANGE, |ui| {
                ui.strong(name);
                ui.label(hint);
                ui.horizontal(|ui| {
                    if d == Doing::Rebase && ui.add_enabled(!s.files.iter().any(|f| f.conflict), egui::Button::new(t("Продолжить", "Go on"))).clicked() {
                        act = Some(Do::GoOn);
                    }
                    if ui.button(t("Прервать", "Abort")).on_hover_text(t("Всё станет как до него", "Everything becomes as before it")).clicked() {
                        act = Some(Do::Abort);
                    }
                });
            });
        }
        if s.named { self.git_commit(ui, s, &mut act) } else { self.git_who(ui, &mut act) }
        ui.add_space(4.0);
        egui::ScrollArea::vertical().id_salt("git").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            self.git_files(ui, s, &mut act);
            ui.add_space(8.0);
            self.git_log(ui, s, &mut act);
        });
        if let Some(a) = act {
            self.git_do(a, &ctx);
        }
    }

    pub(super) fn boxed(&self, ui: &mut Ui, col: Color32, f: impl FnOnce(&mut Ui)) {
        ui.add_space(3.0);
        egui::Frame::new().fill(col.gamma_multiply(0.12)).stroke(Stroke::new(1.0, col.gamma_multiply(0.5))).corner_radius(look::RADIUS).inner_margin(6.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            f(ui);
        });
        ui.add_space(3.0);
    }

    fn git_wrong(&mut self, ui: &mut Ui, act: &mut Option<Do>) {
        let Some(w) = &self.git.wrong else { return };
        let mut close = false;
        self.boxed(ui, look::RED, |ui| {
            let advice = git::advice(&w.said);
            if let Some(a) = advice {
                ui.label(a);
            }
            let raw = |ui: &mut Ui| {
                egui::ScrollArea::vertical().id_salt("said").max_height(140.0).auto_shrink([false, true]).show(ui, |ui| ui.add(egui::Label::new(RichText::new(&w.said).monospace().size(11.5)).wrap()));
            };
            if advice.is_some() {
                egui::CollapsingHeader::new(t("Что ответил git", "What git said")).id_salt("raw").show(ui, raw);
            } else {
                raw(ui);
            }
            ui.horizontal_wrapped(|ui| {
                if let Some(h) = w.by_hand.as_ref().filter(|_| git::wants_terminal(&w.said))
                    && ui.button(t("Выполнить в терминале", "Do it in the terminal")).on_hover_text(h).clicked()
                {
                    *act = Some(Do::ByHand(h.clone()));
                }
                if let Some(b) = &w.branch
                    && ui.button(t("Удалить всё равно", "Delete it all the same")).clicked()
                {
                    *act = Some(Do::Drop(b.clone(), true));
                }
                close = ui.button(t("Понятно", "Got it")).clicked();
            });
        });
        if close {
            self.git.wrong = None;
        }
    }

    /// The branch, and to and from the server.
    fn git_head(&mut self, ui: &mut Ui, s: &State, act: &mut Option<Do>) {
        let busy = self.git.job.as_ref().filter(|j| j.3).map(|j| j.0.title.clone());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let name = s.branch.clone().unwrap_or_else(|| s.head.as_deref().unwrap_or("").chars().take(8).collect());
            let room = ui.available_width() - 138.0;
            let g = look::elided(ui, &name, FontId::proportional(13.5), ui.visuals().strong_text_color(), room.max(40.0));
            let r = ui.add(egui::Button::image_and_text(crate::icons::image(Ic::Branch, 14.0, look::ORANGE), g)).on_hover_text(match &s.upstream {
                Some(u) => format!("{name} → {u}"),
                None => name.clone(),
            });
            egui::Popup::menu(&r).show(|ui| {
                if let Some(d) = self.branches_menu(ui) {
                    *act = Some(d);
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 1.0;
                let r = look::icon(ui, Ic::More, false, t("Ещё", "More"));
                egui::Popup::menu(&r).show(|ui| {
                    ui.set_min_width(240.0);
                    if ui.add_enabled(!s.files.is_empty() && s.head.is_some(), egui::Button::new(t("Отложить изменения", "Put the changes aside"))).on_hover_text(t("git stash: файлы станут как в последнем коммите, а изменения подождут", "git stash: the files become as in the last commit, the changes wait")).clicked() {
                        *act = Some(Do::Stash);
                    }
                    match s.stashes.len() {
                        0 => _ = ui.add_enabled(false, egui::Button::new(t("Вернуть отложенное", "Bring back what's aside"))),
                        1 => {
                            if ui.button(t("Вернуть отложенное", "Bring back what's aside")).on_hover_text(&s.stashes[0]).clicked() {
                                *act = Some(Do::Unstash(0));
                            }
                        }
                        n => {
                            ui.menu_button(format!("{} ({n})", t("Вернуть отложенное", "Bring back what's aside")), |ui| {
                                for (i, x) in s.stashes.iter().enumerate() {
                                    if ui.button(x).clicked() {
                                        *act = Some(Do::Unstash(i));
                                    }
                                }
                            });
                        }
                    }
                    ui.separator();
                    let last = s.log.first().filter(|c| !c.parents.is_empty() && s.doing.is_none());
                    let can = last.is_some_and(|c| c.ours || s.remotes.is_empty());
                    let r = ui.add_enabled(can, egui::Button::new(t("Отменить последний коммит", "Undo the last commit")));
                    if r.on_hover_text(t("Изменения из него останутся в файлах", "Its changes stay in the files")).on_disabled_hover_text(t("Его нет или он уже на сервере: сделайте обратный коммит через историю", "There's none, or the server has it already: revert it from the history")).clicked() {
                        *act = Some(Do::Undo);
                    }
                    if ui.add_enabled(!s.files.is_empty(), egui::Button::new(t("Вернуть все файлы как было…", "Restore all the files…"))).clicked() {
                        *act = Some(Do::AskDiscard(s.files.clone()));
                    }
                });
                if busy.is_some() {
                    if look::icon(ui, Ic::Stop, false, t("Прервать", "Stop")).clicked()
                        && let Some(j) = &self.git.job
                    {
                        j.0.stop();
                    }
                    ui.add(egui::Spinner::new().size(15.0));
                    return;
                }
                let one = |ui: &mut Ui, ic: Ic, n: usize, tip: &str, on: bool| {
                    let r = ui.add_enabled_ui(on, |ui| look::icon(ui, ic, false, tip)).inner;
                    if n > 0 {
                        let at = pos2(r.rect.right() - 5.0, r.rect.top() + 6.0);
                        ui.painter().circle_filled(at, 6.5, look::ORANGE);
                        ui.painter().text(at, Align2::CENTER_CENTER, n.min(99), FontId::proportional(9.5), Color32::WHITE);
                    }
                    r.clicked()
                };
                let new = if s.upstream.is_none() && !s.remotes.is_empty() { s.log.iter().filter(|c| c.ours).count() } else { s.ahead };
                if one(ui, Ic::Push, new, t("Отправить коммиты на сервер (push)", "Push the commits to the server"), s.head.is_some() && s.branch.is_some()) {
                    *act = Some(Do::Push);
                }
                if one(ui, Ic::Pull, s.behind, t("Получить коммиты с сервера (pull)", "Pull commits from the server"), s.upstream.is_some()) {
                    *act = Some(Do::Pull);
                }
                if one(ui, Ic::Refresh, 0, t("Узнать, что нового на сервере (fetch)", "See what's new on the server (fetch)"), !s.remotes.is_empty()) {
                    *act = Some(Do::Fetch);
                }
            });
        });
        if let Some(b) = busy {
            ui.weak(b);
        }
    }

    /// Git doesn't know whose commits they'd be.
    fn git_who(&mut self, ui: &mut Ui, act: &mut Option<Do>) {
        ui.add_space(4.0);
        ui.label(t("Как подписывать коммиты? Имя и почта будут видны всем, у кого есть репозиторий.", "How to sign the commits? The name and the address are seen by all who have the repository."));
        let (n, e) = &mut self.git.who;
        ui.add(egui::TextEdit::singleline(n).hint_text(t("Имя", "Name")).desired_width(f32::INFINITY));
        ui.add(egui::TextEdit::singleline(e).hint_text(t("Почта", "E-mail")).desired_width(f32::INFINITY));
        let ok = !n.trim().is_empty() && e.contains('@');
        ui.add(egui::Label::new(RichText::new(t("Не хотите показывать почту? У GitHub есть скрытый адрес: Settings → Emails.", "Rather not show your address? GitHub has a hidden one: Settings → Emails.")).weak().small()).wrap());
        ui.checkbox(&mut self.git.who_here, t("Только для этого проекта", "For this project only"));
        let ok = ok && !self.git.busy();
        if ui.add_enabled(ok, egui::Button::new(t("Запомнить", "Keep"))).on_hover_text("git config user.name, user.email").clicked() {
            *act = Some(Do::Named);
        }
    }

    fn git_commit(&mut self, ui: &mut Ui, s: &State, act: &mut Option<Do>) {
        ui.add_space(4.0);
        let id = Id::new("commit message");
        let go = ui.memory(|m| m.has_focus(id)) && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
        ui.add(egui::TextEdit::multiline(&mut self.git.message).id(id).hint_text(crate::os::keys(t("Что сделано (Ctrl+Enter — коммит)", "What's done (Ctrl+Enter commits)"))).desired_rows(3).desired_width(f32::INFINITY));
        let ticked = s.files.iter().filter(|f| self.ticked(f) != Tick::No).count();
        let clash = s.files.iter().filter(|f| f.conflict).count();
        let has = ticked > 0 || !s.files.is_empty() || self.git.amend || s.doing.is_some();
        let text = match (ticked, s.files.len()) {
            _ if self.git.amend => t("Исправить коммит", "Amend the commit").to_string(),
            (0, n) if n > 0 && s.doing.is_none() => format!("{} ({n})", t("Закоммитить всё", "Commit everything")),
            (0, _) => t("Закоммитить", "Commit").into(),
            (n, _) => format!("{} ({n})", t("Закоммитить", "Commit")),
        };
        let ready = has && clash == 0 && s.doing != Some(Doing::Rebase) && !self.git.message.trim().is_empty() && !self.git.busy();
        let why = if clash > 0 { t("Сначала разберите конфликты", "Settle the conflicts first") } else if !has { t("Ничего не изменено", "Nothing's changed") } else { t("Напишите, что сделано", "Write what's done") };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let wide = ui.available_width() - 32.0;
            let b = egui::Button::new(RichText::new(text)).fill(look::GREEN.gamma_multiply(0.22)).stroke(Stroke::new(1.0, look::GREEN.gamma_multiply(0.6))).min_size(vec2(wide, 26.0));
            let r = ui.add_enabled(ready, b).on_disabled_hover_text(why);
            if r.clicked() || (go && ready) {
                *act = Some(Do::Commit { push: false });
            }
            let r = look::icon(ui, Ic::Down, self.git.amend, t("Другие способы", "Other ways"));
            egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClick).show(|ui| {
                ui.set_min_width(230.0);
                if ui.add_enabled(ready && s.branch.is_some(), egui::Button::new(t("Закоммитить и отправить", "Commit and push"))).clicked() {
                    *act = Some(Do::Commit { push: true });
                }
                let mut on = self.git.amend;
                let pushed = s.log.first().is_some_and(|c| !c.ours) && !s.remotes.is_empty();
                if ui.add_enabled(s.head.is_some() && s.doing.is_none(), egui::Checkbox::new(&mut on, t("Исправить последний коммит", "Amend the last commit"))).on_hover_text(t("Добавить к нему отмеченное и заменить его сообщение", "Add what's ticked to it and replace its message")).changed() {
                    self.git.amend = on;
                    let last = s.log.first().map(|c| c.message.clone()).unwrap_or_default();
                    if on && self.git.message.trim().is_empty() {
                        self.git.given = last.clone();
                        self.git.message = last;
                    } else if !on && self.git.message == self.git.given {
                        self.git.message.clear();
                    }
                }
                if pushed && on {
                    ui.colored_label(look::ORANGE, t("Он уже на сервере: отправить исправленный просто так не выйдет.", "The server has it already: the amended one can't be simply pushed."));
                }
            });
        });
        // Passwords and data on their way to others.
        let risky: Vec<&str> = s.files.iter().filter(|f| f.new() && git::private(&f.path) && (ticked == 0 || self.ticked(f) != Tick::No)).map(|f| f.path.as_str()).take(3).collect();
        if !risky.is_empty() {
            ui.add(egui::Label::new(RichText::new(format!("{}: {}", t("Осторожно, в коммит попадут пароли или данные", "Careful, passwords or data would be committed"), risky.join(", "))).color(look::ORANGE)).wrap());
        }
    }

    fn ticked(&self, f: &File) -> Tick {
        match self.git.ticks.get(&f.path) {
            Some(true) => Tick::Yes,
            Some(false) => Tick::No,
            None => f.tick(),
        }
    }

    fn section(ui: &mut Ui, id: &str, name: &str, n: Option<usize>) -> bool {
        let id = Id::new(("git section", id));
        let shut = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
        look::chevron(ui.painter(), pos2(r.left() + 8.0, r.center().y), 8.0, if shut { 0.0 } else { 1.0 }, ui.visuals().weak_text_color());
        let text = n.map_or(name.to_string(), |n| format!("{name}  {n}"));
        ui.painter().text(pos2(r.left() + 20.0, r.center().y), Align2::LEFT_CENTER, text, FontId::proportional(13.0), ui.visuals().strong_text_color());
        if resp.clicked() {
            ui.data_mut(|d| d.insert_temp(id, !shut));
        }
        !shut
    }

    fn git_files(&mut self, ui: &mut Ui, s: &State, act: &mut Option<Do>) {
        let top = ui.cursor().min;
        let open = Self::section(ui, "files", t("Изменения", "Changes"), Some(s.files.len()));
        let free: Vec<File> = s.files.iter().filter(|f| !f.conflict).cloned().collect();
        if !free.is_empty() {
            // All of them at once.
            let n = free.iter().filter(|f| self.ticked(f) == Tick::Yes).count();
            let some = free.iter().any(|f| self.ticked(f) != Tick::No);
            let on = if n == free.len() { Some(true) } else { (!some).then_some(false) };
            let r = Rect::from_center_size(pos2(ui.max_rect().right() - 12.0, top.y + 12.0), vec2(20.0, 22.0));
            let name = t("Отметить всё", "Tick everything");
            if look::tick(ui, r, Id::new("tick all"), on, name).on_hover_text(name).clicked() {
                *act = Some(Do::Tick(free, on != Some(true)));
            }
        }
        if !open {
            return;
        }
        if s.files.is_empty() {
            ui.weak(t("   Всё закоммичено.", "   Everything's committed."));
        }
        for f in s.files.iter().take(MOST) {
            let mut on = self.ticked(f);
            let was = on;
            let (r, _) = self.file_row(ui, f, Some(&mut on), s.head.is_some());
            if on != was {
                *act = Some(Do::Tick(vec![f.clone()], on == Tick::Yes));
            }
            if let Some(d) = r {
                *act = Some(d);
            }
        }
        if s.files.len() > MOST {
            ui.weak(format!("   … {} {}", t("и ещё", "and"), s.files.len() - MOST));
        }
    }

    /// A changed file; `tick`: whether it goes to the commit, if that's asked.
    /// The second: the row itself was clicked.
    fn file_row(&self, ui: &mut Ui, f: &File, tick: Option<&mut Tick>, head: bool) -> (Option<Do>, bool) {
        let s = self.scheme();
        let mut out = None;
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 23.0), Sense::click());
        let how = f.how();
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &f.path));
        let live = tick.is_some();
        let over = ui.rect_contains_pointer(r);
        if over || resp.context_menu_opened() {
            ui.painter().rect_filled(r, 4.0, mix(look::card(s), c(s.text), 0.07));
        }
        let mut x = r.left() + 4.0;
        if let Some(k) = tick {
            let on = match k {
                Tick::Yes => Some(true),
                Tick::Part => None,
                Tick::No => Some(false),
            };
            let b = look::tick(ui, Rect::from_center_size(pos2(x + 9.0, r.center().y), vec2(20.0, 22.0)), resp.id.with("tick"), on, &format!("{}: {}", t("В коммит", "To the commit"), f.path));
            let tip = match (*k, f.conflict) {
                (_, true) => t("Отметить решённым", "Mark as settled"),
                (Tick::Part, _) => t("В коммит идёт прежняя версия файла; щёлкните, чтобы взять нынешнюю", "The commit has an earlier version; click to take the present one"),
                _ => t("Взять в коммит", "Take into the commit"),
            };
            if b.on_hover_text(tip).clicked() {
                *k = if on == Some(true) { Tick::No } else { Tick::Yes };
            }
            x += 22.0;
        } else {
            x += 18.0;
        }
        badge(ui.painter(), pos2(x + 9.0, r.center().y), f.name(), true, s);
        x += 22.0;
        let back = live && over && !f.conflict;
        let right = r.right() - if back { 46.0 } else { 22.0 };
        let col = if how == How::Gone { c(s.weak) } else { mix(c(s.text), colour(how), 0.55) };
        let g = look::elided(ui, f.name(), FontId::proportional(13.0), col, right - x);
        let w = g.size().x;
        let y = r.center().y - g.size().y / 2.0;
        ui.painter().galley(pos2(x, y), g, col);
        if how == How::Gone {
            ui.painter().hline(x..=x + w, r.center().y + 1.0, Stroke::new(1.0, col));
        }
        if right - x - w > 30.0 && !f.folder().is_empty() {
            let g = look::elided(ui, f.folder(), FontId::proportional(11.5), c(s.weak), right - x - w - 8.0);
            ui.painter().galley(pos2(x + w + 8.0, r.center().y - g.size().y / 2.0), g, c(s.weak));
        }
        let (l, name) = letter(how);
        ui.painter().text(pos2(r.right() - 12.0, r.center().y), Align2::CENTER_CENTER, l, FontId::proportional(12.0), colour(how));
        if back {
            let q = Rect::from_center_size(pos2(r.right() - 34.0, r.center().y), vec2(20.0, 20.0));
            let b = ui.interact(q, resp.id.with("back"), Sense::click());
            b.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{}: {}", t("Вернуть как было", "Restore"), f.path)));
            if b.hovered() {
                ui.painter().rect_filled(q, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
            }
            crate::icons::paint(ui, q, Ic::Undo, 13.0, c(s.text));
            if b.on_hover_text(t("Вернуть как было…", "Restore…")).clicked() {
                return (Some(Do::AskDiscard(vec![f.clone()])), false);
            }
        }
        let clicked = resp.clicked();
        if live {
            if clicked {
                // (A new file has nothing to be compared with.)
                out = Some(if f.conflict || (how == How::New && f.was.is_none()) { Do::Open(f.clone()) } else { Do::Compare(f.clone()) });
            }
            resp.context_menu(|ui| {
                ui.set_min_width(220.0);
                if ui.add_enabled(how != How::Gone, egui::Button::new(t("Открыть файл", "Open the file"))).clicked() {
                    out = Some(Do::Open(f.clone()));
                }
                if ui.add_enabled(head, egui::Button::new(t("Сравнить с последним коммитом", "Compare with the last commit"))).clicked() {
                    out = Some(Do::Compare(f.clone()));
                }
                ui.separator();
                if f.conflict {
                    // (`ours` and `theirs` are as git has them: HEAD's and the other's.)
                    if ui.button(t("Оставить версию из HEAD целиком", "Keep HEAD's version whole")).clicked() {
                        out = Some(Do::Take(f.clone(), true));
                    }
                    if ui.button(t("Взять вливаемую версию целиком", "Take the incoming version whole")).clicked() {
                        out = Some(Do::Take(f.clone(), false));
                    }
                } else if ui.button(t("Вернуть как было…", "Restore…")).clicked() {
                    out = Some(Do::AskDiscard(vec![f.clone()]));
                }
                if f.x == '?' && ui.button(t("Не показывать git (.gitignore)", "Hide from git (.gitignore)")).clicked() {
                    out = Some(Do::Ignore(f.clone()));
                }
                ui.separator();
                if ui.button(t("Скопировать путь", "Copy the path")).clicked() {
                    ui.ctx().copy_text(f.path.clone());
                }
            });
        }
        resp.on_hover_text(match &f.was {
            Some(w) => format!("{w} → {}", f.path),
            None => format!("{} ({name})", f.path),
        });
        (out, clicked)
    }

    fn git_log(&mut self, ui: &mut Ui, s: &State, act: &mut Option<Do>) {
        if s.log.is_empty() || !Self::section(ui, "log", t("История", "History"), None) {
            return;
        }
        let th = self.scheme();
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        for (i, k) in s.log.iter().enumerate() {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, k.title()));
            let open = self.git.commit.as_ref().filter(|x| x.0 == k.id);
            if ui.is_rect_visible(r) {
                let p = ui.painter();
                if resp.hovered() || open.is_some() || resp.context_menu_opened() {
                    p.rect_filled(r, 4.0, mix(look::card(th), c(th.text), 0.07));
                }
                // (A ring: the server doesn't have it.)
                let ours = k.ours && !s.remotes.is_empty();
                let (at, col) = (pos2(r.left() + 10.0, r.center().y), if ours { look::ORANGE } else { c(th.weak) });
                let line = Stroke::new(1.0, mix(look::card(th), c(th.weak), 0.5));
                if i > 0 {
                    p.vline(at.x, r.top()..=at.y - 5.0, line);
                }
                if i + 1 < s.log.len() || !s.log_all {
                    p.vline(at.x, at.y + 5.0..=r.bottom(), line);
                }
                if ours { p.circle_stroke(at, 4.0, Stroke::new(1.5, col)) } else { p.circle_filled(at, 3.5, col) };
                let wide = r.width() - 28.0;
                let g = look::elided(ui, k.title(), FontId::proportional(13.0), c(th.text), wide);
                ui.painter().galley(pos2(r.left() + 22.0, r.top() + 3.0), g, c(th.text));
                let g = look::elided(ui, &format!("{} · {}", k.who, git::ago(k.when, now)), FontId::proportional(11.5), c(th.weak), wide);
                ui.painter().galley(pos2(r.left() + 22.0, r.bottom() - 17.0), g, c(th.weak));
            }
            if resp.clicked() {
                *act = Some(Do::Show(k.clone()));
            }
            resp.context_menu(|ui| {
                ui.set_min_width(210.0);
                if ui.button(t("Скопировать номер", "Copy the hash")).clicked() {
                    ui.ctx().copy_text(k.id.clone());
                }
                if ui.button(t("Скопировать сообщение", "Copy the message")).clicked() {
                    ui.ctx().copy_text(k.message.clone());
                }
                ui.separator();
                if ui.button(t("Новая ветка отсюда…", "New branch from here…")).clicked() {
                    *act = Some(Do::AskBranch(Some(k.id.clone())));
                }
                if ui.add_enabled(s.doing.is_none(), egui::Button::new(t("Обратный коммит", "Revert"))).on_hover_text(t("Новый коммит, который отменяет этот", "A new commit that undoes this one")).clicked() {
                    *act = Some(Do::Revert(k.clone()));
                }
            });
            let own = if k.ours && !s.remotes.is_empty() { t("\n\nещё не на сервере", "\n\nnot on the server yet") } else { "" };
            resp.on_hover_text(format!("{}\n\n{} · {}{own}", k.message, k.short(), k.who));
            match open.map(|x| &x.1) {
                None => {}
                Some(None) => _ = ui.spinner(),
                Some(Some(Err(e))) => _ = ui.weak(e),
                Some(Some(Ok(files))) => {
                    for f in files.iter().take(MOST) {
                        if self.file_row(ui, f, None, true).1 {
                            *act = Some(Do::CompareIn(k.clone(), f.clone()));
                        }
                    }
                }
            }
        }
        if !s.log_all {
            ui.add_space(4.0);
            if ui.button(t("Показать ещё", "Show more")).clicked() {
                self.git.deep += DEEP * 3;
                self.git.soon = true;
            }
        }
    }

    /// Over the text of a file with conflicts: to choose what's kept.
    pub(super) fn conflicts_ui(&mut self, ui: &mut Ui) {
        let Some(i) = self.docs.get(self.active).filter(|d| d.nb.is_none() && d.cmp.is_none()).map(|_| self.active) else { return };
        let left = self.docs[i].since.conflicts.clone();
        let file = self.git.repo().and_then(|s| s.files.iter().find(|f| f.conflict && self.docs[i].path.as_ref() == Some(&s.root.join(&f.path))).cloned());
        if left.is_empty() && file.is_none() {
            return;
        }
        let ctx = ui.ctx().clone();
        let mut done = false;
        let (mut keep, mut go) = (None, None);
        let d = &self.docs[i];
        let here = d.b.line_of(d.b.caret().head);
        let at = left.iter().position(|x| here <= x.to).unwrap_or(left.len().saturating_sub(1));
        self.boxed(ui, look::ORANGE, |ui| {
            ui.horizontal_wrapped(|ui| {
                let Some(x) = left.get(at) else {
                    ui.label(t("Конфликтов в тексте больше нет.", "No conflicts are left in the text."));
                    done = ui.button(t("Отметить решённым", "Mark as settled")).clicked();
                    return;
                };
                ui.label(format!("{} {} / {}", t("Конфликт", "Conflict"), at + 1, left.len()));
                let short = |s: &str| if s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit()) { s[..8].to_string() } else { s.to_string() };
                for (name, col, up, low) in [(format!("{}: {}", t("Верхнее", "The upper"), short(&x.names.0)), look::BLUE, true, false), (format!("{}: {}", t("Нижнее", "The lower"), short(&x.names.1)), look::GREEN, false, true), (t("Оба", "Both").into(), look::GRAY, true, true)] {
                    if ui.add(egui::Button::new(name).fill(col.gamma_multiply(0.2)).stroke(Stroke::new(1.0, col.gamma_multiply(0.6)))).clicked() {
                        keep = Some((x.clone(), up, low));
                    }
                }
                if left.len() > 1 {
                    for (sign, to) in [("⏶", at + left.len() - 1), ("⏷", at + 1)] {
                        if ui.button(sign).clicked() {
                            go = Some(left[to % left.len()].from);
                        }
                    }
                }
            });
        });
        // (The marks may be of the text as it was a moment ago.)
        let fresh = self.since_now().is_some();
        let d = &mut self.docs[i];
        if let Some((x, up, low)) = keep.filter(|_| fresh) {
            let b = &d.b;
            let text: String = x.kept(up, low).into_iter().map(|r| b.slice(b.line_start(r.start)..b.line_start(r.end))).collect();
            let r = b.line_start(x.from)..b.line_start(x.to + 1);
            let from = r.start;
            d.b.apply(vec![(r, text)], crate::buffer::Kind::Other);
            d.b.carets_after(vec![Caret::at(from)]);
            d.ed().sync();
            d.view.reveal = true;
            self.refocus = true;
        }
        if let Some(l) = go {
            self.docs[i].with_text(true, |e| e.b.set_caret(Caret::at(e.b.line_start(l))));
            self.refocus = true;
        }
        if done && let Some(f) = file {
            let id = self.docs[i].id;
            if self.save(id, false, &ctx) {
                self.git_do(Do::Tick(vec![f], true), &ctx);
            }
        }
    }

    /// A change's sign was clicked: how it was, and to have it so again.
    pub(super) fn peek_ui(&mut self, ctx: &egui::Context) {
        let i = self.active;
        let asked = self.docs.get_mut(i).and_then(|d| Some((d.id, d.view.change.take()?)));
        if let Some((doc, (hunk, at))) = asked {
            self.git.peek = Some(Peek { doc, hunk, at, fresh: true });
        }
        let Some(p) = &mut self.git.peek else { return };
        let first = std::mem::take(&mut p.fresh);
        let (hunk, at, doc) = (p.hunk, p.at, p.doc);
        let size = self.settings.font;
        let s = self.scheme();
        let found = self.since_now().filter(|_| self.docs[i].id == doc && !self.ide.orm.front).and_then(|x| Some((x.hunks.get(hunk)?.clone(), x.base.clone()?)));
        let Some((h, base)) = found else {
            self.git.peek = None;
            return;
        };
        let old: Vec<&str> = base.split('\n').collect();
        let lines = &old[h.old.clone()];
        #[derive(PartialEq)]
        enum Did {
            Wait,
            Close,
            Back,
            All,
        }
        let mut did = Did::Wait;
        let area = egui::Area::new("change".into()).order(egui::Order::Foreground).fixed_pos(at).constrain(true).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(640.0);
                ui.horizontal(|ui| {
                    if ui.button(t("Вернуть как было", "Restore")).clicked() {
                        did = Did::Back;
                    }
                    if !lines.is_empty() && ui.button(t("Скопировать прежнее", "Copy the old")).clicked() {
                        ui.ctx().copy_text(lines.join("\n"));
                        did = Did::Close;
                    }
                    if ui.button(t("Весь файл", "The whole file")).on_hover_text(t("Сравнить с последним коммитом", "Compare with the last commit")).clicked() {
                        did = Did::All;
                    }
                });
                if lines.is_empty() {
                    ui.weak(t("Этих строк в последнем коммите не было.", "The last commit has no such lines."));
                } else {
                    ui.weak(t("Было:", "It was:"));
                    egui::Frame::new().fill(mix(c(s.field), look::RED, 0.12)).corner_radius(4.0).inner_margin(5.0).show(ui, |ui| {
                        egui::ScrollArea::both().max_height(260.0).auto_shrink([true, true]).show(ui, |ui| ui.add(egui::Label::new(RichText::new(lines.join("\n")).font(FontId::monospace(size)).color(c(s.text))).extend()));
                    });
                }
            });
        });
        let away = !first && ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|q| !area.response.rect.contains(q)));
        if away || ctx.input(|i| i.key_pressed(Key::Escape) || i.smooth_scroll_delta() != egui::Vec2::ZERO && !i.pointer.hover_pos().is_some_and(|q| area.response.rect.contains(q))) {
            did = if did == Did::Wait { Did::Close } else { did };
        }
        match did {
            Did::Wait => return,
            Did::Close => {}
            Did::Back => {
                let d = &mut self.docs[i];
                let now = d.b.rope.to_string();
                let (r, text) = git::undo(&base, &now, &h);
                let r = d.b.rope.byte_to_char(r.start)..d.b.rope.byte_to_char(r.end);
                let from = r.start;
                d.b.apply(vec![(r, text)], crate::buffer::Kind::Other);
                d.b.carets_after(vec![Caret::at(from.min(d.b.len()))]);
                d.ed().sync();
                self.refocus = true;
            }
            Did::All => self.compare_file(ctx),
        }
        self.git.peek = None;
    }
}
