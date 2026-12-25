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

#[path = "ide.rs"]
pub mod ide;
#[path = "orm.rs"]
pub mod orm;
#[path = "release_ui.rs"]
pub mod release_ui;

use crate::actions::{Ed, Find, indent_of, pattern};
use crate::buffer::{Buffer, Caret};
use crate::files::{self, Entry, Hit};
use crate::keys::{self, Cmd};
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
}

impl Default for Settings {
    fn default() -> Self {
        Settings { scheme: "darcula".into(), font: 14.0, scale: 1.0, tab: 2 }
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Session {
    folder: Option<PathBuf>,
    /// The files open and where the caret was.
    open: Vec<(PathBuf, usize)>,
    active: usize,
    expanded: Vec<PathBuf>,
    side_hidden: bool,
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
        self.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| t("Без имени", "Untitled").into())
    }
    pub fn ed(&mut self) -> Ed<'_> {
        Ed { b: &mut self.b, s: &mut self.s, unit: &self.unit }
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Side {
    Files,
    Search,
    Django,
}

enum Ask {
    Close(u64),
    Quit,
    Overwrite(u64),
    Delete(PathBuf),
    /// A new file or folder in the folder, or a new name for the path.
    Name { at: PathBuf, folder: bool, rename: bool, text: String, fresh: bool },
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
    pub active: usize,
    next: u64,
    pub folder: Option<PathBuf>,
    expanded: HashSet<PathBuf>,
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
}

impl App {
    pub fn new(ctx: &egui::Context, args: Vec<PathBuf>) -> Self {
        let settings: Settings = load("settings.json");
        let session: Session = load("session.json");
        crate::fonts::set(ctx);
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let mut a = App {
            settings,
            docs: Vec::new(),
            active: 0,
            next: 1,
            folder: None,
            expanded: HashSet::new(),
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
        };
        a.look(ctx);
        let folder = args.iter().find(|p| p.is_dir()).cloned();
        if args.is_empty() || (folder.is_some() && folder == session.folder) {
            if let Some(f) = session.folder.filter(|f| f.is_dir()) {
                a.open_folder(f, ctx);
            }
            a.expanded.extend(session.expanded);
            for (p, at) in session.open {
                if p.is_file() {
                    a.open(&p);
                    if let Some(d) = a.docs.last_mut().filter(|d| d.path.as_ref() == Some(&p)) {
                        d.b.set_caret(Caret::at(at));
                        d.view.reveal = true;
                        d.view.center = true;
                    }
                }
            }
            a.active = session.active.min(a.docs.len().saturating_sub(1));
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
    }

    fn say(&mut self, s: impl Into<String>) {
        self.note = Some((s.into(), Instant::now()));
    }

    fn save_session(&self) {
        save(
            "session.json",
            &Session {
                folder: self.folder.clone(),
                open: self.docs.iter().filter_map(|d| Some((d.path.clone()?, d.b.caret().head))).collect(),
                active: self.docs.iter().take(self.active).filter(|d| d.path.is_some()).count(),
                expanded: self.expanded.iter().cloned().collect(),
                side_hidden: self.side.is_none(),
            },
        );
    }

    fn open_folder(&mut self, f: PathBuf, ctx: &egui::Context) {
        let f = f.canonicalize().unwrap_or(f);
        self.branch = files::branch(&f);
        self.files_rx = Some(files::all(f.clone(), ctx.clone()));
        self.files.clear();
        self.dirs.clear();
        self.expanded.clear();
        self.search.hits.clear();
        self.ide.moved(&f);
        self.folder = Some(f);
        self.side.get_or_insert(Side::Files);
    }

    #[cfg(test)]
    pub fn open_for_test(&mut self, f: &Path) {
        self.open_folder(f.into(), &egui::Context::default());
    }

    fn add(&mut self, path: Option<PathBuf>, t: files::Text) {
        let b = Buffer::new(&t.text);
        let s = Syntax::new(path.as_deref().map_or(Lang::Plain, Lang::of), &b.rope);
        let unit = indent_of(&b, &" ".repeat(self.settings.tab.clamp(1, 8)));
        self.docs.push(Doc { id: self.next, path, b, s, view: View::default(), unit, crlf: t.crlf, time: t.time, differs: false });
        self.next += 1;
        self.active = self.docs.len() - 1;
        self.ide.orm.front = false;
        self.refocus = true;
    }

    fn blank(&mut self) {
        self.add(None, files::Text { text: String::new(), crlf: false, time: None });
    }

    pub fn open(&mut self, path: &Path) -> bool {
        let path = path.canonicalize().unwrap_or(path.to_path_buf());
        self.refocus = true;
        self.ide.orm.front = false;
        if let Some(i) = self.docs.iter().position(|d| d.path.as_ref() == Some(&path)) {
            self.active = i;
            return true;
        }
        match files::read(&path) {
            Ok(t) => {
                // (An untouched empty tab gives its place.)
                if self.docs.len() == 1 && self.docs[0].path.is_none() && !self.docs[0].b.dirty() && self.docs[0].b.len() == 0 {
                    self.docs.clear();
                }
                self.add(Some(path), t);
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
            let s = d.b.line_start(line.min(d.b.lines() - 1));
            d.b.set_caret(Caret { anchor: s + from, head: s + to });
            d.view.reveal = true;
            d.view.center = true;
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
        match files::write(&p, &d.b.rope.to_string(), d.crlf) {
            Ok(time) => {
                d.time = time;
                d.differs = false;
                d.b.mark_saved();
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
        if !force && self.docs[i].b.dirty() {
            self.active = i;
            self.ask = Some(Ask::Close(id));
            return;
        }
        self.docs.remove(i);
        if self.active > i || self.active >= self.docs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.refocus = true;
    }

    fn reload(&mut self, i: usize) {
        let d = &mut self.docs[i];
        let Some(Ok(t)) = d.path.as_ref().map(|p| files::read(p)) else { return };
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
                if d.b.dirty() { d.differs = true } else { self.reload(i) }
            }
        }
        if let Some(f) = &self.folder {
            self.branch = files::branch(f);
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
        let mut d = rfd::FileDialog::new();
        if let Some(p) = self.docs[i].path.as_ref().and_then(|p| p.parent()).or(self.folder.as_deref()) {
            d = d.set_directory(p);
        }
        d = d.set_file_name(if self.docs[i].path.is_some() { self.docs[i].name() } else { "index.html".into() });
        self.dialog(ctx, move || d.save_file().map(|p| Pick::Save(id, p)));
    }

    fn run(&mut self, cmd: Cmd, ctx: &egui::Context) {
        let dir = self.folder.clone();
        match cmd {
            Cmd::OpenFolder => self.dialog(ctx, move || rfd::FileDialog::new().set_directory(dir.unwrap_or_default()).pick_folder().map(Pick::Folder)),
            Cmd::OpenFile => self.dialog(ctx, move || rfd::FileDialog::new().set_directory(dir.unwrap_or_default()).pick_file().map(Pick::File)),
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
                if let Some(d) = self.docs.get(self.active) {
                    self.save(d.id, false, ctx);
                }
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
                let n = self.docs.len().max(1);
                self.ide.orm.front = false;
                self.active = (self.active + if cmd == Cmd::NextTab { 1 } else { n - 1 }) % n;
                self.refocus = true;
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
            Cmd::NewProject => self.new_project(ctx),
            Cmd::Django => self.side = Some(Side::Django),
            Cmd::Run => self.start_server(ctx),
            Cmd::Stop => self.stop_server(),
            Cmd::Site => self.open_site(ctx),
            Cmd::Terminal => self.toggle_terminal(ctx),
            Cmd::Models => self.open_models(ctx),
            Cmd::Release => self.open_release(),
            Cmd::Act(a) => {
                if let Some(d) = self.docs.get_mut(self.active) {
                    d.ed().act(a);
                    d.view.reveal = a != crate::actions::Act::SelectAll;
                    self.refocus = true;
                }
            }
        }
    }

    /// The text selected, when it's within a line.
    fn picked(&self) -> Option<String> {
        let b = &self.docs.get(self.active)?.b;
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
                    Pick::File(f) => _ = self.open(&f),
                    Pick::Parent(f) => {
                        if let Some(n) = &mut self.ide.new {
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
        while let Some(id) = self.docs.iter().find(|d| d.b.dirty()).map(|d| d.id) {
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
            if self.docs.iter().any(|d| d.b.dirty()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.ask = Some(Ask::Quit);
            } else if !self.left {
                self.save_session();
            }
        }
        let ed_id = |d: &Doc| Id::new(("text", d.id));
        self.ide_news(&ctx);
        self.orm_news(&ctx);
        let blocked = self.ask.is_some() || self.palette.is_some() || self.ide.new.is_some() || self.ide.release.is_some() || self.ide.orm.dialog();
        if !blocked {
            let in_text = self.docs.get(self.active).is_some_and(|d| ctx.memory(|m| m.has_focus(ed_id(d))));
            let focus = if in_text {
                keys::Focus::Text
            } else if ctx.memory(|m| m.has_focus(crate::term::id())) {
                keys::Focus::Terminal
            } else {
                keys::Focus::Field
            };
            for cmd in keys::pressed(&ctx, focus) {
                self.run(cmd, &ctx);
            }
        }
        let s = self.scheme();
        let back = egui::Frame::new().fill(c(s.back)).inner_margin(egui::Margin::symmetric(8, 4));
        egui::Panel::bottom("status").frame(back).show_separator_line(false).show(ui, |ui| self.status(ui));
        self.bottom_ui(ui);
        if self.side.is_some() {
            egui::Panel::left("side").resizable(true).default_size(250.0).frame(back.inner_margin(egui::Margin::symmetric(6, 6))).show(ui, |ui| self.side_ui(ui));
        }
        egui::Panel::top("tabs").frame(egui::Frame::new().fill(c(s.back))).show_separator_line(false).show(ui, |ui| self.tabs(ui));
        if self.find.open && !self.docs.is_empty() && !self.ide.orm.front {
            egui::Panel::top("find").frame(egui::Frame::new().fill(c(s.bg)).inner_margin(6.0)).show(ui, |ui| self.find_ui(ui));
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(c(s.field))).show(ui, |ui| {
            if self.ide.orm.front {
                self.refocus = false;
                self.orm_ui(ui);
                return;
            }
            let Some(d) = self.docs.get_mut(self.active) else {
                self.welcome(ui);
                return;
            };
            if d.differs {
                let mut take = false;
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui.colored_label(Color32::from_rgb(230, 150, 60), t("Файл изменён на диске другой программой.", "The file was changed on the disk by another program."));
                    take = ui.button(t("Взять с диска", "Take the disk's")).clicked();
                });
                if take {
                    self.reload(self.active);
                    return;
                }
            }
            self.find.update(&d.b, d.id);
            let id = ed_id(d);
            if std::mem::take(&mut self.refocus) {
                ui.memory_mut(|m| m.request_focus(id));
            }
            let unit = d.unit.clone();
            let cx = Cx { scheme: s, font: self.settings.font, unit: &unit, tab: self.settings.tab.clamp(1, 8).max(if unit == "\t" { 4 } else { 1 }), find: &self.find };
            let Doc { b, s, view, .. } = d;
            view.show(ui, id, &mut Ed { b, s, unit: &unit }, &cx);
        });
        self.new_ui(&ctx);
        self.orm_dialogs(&ctx);
        self.release_ui(&ctx);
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

    fn welcome(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.3);
            ui.label(RichText::new("Verstak").size(30.0).strong());
            ui.add_space(12.0);
            for cmd in [Cmd::NewProject, Cmd::OpenFolder, Cmd::QuickOpen, Cmd::NewTab, Cmd::Commands] {
                let r = keys::ALL.iter().find(|r| r.0 == cmd).unwrap();
                if ui.add_sized([300.0, 28.0], egui::Button::new(keys::name(r)).shortcut_text(keys::keys(r))).clicked() {
                    self.run(cmd, &ctx);
                }
            }
        });
    }

    fn status(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if let Some(b) = &self.branch {
                ui.weak(format!("git: {b}"));
                ui.separator();
            }
            self.server_light(ui);
            let Some(d) = self.docs.get(self.active) else { return };
            if let Some(p) = &d.path {
                let p = self.folder.as_ref().and_then(|f| p.strip_prefix(f).ok()).unwrap_or(p);
                ui.weak(p.to_string_lossy());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.weak(d.s.lang.name());
                ui.weak(if d.crlf { "CRLF" } else { "LF" });
                ui.weak(if d.unit == "\t" { t("Табуляция", "Tabs").into() } else { format!("{}: {}", t("Пробелы", "Spaces"), d.unit.len()) });
                let k = d.b.caret();
                let l = d.b.line_of(k.head);
                let mut s = format!("{} {}, {} {}", t("Стр", "Ln"), l + 1, t("кол", "col"), k.head - d.b.line_start(l) + 1);
                if d.b.carets.len() > 1 {
                    s = format!("{}: {}", t("Курсоров", "Carets"), d.b.carets.len());
                } else if !k.empty() {
                    s += &format!(" ({})", k.range().len());
                }
                ui.weak(s);
            });
        });
    }

    fn tabs(&mut self, ui: &mut Ui) {
        let s = self.scheme();
        let (mut close, mut pick) = (None, None);
        egui::ScrollArea::horizontal().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 1.0;
                if self.ide.orm.open {
                    let r = ui.add_sized([96.0, 32.0], egui::Button::selectable(self.ide.orm.front, t("Модели", "Models")));
                    if r.middle_clicked() {
                        self.ide.orm = orm::Orm::default();
                    } else if r.clicked() {
                        self.ide.orm.front = true;
                    }
                }
                for (i, d) in self.docs.iter().enumerate() {
                    let on = i == self.active && !self.ide.orm.front;
                    let col = c(if on { s.text } else { s.weak });
                    let g = ui.painter().layout_no_wrap(d.name(), FontId::proportional(13.0), col);
                    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 58.0, 32.0), Sense::click());
                    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, d.name()));
                    let p = ui.painter();
                    if on || resp.hovered() {
                        p.rect_filled(r, 0.0, if on { c(s.field) } else { mix(c(s.back), c(s.text), 0.05) });
                    }
                    if on {
                        p.rect_filled(Rect::from_min_size(r.min, vec2(r.width(), 2.0)), 0.0, c(s.accent));
                    }
                    badge(p, pos2(r.left() + 16.0, r.center().y), &d.name(), false, s);
                    p.galley(pos2(r.left() + 30.0, r.center().y - g.size().y / 2.0), g, col);
                    let x = Rect::from_center_size(pos2(r.right() - 14.0, r.center().y), vec2(18.0, 18.0));
                    let xr = ui.interact(x, resp.id.with("x"), Sense::click());
                    if xr.hovered() {
                        ui.painter().rect_filled(x, 4.0, c(s.surface));
                    }
                    if d.b.dirty() && !xr.hovered() {
                        ui.painter().circle_filled(x.center(), 4.0, c(s.accent));
                    } else if on || resp.hovered() || xr.hovered() {
                        let st = Stroke::new(1.3, c(s.weak));
                        ui.painter().line_segment([x.center() - vec2(4.0, 4.0), x.center() + vec2(4.0, 4.0)], st);
                        ui.painter().line_segment([x.center() + vec2(-4.0, 4.0), x.center() + vec2(4.0, -4.0)], st);
                    }
                    if xr.clicked() || resp.middle_clicked() {
                        close = Some(d.id);
                    } else if resp.clicked() {
                        pick = Some(i);
                    }
                    if let Some(p) = &d.path {
                        resp.on_hover_text(p.to_string_lossy());
                    }
                }
            });
        });
        if let Some(i) = pick {
            self.active = i;
            self.ide.orm.front = false;
            self.refocus = true;
        }
        if let Some(id) = close {
            self.close(id, false);
        }
    }

    fn find_ui(&mut self, ui: &mut Ui) {
        let Some(d) = self.docs.get_mut(self.active) else { return };
        let f = &mut self.find;
        let mut moved = false;
        let esc = ui.input(|i| i.key_pressed(Key::Escape)) && self.palette.is_none() && self.ask.is_none();
        let mut close = false;
        ui.horizontal(|ui| {
            let color = if f.bad { Some(Color32::from_rgb(230, 90, 80)) } else { None };
            let r = ui.add(egui::TextEdit::singleline(&mut f.query).id(Id::new("find")).hint_text(t("Найти", "Find")).desired_width(280.0).text_color_opt(color));
            if std::mem::take(&mut f.focus) {
                r.request_focus();
                select_all(ui, r.id, &f.query);
            }
            close |= esc && (r.has_focus() || r.lost_focus());
            if r.changed() {
                // The nearest match from where the caret is.
                f.update(&d.b, d.id);
                let at = d.b.caret().range().start;
                d.b.set_caret(Caret::at(at));
                f.go(&mut d.b, false);
                moved = true;
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                f.go(&mut d.b, ui.input(|i| i.modifiers.shift));
                moved = true;
                r.request_focus();
            }
            ui.toggle_value(&mut f.case, "Aa").on_hover_text(t("Учитывать регистр", "Match case"));
            ui.toggle_value(&mut f.word, "ab|").on_hover_text(t("Слово целиком", "Whole word"));
            ui.toggle_value(&mut f.regex, ".*").on_hover_text(t("Регулярное выражение", "Regular expression"));
            if ui.button("⏶").clicked() {
                f.go(&mut d.b, true);
                moved = true;
            }
            if ui.button("⏷").clicked() {
                f.go(&mut d.b, false);
                moved = true;
            }
            f.update(&d.b, d.id);
            if !f.query.is_empty() {
                let n = f.found.len();
                ui.weak(match f.current(&d.b) {
                    Some(i) => format!("{} / {n}", i + 1),
                    None if n == 0 => t("нет совпадений", "no matches").into(),
                    None => n.to_string(),
                });
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| close |= ui.button("🗙").clicked());
        });
        if self.replace {
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut f.with).id(Id::new("replace")).hint_text(t("Заменить на", "Replace with")).desired_width(280.0));
                close |= esc && (r.has_focus() || r.lost_focus());
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if enter {
                    r.request_focus();
                }
                let one = ui.button(t("Заменить", "Replace")).clicked() || enter;
                let all = ui.button(t("Заменить все", "Replace all")).clicked();
                if one || all {
                    f.replace(&mut d.b, all);
                    moved = true;
                }
            });
        }
        if moved {
            d.view.reveal = true;
            d.view.center = true;
        }
        if close {
            // (Not the text's, which gets the focus right now.)
            ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            f.open = false;
            self.refocus = true;
        }
    }

    fn side_ui(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            for (side, name) in [(Side::Files, t("Файлы", "Files")), (Side::Search, t("Поиск", "Search")), (Side::Django, t("Проект", "Project"))] {
                if ui.selectable_label(self.side == Some(side), name).clicked() {
                    self.side = Some(side);
                    self.search.focus = side == Side::Search;
                }
            }
        });
        ui.add_space(4.0);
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
            (_, Some(f)) => {
                let r = ui.add(egui::Label::new(RichText::new(f.file_name().unwrap_or_default().to_string_lossy()).strong()).sense(Sense::click())).on_hover_text(f.to_string_lossy());
                r.context_menu(|ui| self.entry_menu(ui, &f, true, true));
                egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    self.tree(ui, &f, 0);
                });
            }
        }
    }

    fn tree(&mut self, ui: &mut Ui, dir: &Path, depth: usize) {
        let old = self.dirs.get(dir).is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(2));
        if old {
            self.dirs.insert(dir.to_path_buf(), (Instant::now(), files::list(dir)));
        }
        let entries = self.dirs[dir].1.clone();
        let s = self.scheme();
        let here = self.docs.get(self.active).and_then(|d| d.path.clone());
        for e in entries {
            let col = c(if e.name.starts_with('.') || e.name == "node_modules" { s.weak } else { s.text });
            let g = ui.painter().layout_no_wrap(e.name.clone(), FontId::proportional(13.0), col);
            let x = depth as f32 * 14.0;
            let (r, resp) = ui.allocate_exact_size(vec2((x + g.size().x + 40.0).max(ui.available_width()), 23.0), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &e.name));
            if ui.is_rect_visible(r) {
                let p = ui.painter();
                if here.as_ref() == Some(&e.path) {
                    p.rect_filled(r, 4.0, mix(c(s.back), c(s.select), 0.7));
                } else if resp.hovered() || resp.context_menu_opened() {
                    p.rect_filled(r, 4.0, mix(c(s.back), c(s.text), 0.07));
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
                self.tree(ui, &e.path, depth + 1);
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
        if ui.button(t("Скопировать путь", "Copy the path")).clicked() {
            ui.ctx().copy_text(path.to_string_lossy().into_owned());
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
                    p.rect_filled(r, 4.0, mix(c(s.back), c(s.text), 0.07));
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
                    job.append(&part(h.from, h.to.min(h.from + 200)), 0.0, f(c(s.text), mix(c(s.back), c(s.accent), 0.35)));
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
                let l = l.clamp(1, d.b.lines()) - 1;
                d.b.set_caret(Caret::at(d.b.line_indent(l)));
                d.view.reveal = true;
                d.view.center = true;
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
        let name = |id: &u64| self.pos(*id).map(|i| self.docs[i].name()).unwrap_or_default();
        let modal = egui::Modal::new("ask".into()).show(ctx, |ui| {
            ui.set_width(400.0);
            let (text, yes, no) = match &mut ask {
                Ask::Close(id) => (format!("{} «{}»?", t("Сохранить изменения в", "Save the changes to"), name(id)), t("Сохранить", "Save"), Some(t("Не сохранять", "Don't save"))),
                Ask::Quit => {
                    let v: Vec<String> = self.docs.iter().filter(|d| d.b.dirty()).map(Doc::name).collect();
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
        "svg" | "png" | "jpg" | "jpeg" | "webp" | "gif" | "ico" => ("▣", [160, 116, 196]),
        _ => ("≡", s.weak),
    };
    p.text(at, Align2::CENTER_CENTER, text, FontId::proportional(11.0), c(col));
}

impl eframe::App for App {
    /// Nothing started here is left running.
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.ide = ide::Ide::default();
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
