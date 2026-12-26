//! The window: tabs, the side panel, the find bar, the palette, questions.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use egui::{Align, Align2, Color32, FontId, Id, Key, Layout, Modifiers, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use serde::{Deserialize, Serialize};

#[path = "assist.rs"]
pub mod assist;
#[path = "clone_ui.rs"]
pub mod clone_ui;
#[path = "debug_ui.rs"]
pub mod debug_ui;
#[path = "git_ui.rs"]
pub mod git_ui;
#[path = "ide.rs"]
pub mod ide;
#[path = "orm.rs"]
pub mod orm;
#[path = "release_ui.rs"]
pub mod release_ui;
#[path = "tabs.rs"]
pub mod tabs;
#[path = "notebook_ui.rs"]
pub mod notebook_ui;
#[path = "testing_ui.rs"]
pub mod testing_ui;

use crate::actions::{Ed, Find, indent_of, pattern};
use crate::buffer::{Buffer, Caret};
use crate::files::{self, Entry, Hit};
use crate::keys::{self, Cmd};
use crate::look;
use crate::notebook::Notebook;
use crate::syntax::{Lang, Syntax};
use crate::t;
use crate::themes::{self, SCHEMES, Scheme, c, mix};
use crate::view::{Cx, View};

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub scheme: String,
    pub font: f32,
    pub scale: f32,
    pub tab: usize,
    pub hints: bool,
    pub check: bool,
    pub format_on_save: bool,
    /// Installing the hints was put off.
    pub hints_later: bool,
    /// The tests' database isn't made anew each time.
    pub keep_test_db: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { scheme: "darcula".into(), font: 14.0, scale: 1.0, tab: 2, hints: true, check: true, format_on_save: false, hints_later: false, keep_test_db: false }
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Session {
    folder: Option<PathBuf>,
    /// The files open and where the caret was: as written before there were
    /// workspaces.
    #[serde(skip_serializing)]
    open: Vec<(PathBuf, usize)>,
    #[serde(skip_serializing)]
    active: usize,
    spaces: Vec<tabs::SavedSpace>,
    space: usize,
    expanded: Vec<PathBuf>,
    side_hidden: bool,
    test_args: String,
    watch: Vec<String>,
}

fn config_dir() -> PathBuf {
    std::env::var_os("VERSTAK_CONFIG").map(PathBuf::from).unwrap_or_else(|| dirs::config_dir().unwrap_or_default().join("verstak"))
}

fn load<T: for<'a> Deserialize<'a> + Default>(name: &str) -> T {
    std::fs::read(config_dir().join(name)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save(name: &str, v: &impl Serialize) {
    let d = config_dir();
    let _ = std::fs::create_dir_all(&d);
    let tmp = d.join(format!("{name}.new"));
    if let Ok(b) = serde_json::to_vec_pretty(v)
        && std::fs::write(&tmp, b).is_ok()
    {
        let _ = std::fs::rename(tmp, d.join(name));
    }
}

pub struct Doc {
    pub id: u64,
    /// The workspace it's in.
    pub space: u64,
    /// A notebook: its cells instead of the text.
    pub nb: Option<Notebook>,
    /// Two states of a file next to each other; there's no text to edit.
    pub cmp: Option<Box<crate::compare::Compare>>,
    /// What's changed in the text since the last commit.
    pub since: git_ui::Since,
    /// The tests in the text.
    pub tests: testing_ui::Here,
    pub path: Option<PathBuf>,
    pub b: Buffer,
    pub s: Syntax,
    pub view: View,
    unit: String,
    crlf: bool,
    time: Option<SystemTime>,
    /// Changed on the disk while there are unsaved changes here.
    differs: bool,
}

impl Doc {
    fn name(&self) -> String {
        if let Some(c) = &self.cmp {
            return c.name().into();
        }
        self.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| t("Без имени", "Untitled").into())
    }
    pub fn ed(&mut self) -> Ed<'_> {
        Ed { b: &mut self.b, s: &mut self.s, unit: &self.unit }
    }
    pub fn dirty(&self) -> bool {
        self.nb.as_ref().map_or_else(|| self.b.dirty(), Notebook::dirty)
    }
    /// The text the caret is in: the file's, or the chosen cell's.
    pub fn text(&self) -> &Buffer {
        self.nb.as_ref().map_or(&self.b, |n| &n.cell().b)
    }
    /// Does something to the text the caret is in, and shows the caret.
    fn with_text(&mut self, center: bool, f: impl FnOnce(&mut Ed)) {
        let (b, s, view, unit) = match &mut self.nb {
            Some(n) => {
                let c = n.cell_mut();
                c.md_edit = true;
                (&mut c.b, &mut c.s, &mut c.view, "    ")
            }
            None => (&mut self.b, &mut self.s, &mut self.view, self.unit.as_str()),
        };
        f(&mut Ed { b, s, unit });
        view.reveal = true;
        view.center = center;
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Side {
    Files,
    Search,
    Git,
    Django,
    Tests,
}

enum Ask {
    /// A new name for what's at the caret, everywhere.
    Word { was: String, text: String, fresh: bool },
    Space { id: u64, name: String, color: themes::Rgb, fresh: bool },
    Close(u64),
    Quit,
    Overwrite(u64),
    Delete(PathBuf),
    /// A new file or folder in the folder, or a new name for the path.
    Name { at: PathBuf, folder: bool, rename: bool, text: String, fresh: bool },
    /// Files to be as in the last commit.
    Discard(Vec<crate::git::File>),
    /// A new branch, from that commit or from here.
    Branch { from: Option<String>, text: String, fresh: bool },
    /// Where the repository's to be sent.
    Remote { url: String, fresh: bool },
}

struct Palette {
    query: String,
    sel: usize,
    fresh: bool,
}

#[derive(Default)]
struct Search {
    query: String,
    case: bool,
    word: bool,
    regex: bool,
    hits: Vec<Hit>,
    rx: Option<Receiver<Vec<Hit>>>,
    now: Arc<AtomicU64>,
    focus: bool,
    bad: bool,
    done: bool,
}

enum Pick {
    Folder(PathBuf),
    File(PathBuf),
    /// Where a new project goes.
    Parent(PathBuf),
    Save(u64, PathBuf),
}

pub struct App {
    pub settings: Settings,
    pub docs: Vec<Doc>,
    /// The tab shown (`tabs::NONE`: the workspace has none).
    pub active: usize,
    pub spaces: Vec<tabs::Space>,
    pub space: usize,
    next: u64,
    pub folder: Option<PathBuf>,
    expanded: HashSet<PathBuf>,
    /// The file last brought into view in the tree.
    treed: Option<PathBuf>,
    /// Asked for in a menu: once the text has the focus again.
    paste: bool,
    /// Knows the window that the system's dialogs belong to.
    pub over: rfd::FileDialog,
    dirs: HashMap<PathBuf, (Instant, Vec<Entry>)>,
    side: Option<Side>,
    pub find: Find,
    replace: bool,
    palette: Option<Palette>,
    files: Vec<String>,
    files_rx: Option<Receiver<Vec<String>>>,
    search: Search,
    ask: Option<Ask>,
    /// Tabs to close once saved; quit after them.
    quitting: bool,
    pick: Option<Receiver<Option<Pick>>>,
    note: Option<(String, Instant)>,
    /// The text takes the focus on the next frame.
    refocus: bool,
    checked: Instant,
    branch: Option<String>,
    /// Leaving without saving: the session is written already.
    left: bool,
    /// When the last frame began (paced by hand: no vsync, see main.rs).
    frame: Instant,
    pub ide: ide::Ide,
    pub assist: assist::Assist,
    pub git: git_ui::Git,
    pub tests: testing_ui::Tests,
    pub debug: crate::dap::Debug,
    pub debugged: debug_ui::Shown,
    pub clone: Option<clone_ui::Cloning>,
}

impl App {
    pub fn new(ctx: &egui::Context, args: Vec<PathBuf>) -> Self {
        let settings: Settings = load("settings.json");
        let session: Session = load("session.json");
        crate::fonts::set(ctx);
        egui_extras::install_image_loaders(ctx);
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let mut a = App {
            settings,
            docs: Vec::new(),
            active: tabs::NONE,
            spaces: Vec::new(),
            space: 0,
            next: 1,
            folder: None,
            expanded: HashSet::new(),
            treed: None,
            paste: false,
            over: rfd::FileDialog::new(),
            dirs: HashMap::new(),
            side: (!session.side_hidden).then_some(Side::Files),
            find: Find::default(),
            replace: false,
            palette: None,
            files: Vec::new(),
            files_rx: None,
            search: Search::default(),
            ask: None,
            quitting: false,
            pick: None,
            note: None,
            refocus: true,
            checked: Instant::now(),
            branch: None,
            left: false,
            frame: Instant::now(),
            ide: ide::Ide::default(),
            assist: assist::Assist::default(),
            git: git_ui::Git::default(),
            tests: testing_ui::Tests::default(),
            debug: Default::default(),
            debugged: Default::default(),
            clone: None,
        };
        a.load_breaks();
        a.look(ctx);
        a.new_space(String::new(), None);
        let folder = args.iter().find(|p| p.is_dir()).cloned();
        if args.is_empty() || (folder.is_some() && folder == session.folder) {
            if let Some(f) = session.folder.filter(|f| f.is_dir()) {
                a.open_folder(f, ctx);
                a.side = a.side.filter(|_| !session.side_hidden);
                a.tests.args = session.test_args;
                a.debug.watch = session.watch;
            }
            a.expanded.extend(session.expanded);
            let mut saved = session.spaces;
            if saved.is_empty() {
                saved.push(tabs::SavedSpace { color: look::COLORS[0], open: session.open, active: session.active, ..Default::default() });
            }
            for (k, x) in saved.into_iter().enumerate() {
                if k == 0 {
                    (a.spaces[0].name, a.spaces[0].color) = (x.name, x.color);
                } else {
                    a.space = a.new_space(x.name, Some(x.color));
                }
                let mut shown = None;
                for (n, (p, at)) in x.open.into_iter().enumerate() {
                    if p.is_file() && a.open(&p) {
                        let d = &mut a.docs[a.active];
                        if n == x.active {
                            shown = Some(d.id);
                        }
                        if d.nb.is_none() {
                            d.with_text(true, |e| e.b.set_caret(Caret::at(at)));
                        }
                    }
                }
                a.spaces[k].doc = shown;
            }
            a.space = session.space.min(a.spaces.len() - 1);
            a.settle();
        } else if let Some(f) = folder {
            a.open_folder(f, ctx);
        }
        for p in args.iter().filter(|p| !p.is_dir()) {
            if p.exists() {
                a.open(p);
            } else {
                // A name given for a file not there yet.
                a.blank();
                let d = a.docs.last_mut().unwrap();
                d.path = Some(p.clone());
                d.s = Syntax::new(Lang::of(p), &d.b.rope);
            }
        }
        a
    }

    fn scheme(&self) -> &'static Scheme {
        themes::find(&self.settings.scheme).unwrap_or(&SCHEMES[0])
    }

    fn look(&self, ctx: &egui::Context) {
        let s = self.scheme();
        let theme = if s.dark { egui::Theme::Dark } else { egui::Theme::Light };
        ctx.set_theme(theme);
        ctx.set_visuals_of(theme, themes::visuals(s));
        ctx.set_zoom_factor(self.settings.scale.clamp(0.5, 3.0));
        ctx.all_styles_mut(look::standard);
    }

    fn say(&mut self, s: impl Into<String>) {
        self.note = Some((s.into(), Instant::now()));
    }

    fn save_session(&mut self) {
        self.keep_place();
        let spaces = self.spaces.iter().map(|x| {
            let docs: Vec<&Doc> = self.docs.iter().filter(|d| d.space == x.id && d.path.is_some()).collect();
            tabs::SavedSpace {
                name: x.name.clone(),
                color: x.color,
                active: docs.iter().position(|d| Some(d.id) == x.doc).unwrap_or(0),
                open: docs.iter().filter_map(|d| Some((d.path.clone()?, d.b.caret().head))).collect(),
            }
        });
        let s = Session { folder: self.folder.clone(), spaces: spaces.collect(), space: self.space, expanded: self.expanded.iter().cloned().collect(), side_hidden: self.side.is_none(), test_args: self.tests.args.clone(), watch: self.debug.watch.clone(), ..Default::default() };
        save("session.json", &s);
        self.save_breaks();
    }

    fn open_folder(&mut self, f: PathBuf, ctx: &egui::Context) {
        let f = crate::os::real(&f);
        self.branch = files::branch(&f);
        self.files_rx = Some(files::all(f.clone(), ctx.clone()));
        self.files.clear();
        self.dirs.clear();
        self.expanded.clear();
        self.search.hits.clear();
        self.ide.moved(&f);
        self.assist.moved();
        self.tests = testing_ui::Tests::default();
        self.stop_debugging();
        self.debug.watch.clear();
        self.git = git_ui::Git::default();
        self.folder = Some(f);
        self.treed = None;
        self.side = Some(Side::Files);
    }

    #[cfg(test)]
    pub fn side_shown(&self) -> bool {
        self.side.is_some()
    }
    #[cfg(test)]
    pub fn leave(&mut self) {
        self.save_session();
    }
    #[cfg(test)]
    pub fn open_space_for_test(&mut self) {
        self.new_space(String::new(), None);
    }
    #[cfg(test)]
    pub fn run_for_test(&mut self, cmd: Cmd) {
        self.run(cmd, &egui::Context::default());
    }

    #[cfg(test)]
    pub fn open_for_test(&mut self, f: &Path) {
        self.open_folder(f.into(), &egui::Context::default());
    }

    #[cfg(test)]
    pub fn look_for_test(&self, ctx: &egui::Context) {
        self.look(ctx);
    }

    #[cfg(test)]
    pub fn refocus_for_test(&mut self) {
        self.refocus = true;
    }

    #[cfg(all(test, unix))]
    #[allow(clippy::type_complexity)]
    pub fn test_signs_for_test(&self) -> (Option<Vec<crate::view::Sign>>, Vec<(usize, String)>) {
        self.test_signs()
    }
    #[cfg(test)]
    pub fn test_at_for_test(&self) -> Option<crate::django::testing::At> {
        self.test_at()
    }

    #[cfg(test)]
    pub fn git_do_for_test(&mut self, what: &str) {
        use git_ui::Do;
        let (w, arg) = what.split_once(' ').unwrap_or((what, ""));
        let d = match w {
            "undo" => Do::Undo,
            "branch" => Do::AskBranch(None),
            "commit" => Do::Commit { push: false },
            "switch" => Do::Switch(arg.into()),
            "merge" => Do::Merge(arg.into()),
            "push" => Do::Push,
            "fetch" => Do::Fetch,
            "pull" => Do::Pull,
            _ => unreachable!(),
        };
        self.git_do(d, &egui::Context::default());
    }

    #[cfg(test)]
    pub fn open_file_for_test(&mut self, f: &Path) {
        self.open(f);
    }

    fn add(&mut self, path: Option<PathBuf>, t: files::Text) {
        let b = Buffer::new(&t.text);
        let s = Syntax::new(path.as_deref().map_or(Lang::Plain, Lang::of), &b.rope);
        let unit = indent_of(&b, &" ".repeat(self.settings.tab.clamp(1, 8)));
        self.docs.push(Doc { id: self.next, space: self.here(), nb: None, cmp: None, since: git_ui::Since::default(), tests: testing_ui::Here::default(), path, b, s, view: View::default(), unit, crlf: t.crlf, time: t.time, differs: false });
        self.next += 1;
        self.active = self.docs.len() - 1;
        self.ide.orm.front = false;
        self.refocus = true;
    }

    fn blank(&mut self) {
        self.add(None, files::Text { text: String::new(), crlf: false, time: None });
    }

    pub fn open(&mut self, path: &Path) -> bool {
        let path = crate::os::real(path);
        if let Some(i) = self.docs.iter().position(|d| d.path.as_ref() == Some(&path)) {
            self.show_doc(i);
            return true;
        }
        match files::read(&path) {
            Ok(t) => {
                // (An untouched empty tab gives its place.)
                if let [i] = self.docs_in(self.here())[..]
                    && self.docs[i].path.is_none()
                    && self.docs[i].nb.is_none()
                    && self.docs[i].cmp.is_none()
                    && self.docs[i].b.len() == 0
                {
                    self.docs.remove(i);
                }
                let nb = path.extension().is_some_and(|e| e == "ipynb").then(|| Notebook::read(&t.text, &mut self.next));
                match nb {
                    None => self.add(Some(path), t),
                    Some(Ok(n)) => {
                        self.add(Some(path), files::Text { text: String::new(), ..t });
                        self.docs[self.active].nb = Some(n);
                    }
                    Some(Err(e)) => {
                        self.say(format!("{}: {e}", crate::t("Не читается как блокнот, открыт текст", "Can't be read as a notebook, opened as text")));
                        self.add(Some(path), t);
                    }
                }
                true
            }
            Err(e) => {
                self.say(format!("{}: {e}", path.file_name().unwrap_or_default().to_string_lossy()));
                false
            }
        }
    }

    fn open_at(&mut self, path: &Path, line: usize, from: usize, to: usize) {
        if self.open(path) {
            let d = &mut self.docs[self.active];
            if d.nb.is_some() {
                // (The line is the file's, not a cell's.)
                return;
            }
            d.with_text(true, |e| {
                let s = e.b.line_start(line.min(e.b.lines() - 1));
                e.b.set_caret(Caret { anchor: s + from, head: s + to });
            });
        }
    }

    fn pos(&self, id: u64) -> Option<usize> {
        self.docs.iter().position(|d| d.id == id)
    }

    /// Whether it's saved now (a file changed meanwhile asks first).
    pub fn save(&mut self, id: u64, force: bool, ctx: &egui::Context) -> bool {
        let Some(i) = self.pos(id) else { return false };
        let d = &mut self.docs[i];
        let Some(p) = d.path.clone() else {
            self.pick_save(id, ctx);
            return false;
        };
        let now = files::time(&p);
        if !force && now.is_some() && now != d.time {
            self.ask = Some(Ask::Overwrite(id));
            return false;
        }
        let text = d.nb.as_ref().map_or_else(|| d.b.rope.to_string(), Notebook::written);
        match files::write(&p, &text, d.crlf) {
            Ok(time) => {
                d.time = time;
                d.differs = false;
                d.b.mark_saved();
                if let Some(n) = &mut d.nb {
                    n.saved();
                }
                self.assist_saved();
                self.git.soon();
                self.tests_saved(&p);
                true
            }
            Err(e) => {
                self.say(format!("{}: {e}", t("Не сохранено", "Not saved")));
                false
            }
        }
    }

    fn close(&mut self, id: u64, force: bool) {
        let Some(i) = self.pos(id) else { return };
        if !force && self.docs[i].dirty() {
            self.show_doc(i);
            self.ask = Some(Ask::Close(id));
            return;
        }
        // (Then its neighbour is shown: the next one, else the one before.)
        let all = self.docs_in(self.docs[i].space);
        let beside = all.iter().find(|k| **k > i).or(all.iter().rev().find(|k| **k < i)).map(|k| self.docs[*k].id);
        if self.active == i {
            self.spaces[self.space].doc = beside;
            self.spaces[self.space].front = self.ide.orm.front;
        } else {
            self.keep_place();
        }
        self.docs.remove(i);
        self.settle();
        self.refocus = true;
    }

    fn reload(&mut self, i: usize) {
        let d = &mut self.docs[i];
        let Some(Ok(t)) = d.path.as_ref().map(|p| files::read(p)) else { return };
        if let Some(n) = &mut d.nb {
            // (Half written, it's read again on the next look.)
            if n.again(&t.text, &mut self.next).is_ok() {
                (d.time, d.crlf, d.differs) = (t.time, t.crlf, false);
            }
            return;
        }
        let k = d.b.caret();
        if d.b.rope != t.text.as_str() {
            // (As a change: undo brings the old text back.)
            d.b.apply(vec![(0..d.b.len(), t.text)], crate::buffer::Kind::Other);
            d.b.carets_after(vec![k]);
            d.ed().sync();
        }
        d.b.mark_saved();
        (d.time, d.crlf, d.differs) = (t.time, t.crlf, false);
    }

    /// Files changed by others: taken in, unless there's something to lose.
    pub fn check_disk(&mut self) {
        for i in 0..self.docs.len() {
            let d = &mut self.docs[i];
            let Some(now) = d.path.as_ref().and_then(|p| files::time(p)) else { continue };
            if Some(now) != d.time {
                if d.dirty() { d.differs = true } else { self.reload(i) }
            }
        }
        if let Some(f) = &self.folder {
            self.branch = files::branch(f);
        }
    }

    /// The system's own window for choosing files, opened at the folder.
    pub(crate) fn chooser(&self, at: Option<&Path>) -> rfd::FileDialog {
        let d = self.over.clone();
        match at.map(Path::to_path_buf).filter(|p| p.is_dir()).or_else(dirs::home_dir) {
            Some(p) => d.set_directory(p),
            None => d,
        }
    }

    fn dialog(&mut self, ctx: &egui::Context, f: impl FnOnce() -> Option<Pick> + Send + 'static) {
        if self.pick.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(f());
            ctx.request_repaint();
        });
        self.pick = Some(rx);
    }

    fn pick_save(&mut self, id: u64, ctx: &egui::Context) {
        let Some(i) = self.pos(id) else { return };
        let d = self.chooser(self.docs[i].path.as_ref().and_then(|p| p.parent()).or(self.folder.as_deref()));
        let d = d.set_file_name(if self.docs[i].path.is_some() { self.docs[i].name() } else if self.docs[i].nb.is_some() { "notebook.ipynb".into() } else { "index.html".into() });
        self.dialog(ctx, move || d.save_file().map(|p| Pick::Save(id, p)));
    }

    fn run(&mut self, cmd: Cmd, ctx: &egui::Context) {
        let dir = self.folder.clone();
        // (A comparison isn't edited, saved or searched.)
        if self.docs.get(self.active).is_some_and(|d| d.cmp.is_some()) && !self.ide.orm.front && matches!(cmd, Cmd::Act(_) | Cmd::Save | Cmd::SaveAs | Cmd::Find | Cmd::Replace | Cmd::GotoLine | Cmd::RunCell | Cmd::RunCellNext | Cmd::Hints | Cmd::Define | Cmd::References | Cmd::Rename | Cmd::Fixes | Cmd::Format | Cmd::NextWrong | Cmd::PrevWrong) {
            return;
        }
        match cmd {
            Cmd::OpenFolder => {
                let d = self.chooser(dir.as_deref());
                self.dialog(ctx, move || d.pick_folder().map(Pick::Folder));
            }
            Cmd::OpenFile => {
                let d = self.chooser(dir.as_deref());
                self.dialog(ctx, move || d.pick_file().map(Pick::File));
            }
            Cmd::QuickOpen | Cmd::Commands | Cmd::GotoLine => {
                if cmd == Cmd::QuickOpen
                    && let Some(f) = dir
                {
                    self.files_rx = Some(files::all(f, ctx.clone()));
                }
                let q = match cmd {
                    Cmd::Commands => ">",
                    Cmd::GotoLine => ":",
                    _ => "",
                };
                self.palette = Some(Palette { query: q.into(), sel: 0, fresh: true });
            }
            Cmd::NewTab => self.blank(),
            Cmd::Save => {
                self.save_here(ctx);
            }
            Cmd::SaveAs => {
                if let Some(d) = self.docs.get(self.active) {
                    self.pick_save(d.id, ctx);
                }
            }
            Cmd::CloseTab if self.ide.orm.front => self.ide.orm = orm::Orm::default(),
            Cmd::CloseTab => {
                if let Some(d) = self.docs.get(self.active) {
                    self.close(d.id, false);
                }
            }
            Cmd::NextTab | Cmd::PrevTab => {
                // (The models' tab is the first of its row.)
                let mut all: Vec<Option<usize>> = self.docs_in(self.here()).into_iter().map(Some).collect();
                if self.models_here() {
                    all.insert(0, None);
                }
                if all.is_empty() {
                    return;
                }
                let now = if self.ide.orm.front { None } else { Some(self.active) };
                let at = all.iter().position(|x| *x == now).unwrap_or(0);
                match all[(at + if cmd == Cmd::NextTab { 1 } else { all.len() - 1 }) % all.len()] {
                    None => self.ide.orm.front = true,
                    Some(i) => self.show_doc(i),
                }
            }
            Cmd::SidePanel => self.side = if self.side.is_some() { None } else { Some(Side::Files) },
            Cmd::Files => self.side = Some(Side::Files),
            Cmd::Search => {
                self.side = Some(Side::Search);
                self.search.focus = true;
                if let Some(s) = self.picked() {
                    self.search.query = s;
                }
            }
            Cmd::Find | Cmd::Replace => {
                self.find.open = true;
                self.find.focus = true;
                self.replace = cmd == Cmd::Replace;
                if let Some(s) = self.picked() {
                    self.find.query = if self.find.regex { regex::escape(&s) } else { s };
                }
            }
            Cmd::Bigger | Cmd::Smaller => {
                self.settings.font = (self.settings.font + if cmd == Cmd::Bigger { 1.0 } else { -1.0 }).clamp(7.0, 40.0);
                save("settings.json", &self.settings);
            }
            Cmd::NextSpace => self.go_space((self.space + 1) % self.spaces.len()),
            Cmd::PrevSpace => self.go_space((self.space + self.spaces.len() - 1) % self.spaces.len()),
            Cmd::NewNotebook => self.new_notebook(),
            Cmd::RunCell | Cmd::RunCellNext => self.run_cell(ctx, cmd == Cmd::RunCellNext),
            Cmd::NewProject => self.new_project(ctx),
            Cmd::Django => self.side = Some(Side::Django),
            Cmd::Tests => self.side = Some(Side::Tests),
            Cmd::TestAll => {
                self.side = Some(Side::Tests);
                self.test_run(Vec::new(), ctx);
            }
            Cmd::TestHere => self.test_here(ctx),
            Cmd::TestAgain => self.test_again(ctx),
            Cmd::TestFailed => self.test_failed(ctx),
            Cmd::Git => {
                self.side = Some(Side::Git);
                self.git.soon();
            }
            Cmd::GitPull => {
                self.side = Some(Side::Git);
                self.git_do(git_ui::Do::Pull, ctx);
            }
            Cmd::GitPush => {
                self.side = Some(Side::Git);
                self.git_do(git_ui::Do::Push, ctx);
            }
            Cmd::GitClone => self.open_clone(),
            Cmd::GitBranch => self.git_do(git_ui::Do::AskBranch(None), ctx),
            Cmd::CompareFile => self.compare_file(ctx),
            Cmd::NextChange | Cmd::PrevChange => self.go_change(cmd == Cmd::PrevChange),
            // (Stopped by the debugger, it's what goes on.)
            Cmd::Run if self.debug.stopped() == Some(crate::dap::Run::Site) => self.debug.go(crate::dap::Go::On),
            Cmd::Run => self.start_server(ctx),
            Cmd::Debug | Cmd::DebugTest | Cmd::Break | Cmd::Resume | Cmd::StepOver | Cmd::StepInto | Cmd::StepOut | Cmd::RunToHere | Cmd::Pause | Cmd::Watch => self.debug_run(cmd, ctx),
            Cmd::Stop => self.stop_server(),
            Cmd::Site => self.open_site(ctx),
            Cmd::Terminal => self.toggle_terminal(ctx),
            Cmd::Models => self.open_models(ctx),
            Cmd::Release => self.open_release(),
            Cmd::Hints | Cmd::Define | Cmd::Back | Cmd::References | Cmd::Rename | Cmd::Fixes | Cmd::Format | Cmd::NextWrong | Cmd::PrevWrong | Cmd::SetUpHints | Cmd::FormatOnSave => self.assist_run(cmd, ctx),
            Cmd::Act(a) => {
                if let Some(d) = self.docs.get_mut(self.active) {
                    d.with_text(false, |e| e.act(a));
                    if a == crate::actions::Act::SelectAll {
                        d.view.reveal = false;
                    }
                    self.refocus = true;
                }
            }
        }
    }

    /// The text selected, when it's within a line.
    fn picked(&self) -> Option<String> {
        let b = self.docs.get(self.active)?.text();
        Some(b.slice(b.caret().range())).filter(|s| !s.is_empty() && !s.contains('\n'))
    }

    fn incoming(&mut self, ctx: &egui::Context) {
        if let Some(Ok(v)) = self.files_rx.as_ref().map(|r| r.try_recv()) {
            self.files = v;
            self.files_rx = None;
        }
        while let Some(rx) = &self.search.rx {
            match rx.try_recv() {
                Ok(h) => self.search.hits.extend(h),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.search.rx = None;
                    self.search.done = true;
                }
            }
        }
        match self.pick.as_ref().map(|r| r.try_recv()) {
            None | Some(Err(TryRecvError::Empty)) => {}
            Some(Ok(Some(p))) => {
                self.pick = None;
                match p {
                    Pick::Folder(f) => self.open_folder(f, ctx),
                    Pick::File(f) => {
                        // (A file of a project, and nothing's open: all of the project.)
                        if self.folder.is_none()
                            && let Some(d) = f.ancestors().skip(1).find(|d| d.join("manage.py").is_file())
                        {
                            self.open_folder(d.into(), ctx);
                        }
                        self.open(&f);
                    }
                    Pick::Parent(f) => {
                        if let Some(n) = &mut self.clone {
                            n.parent = f;
                        } else if let Some(n) = &mut self.ide.new {
                            n.plan.parent = f;
                        }
                    }
                    Pick::Save(id, p) => {
                        if let Some(i) = self.pos(id) {
                            let d = &mut self.docs[i];
                            d.path = Some(p.clone());
                            d.s = Syntax::new(Lang::of(&p), &d.b.rope);
                            // (The dialog has asked about replacing.)
                            if self.save(id, true, ctx) && self.quitting {
                                self.quit(ctx);
                            }
                            self.dirs.clear();
                        }
                    }
                }
            }
            Some(_) => {
                self.pick = None;
                self.quitting = false;
            }
        }
        if self.checked.elapsed() > Duration::from_secs(1) && ctx.input(|i| i.focused) {
            self.checked = Instant::now();
            self.check_disk();
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        for p in dropped {
            if p.is_dir() { self.open_folder(p, ctx) } else { _ = self.open(&p) }
        }
    }

    /// Goes on closing: every unsaved tab saved, then the window.
    fn quit(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        while let Some(id) = self.docs.iter().find(|d| d.dirty()).map(|d| d.id) {
            if !self.save(id, false, ctx) {
                // (A name or an answer is waited for, or it failed.)
                self.quitting = self.pick.is_some() || self.ask.is_some();
                return;
            }
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.incoming(&ctx);
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.docs.iter().any(|d| d.dirty()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.ask = Some(Ask::Quit);
            } else if !self.left {
                self.save_session();
            }
        }
        let ed_id = |d: &Doc| d.nb.as_ref().map_or(Id::new(("text", d.id)), |n| n.cell().text_id());
        self.ide_news(&ctx);
        self.notebook_news();
        self.orm_news(&ctx);
        self.assist_news(&ctx);
        self.git_news(&ctx);
        self.tests_news(&ctx);
        self.debug_news(&ctx);
        if self.ask.is_none() && self.palette.is_none() {
            self.choices_keys(&ctx);
        }
        let blocked = self.ask.is_some() || self.assist.choices.is_some() || self.palette.is_some() || self.ide.new.is_some() || self.clone.is_some() || self.ide.release.is_some() || self.ide.orm.dialog();
        if !blocked {
            let in_text = self.docs.get(self.active).is_some_and(|d| ctx.memory(|m| m.has_focus(ed_id(d))));
            let focus = if in_text {
                keys::Focus::Text
            } else if ctx.memory(|m| m.has_focus(crate::term::id())) {
                keys::Focus::Terminal
            } else {
                keys::Focus::Field
            };
            let in_nb = !self.ide.orm.front && self.docs.get(self.active).is_some_and(|d| d.nb.is_some());
            let focus = if in_nb && focus == keys::Focus::Text { keys::Focus::Cell } else { focus };
            for cmd in keys::pressed(&ctx, focus) {
                self.run(cmd, &ctx);
            }
            if in_text && std::mem::take(&mut self.paste) {
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
        }
        // Ctrl and the wheel over the text.
        let turned = ctx.data(|d| d.get_temp::<f32>(crate::view::font_steps())).unwrap_or(0.0);
        if turned.abs() >= 1.0 {
            ctx.data_mut(|d| d.insert_temp(crate::view::font_steps(), turned.fract()));
            for _ in 0..turned.abs() as usize {
                self.run(if turned > 0.0 { Cmd::Bigger } else { Cmd::Smaller }, &ctx);
            }
        }
        let s = self.scheme();
        let back = egui::Frame::new().fill(c(s.back));
        egui::Panel::bottom("status").frame(back.inner_margin(egui::Margin { left: 10, right: 12, top: 2, bottom: 3 })).show_separator_line(false).show(ui, |ui| self.status(ui));
        let side = self.side.is_some();
        if side {
            look::without_lines(ui, |ui, own| {
                egui::Panel::left("side").resizable(true).default_size(270.0).min_size(210.0).show_separator_line(false).frame(back.inner_margin(egui::Margin { left: 6, right: 6, top: 6, bottom: 2 })).show(ui, |ui| {
                    ui.set_style(own);
                    let all = ui.max_rect();
                    self.side_icons(ui);
                    // The card, level with the sheet beside it.
                    let card = Rect::from_min_max(pos2(all.left(), all.top() + look::ROW_H), all.max);
                    ui.painter().rect_filled(card, look::SHEET_R, look::card(s));
                    let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(card.shrink(7.0)).layout(Layout::top_down(Align::Min)));
                    inner.set_clip_rect(card.shrink(1.0).intersect(ui.clip_rect()));
                    self.side_ui(&mut inner);
                    ui.advance_cursor_after_rect(card);
                });
            });
        }
        egui::CentralPanel::default().frame(back).show(ui, |ui| {
            let (row, sheet) = Self::places(ui.max_rect(), side);
            let mut lead = 0.0;
            if !side {
                // (The panel put away: its button and the menus come here.)
                let mut cmd = None;
                let r = ui.scope_builder(egui::UiBuilder::new().max_rect(Rect::from_min_size(pos2(sheet.left(), row.top()), vec2(200.0, look::ICON))).layout(Layout::left_to_right(Align::Min)), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if look::side_button(ui, false, t("Показать боковую панель   Ctrl+B", "Show the side panel   Ctrl+B")).clicked() {
                        cmd = Some(Cmd::SidePanel);
                    }
                    cmd = self.menus(ui).or(cmd);
                });
                lead = r.response.rect.width() + 12.0;
                if let Some(c) = cmd {
                    self.run(c, &ctx);
                }
            }
            self.spaces_ui(ui, row, sheet, lead);
            let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(sheet.shrink2(vec2(8.0, 7.0))).layout(Layout::top_down(Align::Min)));
            inner.set_clip_rect(sheet.shrink(1.0));
            self.sheet_ui(&mut inner);
        });
        self.new_ui(&ctx);
        self.clone_ui(&ctx);
        self.orm_dialogs(&ctx);
        self.release_ui(&ctx);
        self.choices_ui(&ctx);
        self.peek_ui(&ctx);
        self.break_ui(&ctx);
        self.palette_ui(&ctx);
        self.ask_ui(&ctx);
        if let Some((text, when)) = &self.note {
            if when.elapsed() > Duration::from_secs(6) {
                self.note = None;
            } else {
                egui::Area::new("note".into()).anchor(Align2::RIGHT_BOTTOM, [-14.0, -38.0]).order(egui::Order::Foreground).show(&ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| ui.label(text));
                });
                ctx.request_repaint_after(Duration::from_millis(500));
            }
        }
        ctx.request_repaint_after(Duration::from_secs(2));
    }

    /// What lies on the sheet: tabs, buttons, the text.
    fn sheet_ui(&mut self, ui: &mut Ui) {
        let s = self.scheme();
        self.tabs(ui);
        ui.add_space(3.0);
        self.toolbar(ui);
        self.bottom_ui(ui);
        if self.ide.orm.front {
            self.refocus = false;
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| self.orm_ui(ui));
            return;
        }
        if self.docs.get(self.active).is_none() {
            self.welcome(ui);
            return;
        }
        if self.find.open {
            self.find_ui(ui);
            ui.add_space(2.0);
        }
        let d = &mut self.docs[self.active];
        if d.differs {
            let mut take = false;
            ui.horizontal(|ui| {
                ui.colored_label(Color32::from_rgb(230, 150, 60), t("Файл изменён на диске другой программой.", "The file was changed on the disk by another program."));
                take = ui.button(t("Взять с диска", "Take the disk's")).clicked();
            });
            if take {
                self.reload(self.active);
                return;
            }
        }
        if self.docs[self.active].cmp.is_some() {
            self.refocus = false;
            self.compare_ui(ui);
            return;
        }
        self.conflicts_ui(ui);
        self.offer_ui(ui);
        let ctx = ui.ctx().clone();
        self.assist_keys(&ctx);
        let marks = self.marks();
        let mut tints = self.text_tints();
        let (signs, notes) = self.test_signs();
        let (dots, now, notes) = self.debug_marks(notes);
        tints.extend(notes.iter().filter(|n| n.bad && now.is_none_or(|x| x.0 != n.line)).map(|n| (n.line..n.line + 1, look::RED.gamma_multiply(0.10))));
        let test = self.test_at().and_then(|a| a.last().cloned());
        let d = &mut self.docs[self.active];
        if d.nb.is_some() {
            self.notebook_ui(ui);
            self.assist_text(&ctx);
            return;
        }
        self.find.update(&d.b, d.id);
        let id = Id::new(("text", d.id));
        if std::mem::take(&mut self.refocus) {
            ui.memory_mut(|m| m.request_focus(id));
        }
        let unit = d.unit.clone();
        let cx = Cx { scheme: s, font: self.settings.font, unit: &unit, tab: self.settings.tab.clamp(1, 8).max(if unit == "\t" { 4 } else { 1 }), find: &self.find, marks: &marks, fit: false, changes: &d.since.hunks, tints: &tints, signs: signs.as_deref(), notes: &notes, dots: dots.as_deref(), now };
        let Doc { b, s, view, .. } = d;
        let r = view.show(ui, id, &mut Ed { b, s, unit: &unit }, &cx);
        let lang = s.lang;
        let differs = !d.since.hunks.is_empty();
        let at = s.lang_at(b.rope.char_to_byte(b.caret().head));
        let known = self.assist.knows(at);
        let stopped = self.debug.stop().is_some();
        let chosen = crate::menu::text(&r, b, view, crate::menu::What { lang, known, file: d.path.is_some(), cell: false, differs, test, stops: dots.is_some(), stopped });
        let (sign, dot) = (view.sign.take(), view.dot.take());
        self.chosen(chosen, &ctx);
        if let Some(l) = sign {
            self.test_sign(l, &ctx);
        }
        if let Some((l, asked, at)) = dot {
            self.dot_hit(l, asked, at);
        }
        self.assist_text(&ctx);
    }

    /// From the text's menu.
    pub(crate) fn chosen(&mut self, w: Option<crate::menu::Chosen>, ctx: &egui::Context) {
        use crate::menu::Chosen;
        let Some(w) = w else { return };
        self.refocus = true;
        let path = self.docs.get(self.active).and_then(|d| d.path.clone());
        match w {
            Chosen::Cmd(c) => {
                if matches!(c, Cmd::Find | Cmd::Search | Cmd::Rename | Cmd::Fixes) {
                    self.refocus = false;
                }
                self.run(c, ctx);
            }
            Chosen::Paste => {
                self.paste = true;
            }
            Chosen::Done => {}
            Chosen::Show => _ = path.map(|p| crate::os::show(&p)),
            Chosen::CopyPath => _ = path.map(|p| ctx.copy_text(p.to_string_lossy().into_owned())),
        }
    }

    fn welcome(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.3);
            ui.label(RichText::new("Verstak").size(30.0).strong());
            ui.add_space(12.0);
            for cmd in [Cmd::NewProject, Cmd::GitClone, Cmd::OpenFolder, Cmd::OpenFile, Cmd::NewTab, Cmd::NewNotebook, Cmd::Commands] {
                let r = keys::ALL.iter().find(|r| r.0 == cmd).unwrap();
                if ui.add_sized([300.0, 28.0], egui::Button::new(keys::name(r)).shortcut_text(keys::keys(r))).clicked() {
                    self.run(cmd, &ctx);
                }
            }
        });
    }

    fn status(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            self.git_light(ui);
            self.server_light(ui);
            self.debug_light(ui);
            self.tests_light(ui);
            let Some(d) = self.docs.get(self.active).filter(|d| !self.ide.orm.front && d.cmp.is_none()) else { return };
            if let Some(p) = &d.path {
                let p = self.folder.as_ref().and_then(|f| p.strip_prefix(f).ok()).unwrap_or(p);
                ui.weak(p.to_string_lossy());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.assist_status(ui);
                let Some(d) = self.docs.get(self.active) else { return };
                ui.weak(if d.nb.is_some() { t("Блокнот", "Notebook") } else { d.s.lang.name() });
                ui.weak(if d.crlf { "CRLF" } else { "LF" });
                ui.weak(if d.unit == "\t" { t("Табуляция", "Tabs").into() } else { format!("{}: {}", t("Пробелы", "Spaces"), d.unit.len()) });
                let b = d.text();
                let k = b.caret();
                let l = b.line_of(k.head);
                let mut s = format!("{} {}, {} {}", t("Стр", "Ln"), l + 1, t("кол", "col"), k.head - b.line_start(l) + 1);
                if b.carets.len() > 1 {
                    s = format!("{}: {}", t("Курсоров", "Carets"), b.carets.len());
                } else if !k.empty() {
                    s += &format!(" ({})", k.range().len());
                }
                ui.weak(s);
            });
        });
    }

    fn find_ui(&mut self, ui: &mut Ui) {
        let Some(d) = self.docs.get_mut(self.active) else { return };
        let f = &mut self.find;
        // To the next match (or the one before); from where the caret is.
        let (mut go, mut near, mut put) = (None, false, None);
        let esc = ui.input(|i| i.key_pressed(Key::Escape)) && self.palette.is_none() && self.ask.is_none();
        let mut close = false;
        let (n, now) = match &mut d.nb {
            None => {
                f.update(&d.b, d.id);
                (f.found.len(), f.current(&d.b))
            }
            Some(nb) => nb.found(f),
        };
        ui.horizontal(|ui| {
            let color = if f.bad { Some(Color32::from_rgb(230, 90, 80)) } else { None };
            let r = ui.add(egui::TextEdit::singleline(&mut f.query).id(Id::new("find")).hint_text(t("Найти", "Find")).desired_width(280.0).text_color_opt(color));
            if std::mem::take(&mut f.focus) {
                r.request_focus();
                select_all(ui, r.id, &f.query);
            }
            close |= esc && (r.has_focus() || r.lost_focus());
            near = r.changed();
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                go = Some(ui.input(|i| i.modifiers.shift));
                r.request_focus();
            }
            ui.toggle_value(&mut f.case, "Aa").on_hover_text(t("Учитывать регистр", "Match case"));
            ui.toggle_value(&mut f.word, "ab|").on_hover_text(t("Слово целиком", "Whole word"));
            ui.toggle_value(&mut f.regex, ".*").on_hover_text(t("Регулярное выражение", "Regular expression"));
            for (name, back) in [("⏶", true), ("⏷", false)] {
                if ui.button(name).clicked() {
                    go = Some(back);
                }
            }
            if !f.query.is_empty() {
                ui.weak(match now {
                    Some(i) => format!("{} / {n}", i + 1),
                    None if n == 0 => t("нет совпадений", "no matches").into(),
                    None => n.to_string(),
                });
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| close |= look::cross(ui, None).clicked());
        });
        if self.replace {
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut f.with).id(Id::new("replace")).hint_text(t("Заменить на", "Replace with")).desired_width(280.0));
                close |= esc && (r.has_focus() || r.lost_focus());
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if enter {
                    r.request_focus();
                }
                if ui.button(t("Заменить", "Replace")).clicked() || enter {
                    put = Some(false);
                }
                if ui.button(t("Заменить все", "Replace all")).clicked() {
                    put = Some(true);
                }
            });
        }
        if near || go.is_some() || put.is_some() {
            match &mut d.nb {
                Some(nb) => nb.find(f, near, go, put),
                None => {
                    f.update(&d.b, d.id);
                    if near {
                        let at = d.b.caret().range().start;
                        d.b.set_caret(Caret::at(at));
                        f.go(&mut d.b, false);
                    }
                    if let Some(back) = go {
                        f.go(&mut d.b, back);
                    }
                    if let Some(all) = put {
                        f.replace(&mut d.b, all);
                    }
                    (d.view.reveal, d.view.center) = (true, true);
                }
            }
            ui.ctx().request_repaint();
        }
        if close {
            // (Not the text's, which gets the focus right now.)
            ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            f.open = false;
            self.refocus = true;
        }
    }

    fn side_ui(&mut self, ui: &mut Ui) {
        match (self.side, self.folder.clone()) {
            (_, None) => {
                ui.weak(t("Папка не открыта.", "No folder is open."));
                let ctx = ui.ctx().clone();
                if ui.button(t("Открыть папку…", "Open a folder…")).clicked() {
                    self.run(Cmd::OpenFolder, &ctx);
                }
                if ui.button(t("Новый проект Django…", "New Django project…")).clicked() {
                    self.run(Cmd::NewProject, &ctx);
                }
            }
            (Some(Side::Search), Some(f)) => self.search_ui(ui, f),
            (Some(Side::Django), Some(f)) => self.django_ui(ui, f),
            (Some(Side::Git), Some(_)) => self.git_ui(ui),
            (Some(Side::Tests), Some(_)) => self.tests_ui(ui),
            (_, Some(f)) => {
                let r = ui.add(egui::Label::new(RichText::new(f.file_name().unwrap_or_default().to_string_lossy()).strong()).sense(Sense::click())).on_hover_text(f.to_string_lossy());
                r.context_menu(|ui| self.entry_menu(ui, &f, true, true));
                // Another file is shown: the folders down to it open.
                let here = self.docs.get(self.active).and_then(|d| d.path.clone());
                let bring = here.is_some() && here != self.treed;
                if bring && let Some(p) = &here && p.starts_with(&f) {
                    self.expanded.extend(p.ancestors().skip(1).take_while(|d| *d != f).map(Path::to_path_buf));
                }
                self.treed = here;
                egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    self.tree(ui, &f, 0, bring);
                });
            }
        }
    }

    fn tree(&mut self, ui: &mut Ui, dir: &Path, depth: usize, bring: bool) {
        let old = self.dirs.get(dir).is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(2));
        if old {
            self.dirs.insert(dir.to_path_buf(), (Instant::now(), files::list(dir)));
        }
        let entries = self.dirs[dir].1.clone();
        let s = self.scheme();
        let here = self.docs.get(self.active).and_then(|d| d.path.clone());
        for e in entries {
            let col = c(if e.name.starts_with('.') || e.name == "node_modules" { s.weak } else { s.text });
            let col = self.git.colours.get(&e.path).map_or(col, |h| mix(col, git_ui::colour(*h), if e.dir { 0.4 } else { 0.6 }));
            let g = ui.painter().layout_no_wrap(e.name.clone(), FontId::proportional(13.0), col);
            let x = depth as f32 * 14.0;
            let (r, resp) = ui.allocate_exact_size(vec2((x + g.size().x + 40.0).max(ui.available_width()), 23.0), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &e.name));
            if bring && here.as_ref() == Some(&e.path) && !(ui.clip_rect().top() <= r.top() && r.bottom() <= ui.clip_rect().bottom()) {
                // (Not sideways: names would go out of sight.)
                ui.scroll_to_rect(Rect::from_x_y_ranges(ui.clip_rect().x_range(), r.y_range()), Some(Align::Center));
            }
            if ui.is_rect_visible(r) {
                let p = ui.painter();
                if here.as_ref() == Some(&e.path) {
                    p.rect_filled(r, 4.0, mix(look::card(s), c(s.select), 0.7));
                } else if resp.hovered() || resp.context_menu_opened() {
                    p.rect_filled(r, 4.0, mix(look::card(s), c(s.text), 0.07));
                }
                let at = pos2(r.left() + x + 12.0, r.center().y);
                if e.dir {
                    let k = 3.5;
                    let pts = if self.expanded.contains(&e.path) { vec![at + vec2(-k, -k / 2.0), at + vec2(0.0, k / 2.0), at + vec2(k, -k / 2.0)] } else { vec![at + vec2(-k / 2.0, -k), at + vec2(k / 2.0, 0.0), at + vec2(-k / 2.0, k)] };
                    p.add(egui::Shape::line(pts, Stroke::new(1.4, c(s.weak))));
                } else {
                    badge(p, at, &e.name, true, s);
                }
                p.galley(pos2(r.left() + x + 26.0, r.center().y - g.size().y / 2.0), g, col);
            }
            if resp.clicked() {
                if !e.dir {
                    self.open(&e.path);
                } else if !self.expanded.remove(&e.path) {
                    self.expanded.insert(e.path.clone());
                }
            }
            resp.context_menu(|ui| self.entry_menu(ui, &e.path, e.dir, false));
            if e.dir && self.expanded.contains(&e.path) {
                self.tree(ui, &e.path, depth + 1, bring);
            }
        }
    }

    fn entry_menu(&mut self, ui: &mut Ui, path: &Path, dir: bool, root: bool) {
        let at = if dir { path.to_path_buf() } else { path.parent().unwrap_or(path).to_path_buf() };
        let name = |at: PathBuf, folder, rename, text: String| Some(Ask::Name { at, folder, rename, text, fresh: true });
        if ui.button(t("Новый файл…", "New file…")).clicked() {
            self.ask = name(at.clone(), false, false, String::new());
        }
        if ui.button(t("Новая папка…", "New folder…")).clicked() {
            self.ask = name(at, true, false, String::new());
        }
        if !root {
            ui.separator();
            if ui.button(t("Переименовать…", "Rename…")).clicked() {
                self.ask = name(path.to_path_buf(), dir, true, path.file_name().unwrap_or_default().to_string_lossy().into_owned());
            }
            if ui.button(t("Удалить в корзину…", "Move to the trash…")).clicked() {
                self.ask = Some(Ask::Delete(path.to_path_buf()));
            }
        }
        ui.separator();
        if !dir && self.differs(path) && ui.button(t("Сравнить с последним коммитом", "Compare with the last commit")).clicked() && self.open(path) {
            let ctx = ui.ctx().clone();
            self.compare_file(&ctx);
        }
        if ui.button(t("Скопировать путь", "Copy the path")).clicked() {
            ui.ctx().copy_text(path.to_string_lossy().into_owned());
        }
        if ui.button(crate::os::show_name()).clicked() {
            crate::os::show(path);
        }
    }

    fn search_ui(&mut self, ui: &mut Ui, root: PathBuf) {
        let q = &mut self.search;
        let r = ui.add(egui::TextEdit::singleline(&mut q.query).id(Id::new("search")).hint_text(t("Искать в файлах, Enter", "Search in files, Enter")).desired_width(f32::INFINITY));
        if std::mem::take(&mut q.focus) {
            r.request_focus();
            select_all(ui, r.id, &q.query);
        }
        let mut go = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        ui.horizontal(|ui| {
            go |= ui.toggle_value(&mut q.case, "Aa").changed();
            go |= ui.toggle_value(&mut q.word, "ab|").changed();
            go |= ui.toggle_value(&mut q.regex, ".*").changed();
            if q.bad {
                ui.colored_label(Color32::from_rgb(230, 90, 80), t("ошибка в выражении", "bad expression"));
            } else if q.done || q.rx.is_some() {
                let more = if q.hits.len() >= files::MAX_HITS { "+" } else { "" };
                ui.weak(format!("{}{more}{}", q.hits.len(), if q.rx.is_some() { "…" } else { "" }));
            }
        });
        if go {
            q.hits.clear();
            q.done = false;
            q.now.fetch_add(1, Ordering::SeqCst);
            q.rx = None;
            q.bad = false;
            if !q.query.is_empty() {
                match pattern(&q.query, q.case, q.word, q.regex) {
                    Ok(re) => q.rx = Some(files::search(root.clone(), re, q.now.clone(), ui.ctx().clone())),
                    Err(_) => q.bad = true,
                }
            }
        }
        let s = themes::find(&self.settings.scheme).unwrap_or(&SCHEMES[0]);
        let mut open = None;
        // (File names between the matches are rows too.)
        let mut rows: Vec<(usize, bool)> = Vec::new();
        for (i, h) in q.hits.iter().enumerate() {
            if i == 0 || q.hits[i - 1].path != h.path {
                rows.push((i, true));
            }
            rows.push((i, false));
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, 22.0, rows.len(), |ui, range| {
            for (i, head) in &rows[range] {
                let h = &q.hits[*i];
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, if *head { h.path.to_string_lossy() } else { h.text.trim().into() }));
                let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
                if resp.hovered() {
                    p.rect_filled(r, 4.0, mix(look::card(s), c(s.text), 0.07));
                }
                if *head {
                    let name = h.path.strip_prefix(&root).unwrap_or(&h.path).to_string_lossy();
                    p.text(r.left_center() + vec2(4.0, 0.0), Align2::LEFT_CENTER, name, FontId::proportional(13.0), c(s.text));
                } else {
                    // The match with a little before it.
                    let chars: Vec<char> = h.text.chars().collect();
                    let lead = chars.iter().take_while(|c| c.is_whitespace()).count();
                    let from = h.from.saturating_sub(18).max(lead.min(h.from));
                    let part = |a: usize, z: usize| chars[a.min(chars.len())..z.min(chars.len())].iter().collect::<String>().replace('\t', " ");
                    let mut job = egui::text::LayoutJob::default();
                    let f = |col, bg| egui::TextFormat { font_id: FontId::monospace(12.0), color: col, background: bg, ..Default::default() };
                    job.append(&part(from, h.from), 0.0, f(c(s.weak), Color32::TRANSPARENT));
                    job.append(&part(h.from, h.to.min(h.from + 200)), 0.0, f(c(s.text), mix(look::card(s), c(s.accent), 0.35)));
                    job.append(&part(h.to, h.to + 120), 0.0, f(c(s.weak), Color32::TRANSPARENT));
                    let g = p.layout_job(job);
                    p.galley(pos2(r.left() + 16.0, r.center().y - g.size().y / 2.0), g, c(s.text));
                }
                if resp.clicked() {
                    open = Some(h.clone());
                }
            }
        });
        if let Some(h) = open {
            self.open_at(&h.path, h.line, h.from, h.to);
        }
    }

    fn palette_ui(&mut self, ctx: &egui::Context) {
        let Some(mut p) = self.palette.take() else { return };
        let (up, down, enter, esc) = ctx.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::ArrowUp), i.consume_key(Modifiers::NONE, Key::ArrowDown), i.consume_key(Modifiers::NONE, Key::Enter), i.consume_key(Modifiers::NONE, Key::Escape)));
        enum Row {
            Open(String),
            Run(Cmd),
            Scheme(&'static str),
        }
        let mut rows: Vec<(Row, String, String)> = Vec::new();
        let mut m = Matcher::new(Config::DEFAULT.match_paths());
        let mut buf = Vec::new();
        let line = p.query.strip_prefix(':').map(|l| l.trim().parse::<usize>().ok());
        if let Some(q) = p.query.strip_prefix('>') {
            let pat = Pattern::parse(q.trim(), CaseMatching::Ignore, Normalization::Smart);
            let cmds = keys::ALL.iter().filter(|r| r.0 != Cmd::Commands).map(|r| (Row::Run(r.0), keys::name(r).to_string(), keys::keys(r)));
            let looks = SCHEMES.iter().map(|s| (Row::Scheme(s.id), format!("{}: {}", t("Тема", "Theme"), s.name), String::new()));
            let mut v: Vec<_> = cmds.chain(looks).filter_map(|r| Some((pat.score(Utf32Str::new(&r.1, &mut buf), &mut m)?, r))).collect();
            v.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
            rows.extend(v.into_iter().map(|(_, r)| r));
        } else if line.is_none() {
            let pat = Pattern::parse(p.query.trim(), CaseMatching::Smart, Normalization::Smart);
            let mut v: Vec<(u32, &String)> = self.files.iter().filter_map(|f| Some((pat.score(Utf32Str::new(f, &mut buf), &mut m)?, f))).collect();
            v.sort_by_key(|(s, f)| (std::cmp::Reverse(*s), f.len()));
            rows.extend(v.into_iter().take(100).map(|(_, f)| {
                let (dir, name) = f.rsplit_once(std::path::MAIN_SEPARATOR).unwrap_or(("", f));
                (Row::Open(f.clone()), name.to_string(), dir.to_string())
            }));
        }
        let was = p.query.clone();
        let n = rows.len();
        if n > 0 {
            p.sel = (p.sel.min(n - 1) + n + down as usize - up as usize) % n;
        }
        let mut chosen = enter.then_some(p.sel);
        let s = self.scheme();
        let width = 620.0f32.min(ctx.content_rect().width() - 40.0);
        let area = egui::Area::new("palette".into()).anchor(Align2::CENTER_TOP, [0.0, 50.0]).order(egui::Order::Foreground).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(width);
                let hint = if self.folder.is_some() { t("Имя файла; > — команда; : — строка", "File name; > command; : line") } else { t("> — команда; : — строка", "> command; : line") };
                let r = ui.add(egui::TextEdit::singleline(&mut p.query).id(Id::new("palette-query")).hint_text(hint).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(8, 6)));
                if std::mem::take(&mut p.fresh) {
                    r.request_focus();
                    let mut st = egui::TextEdit::load_state(ui.ctx(), r.id).unwrap_or_default();
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(p.query.chars().count()))));
                    st.store(ui.ctx(), r.id);
                } else if !r.has_focus() {
                    r.request_focus();
                }
                ui.add_space(4.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                    for (i, (_, name, more)) in rows.iter().enumerate() {
                        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
                        if i == p.sel {
                            ui.painter().rect_filled(r, 4.0, c(s.select));
                            if up || down {
                                resp.scroll_to_me(None);
                            }
                        } else if resp.hovered() {
                            ui.painter().rect_filled(r, 4.0, c(s.surface));
                        }
                        ui.painter().text(r.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, name, FontId::proportional(14.0), c(s.text));
                        ui.painter().text(r.right_center() - vec2(8.0, 0.0), Align2::RIGHT_CENTER, more, FontId::proportional(12.0), c(s.weak));
                        if resp.clicked() {
                            chosen = Some(i);
                        }
                    }
                });
            });
        });
        if p.query != was {
            p.sel = 0;
        }
        let away = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|q| !area.response.rect.contains(q)));
        if esc || away {
            self.refocus = true;
            return;
        }
        let Some(i) = chosen else {
            self.palette = Some(p);
            return;
        };
        self.refocus = true;
        if let Some(l) = line {
            if let (Some(l), Some(d)) = (l, self.docs.get_mut(self.active)) {
                d.with_text(true, |e| {
                    let l = l.clamp(1, e.b.lines()) - 1;
                    e.b.set_caret(Caret::at(e.b.line_indent(l)));
                });
            }
            return;
        }
        match rows.into_iter().nth(i).map(|r| r.0) {
            Some(Row::Open(f)) => {
                if let Some(root) = &self.folder {
                    let p = root.join(f);
                    self.open(&p);
                }
            }
            Some(Row::Run(cmd)) => self.run(cmd, ctx),
            Some(Row::Scheme(id)) => {
                self.settings.scheme = id.into();
                self.look(ctx);
                save("settings.json", &self.settings);
            }
            None => {}
        }
    }

    fn ask_ui(&mut self, ctx: &egui::Context) {
        let Some(mut ask) = self.ask.take() else { return };
        #[derive(PartialEq)]
        enum Did {
            Wait,
            Cancel,
            Yes,
            No,
        }
        let mut did = Did::Wait;
        let branch = matches!(ask, Ask::Branch { .. });
        let name = |id: &u64| self.pos(*id).map(|i| self.docs[i].name()).unwrap_or_default();
        let modal = egui::Modal::new("ask".into()).show(ctx, |ui| {
            ui.set_width(400.0);
            let (text, yes, no) = match &mut ask {
                Ask::Word { was, text, fresh } => {
                    ui.label(format!("{} «{was}»", t("Переименовать везде", "Rename everywhere")));
                    let r = ui.add(egui::TextEdit::singleline(text).id(Id::new("name")).desired_width(f32::INFINITY));
                    if std::mem::take(fresh) {
                        r.request_focus();
                        select_all(ui, r.id, text);
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        did = Did::Yes;
                    }
                    (String::new(), t("Переименовать", "Rename"), None)
                }
                Ask::Space { name, color, fresh, .. } => {
                    ui.label(t("Имя пространства", "The workspace's name"));
                    let r = ui.add(egui::TextEdit::singleline(name).id(Id::new("name")).desired_width(f32::INFINITY));
                    if std::mem::take(fresh) {
                        r.request_focus();
                        select_all(ui, r.id, name);
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        did = Did::Yes;
                    }
                    ui.add_space(4.0);
                    *color = tabs::colours(ui, *color).unwrap_or(*color);
                    (String::new(), t("Готово", "Done"), None)
                }
                Ask::Close(id) => (format!("{} «{}»?", t("Сохранить изменения в", "Save the changes to"), name(id)), t("Сохранить", "Save"), Some(t("Не сохранять", "Don't save"))),
                Ask::Quit => {
                    let v: Vec<String> = self.docs.iter().filter(|d| d.dirty()).map(Doc::name).collect();
                    (format!("{}: {}", t("Не сохранены", "Not saved"), v.join(", ")), t("Сохранить и выйти", "Save and quit"), Some(t("Выйти без сохранения", "Quit without saving")))
                }
                Ask::Overwrite(id) => (format!("«{}» {}", name(id), t("изменён на диске другой программой.", "was changed on the disk by another program.")), t("Записать моё", "Write mine"), Some(t("Взять с диска", "Take the disk's"))),
                Ask::Delete(p) => (format!("{} «{}»?", t("Удалить в корзину", "Move to the trash"), p.file_name().unwrap_or_default().to_string_lossy()), t("Удалить", "Delete"), None),
                Ask::Name { folder, rename, text, fresh, .. } => {
                    ui.label(match (*rename, *folder) {
                        (true, _) => t("Новое имя", "New name"),
                        (_, true) => t("Новая папка", "New folder"),
                        _ => t("Новый файл", "New file"),
                    });
                    let r = ui.add(egui::TextEdit::singleline(text).id(Id::new("name")).desired_width(f32::INFINITY));
                    if std::mem::take(fresh) {
                        r.request_focus();
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        did = Did::Yes;
                    }
                    (String::new(), t("Готово", "Done"), None)
                }
                Ask::Discard(f) => {
                    let what = if let [f] = &f[..] { format!("«{}»", f.path) } else { format!("{}: {}", t("файлы", "files"), f.len()) };
                    (format!("{} {what}? {}", t("Вернуть к последнему коммиту", "Back to the last commit:"), t("Нынешнее содержимое попадёт в корзину.", "What's in there now goes to the trash.")), t("Вернуть", "Restore"), None)
                }
                Ask::Branch { text, fresh, .. } | Ask::Remote { url: text, fresh } => {
                    ui.label(if branch { t("Имя новой ветки", "The new branch's name") } else { t("Адрес пустого репозитория на сервере (GitHub, GitLab…)", "The address of an empty repository on the server (GitHub, GitLab…)") });
                    let r = ui.add(egui::TextEdit::singleline(text).id(Id::new("name")).hint_text(if branch { "" } else { "git@github.com:me/site.git" }).desired_width(f32::INFINITY));
                    if std::mem::take(fresh) {
                        r.request_focus();
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        did = Did::Yes;
                    }
                    let as_is = crate::git::branch_name(text);
                    if branch && !as_is.is_empty() && as_is != text.trim() {
                        ui.weak(format!("{}: {as_is}", t("Получится", "It'll be")));
                    }
                    (String::new(), if branch { t("Создать и перейти", "Create and switch") } else { t("Отправить", "Push") }, None)
                }
            };
            if !text.is_empty() {
                ui.label(text);
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button(yes).clicked() {
                    did = Did::Yes;
                }
                if no.is_some_and(|n| ui.button(n).clicked()) {
                    did = Did::No;
                }
                if ui.button(t("Отмена", "Cancel")).clicked() {
                    did = Did::Cancel;
                }
            });
        });
        if did == Did::Wait && modal.should_close() {
            did = Did::Cancel;
        }
        if did == Did::Wait {
            self.ask = Some(ask);
            return;
        }
        self.refocus = true;
        match (ask, did) {
            (_, Did::Cancel) => self.quitting = false,
            (Ask::Word { was, text, .. }, _) => self.rename_to(&was, text.trim()),
            (Ask::Space { id, name, color, .. }, _) => {
                if let Some(s) = self.spaces.iter_mut().find(|s| s.id == id) {
                    (s.name, s.color) = (name.trim().into(), color);
                }
            }
            (Ask::Close(id), Did::Yes) => {
                if self.save(id, false, ctx) {
                    self.close(id, true);
                }
            }
            (Ask::Close(id), _) => self.close(id, true),
            (Ask::Quit, Did::Yes) => self.quit(ctx),
            (Ask::Quit, _) => {
                self.save_session();
                // (Dropped on purpose; the files stay as they were.)
                self.docs.clear();
                self.active = tabs::NONE;
                self.left = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            (Ask::Overwrite(id), Did::Yes) => {
                if self.save(id, true, ctx) && self.quitting {
                    self.quit(ctx);
                }
            }
            (Ask::Overwrite(id), _) => {
                if let Some(i) = self.pos(id) {
                    self.reload(i);
                }
                if self.quitting {
                    self.quit(ctx);
                }
            }
            (Ask::Delete(p), _) => {
                if let Err(e) = trash::delete(&p) {
                    self.say(e.to_string());
                }
                self.dirs.clear();
            }
            (Ask::Name { at, folder, rename, text, .. }, _) => self.name_it(at, folder, rename, text.trim()),
            (Ask::Discard(f), _) => self.git_do(git_ui::Do::Discard(f), ctx),
            (Ask::Branch { from, text, .. }, _) => self.git_do(git_ui::Do::Branch(text, from), ctx),
            (Ask::Remote { url, .. }, _) => {
                if !url.trim().is_empty() {
                    self.git_do(git_ui::Do::Remote(url.trim().into()), ctx);
                }
            }
        }
    }

    fn name_it(&mut self, at: PathBuf, folder: bool, rename: bool, name: &str) {
        if name.is_empty() {
            return;
        }
        let to = if rename { at.with_file_name(name) } else { at.join(name) };
        if to == at {
            return;
        }
        if to.exists() {
            self.say(format!("«{name}» {}", t("уже есть", "is already there")));
            return;
        }
        let done = if rename {
            std::fs::rename(&at, &to)
        } else if folder {
            std::fs::create_dir_all(&to)
        } else {
            // (`a/b.css` makes the folder too.)
            to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::File::create_new(&to).map(|_| ()))
        };
        self.dirs.clear();
        match done {
            Err(e) => self.say(e.to_string()),
            Ok(()) if rename => {
                for d in &mut self.docs {
                    if let Some(p) = d.path.as_ref().and_then(|p| p.strip_prefix(&at).ok()) {
                        let p = if p.as_os_str().is_empty() { to.clone() } else { to.join(p) };
                        d.s = Syntax::new(Lang::of(&p), &d.b.rope);
                        d.path = Some(p);
                    }
                }
            }
            Ok(()) => {
                self.expanded.insert(at);
                if folder { _ = self.expanded.insert(to) } else { _ = self.open(&to) }
            }
        }
    }
}

fn select_all(ui: &Ui, id: Id, text: &str) {
    let mut st = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0usize), egui::text::CCursor::new(text.chars().count()))));
    st.store(ui.ctx(), id);
}

/// A file's kind: its letters in its colour.
fn badge(p: &egui::Painter, at: egui::Pos2, name: &str, _tree: bool, s: &Scheme) {
    let ext = name.rsplit_once('.').map_or("", |x| x.1).to_lowercase();
    let (text, col) = match ext.as_str() {
        "html" | "htm" => ("<>", [227, 98, 52]),
        "css" | "scss" | "less" => ("#", [80, 150, 240]),
        "js" | "mjs" | "cjs" => ("JS", [214, 184, 50]),
        "jsx" | "tsx" => ("⚛", [70, 180, 210]),
        "ts" | "mts" | "cts" => ("TS", [70, 135, 210]),
        "json" | "jsonc" => ("{}", [170, 160, 80]),
        "py" => ("Py", [90, 150, 210]),
        "vue" => ("V", [65, 184, 131]),
        "svelte" => ("S", [255, 90, 40]),
        "md" => ("M", [120, 150, 180]),
        "ipynb" => ("[ ]", [38, 166, 154]),
        "svg" | "png" | "jpg" | "jpeg" | "webp" | "gif" | "ico" => ("▣", [160, 116, 196]),
        _ => ("≡", s.weak),
    };
    p.text(at, Align2::CENTER_CENTER, text, FontId::proportional(11.0), c(col));
}

/// A touchpad gives points, too few of them: more, as in zapros. (The
/// wheel's lines stay as they are, and so does zooming.)
fn quicken(raw: &mut egui::RawInput) {
    for e in &mut raw.events {
        if let egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, modifiers, .. } = e
            && !modifiers.command
        {
            *delta *= 3.0;
        }
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, _: &egui::Context, raw: &mut egui::RawInput) {
        quicken(raw);
    }

    /// Nothing started here is left running.
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.ide = ide::Ide::default();
        self.assist = assist::Assist::default();
        self.git = git_ui::Git::default();
        self.tests = testing_ui::Tests::default();
        self.stop_debugging();
        self.clone = None;
        self.docs.clear();
        self.active = tabs::NONE;
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        if !cfg!(test) {
            const LEAST: Duration = Duration::from_millis(6);
            std::thread::sleep(LEAST.saturating_sub(self.frame.elapsed()));
            self.frame = Instant::now();
        }
        self.show(ui);
    }
}
