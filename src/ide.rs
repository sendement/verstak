//! The project's side of the window: a new Django project, the site run on
//! this machine, packages, the terminal, the output below.

use std::collections::HashMap;
use std::net::TcpListener;
use std::sync::OnceLock;

use super::*;
use crate::django::docker::{self, State, free_port};
use crate::django::{self, Db, EXTRAS, Package, Plan, Project, Python, Release};
use crate::proc::{Job, Step};
use crate::term::Term;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Server,
    Tasks,
    Tests,
    Debug,
    Terminal,
}

type News<T> = Option<Receiver<Result<T, String>>>;

/// The questions of a new project.
pub struct New {
    pub plan: Plan,
    pythons: Result<Vec<Python>, String>,
    releases: Result<Vec<Release>, String>,
    pythons_rx: News<Vec<Python>>,
    releases_rx: News<Vec<Release>>,
    pub docker: Option<State>,
    docker_rx: News<State>,
    pub job: Option<Job>,
}

pub struct Ide {
    pub project: Project,
    looked: Option<Instant>,
    pub server: Option<Job>,
    host: String,
    pub port: String,
    /// Where the site answers, once it does.
    pub url: Option<String>,
    /// Run in containers, where the project has them.
    pub in_docker: bool,
    pub docker: Option<State>,
    docker_rx: News<State>,
    /// The site in containers is on this port here.
    docker_port: Option<u16>,
    /// To be run once it's known what there is.
    run_later: bool,
    debug_later: bool,
    window: bool,
    pub task: Option<Job>,
    manage: String,
    pub term: Option<Term>,
    pub tab: Option<Tab>,
    pub packages: Vec<Package>,
    newer: HashMap<String, String>,
    list_rx: News<Vec<Package>>,
    newer_rx: News<Vec<Package>>,
    listed: bool,
    error: String,
    install: String,
    pub new: Option<New>,
    pub orm: orm::Orm,
    pub release: Option<release_ui::Making>,
}

impl Default for Ide {
    fn default() -> Self {
        Ide {
            project: Project::default(),
            looked: None,
            server: None,
            host: "127.0.0.1".into(),
            port: "8000".into(),
            url: None,
            in_docker: true,
            docker: None,
            docker_rx: None,
            docker_port: None,
            run_later: false,
            debug_later: false,
            window: true,
            task: None,
            manage: String::new(),
            term: None,
            tab: None,
            packages: Vec::new(),
            newer: HashMap::new(),
            list_rx: None,
            newer_rx: None,
            listed: false,
            error: String::new(),
            install: String::new(),
            new: None,
            orm: orm::Orm::default(),
            release: None,
        }
    }
}

fn aside<T: Send + 'static>(ctx: &egui::Context, f: impl FnOnce() -> Result<T, String> + Send + 'static) -> News<T> {
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(f());
        ctx.request_repaint();
    });
    Some(rx)
}

/// What has come, once.
fn take<T>(rx: &mut News<T>) -> Option<Result<T, String>> {
    match rx.as_ref()?.try_recv() {
        Ok(v) => {
            *rx = None;
            Some(v)
        }
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => {
            *rx = None;
            Some(Err("?".into()))
        }
    }
}

pub const GREEN: Color32 = Color32::from_rgb(90, 180, 100);
pub const RED: Color32 = Color32::from_rgb(225, 95, 85);

/// The site in a window of its own, without a browser's bars.
pub fn site_window(ctx: &egui::Context, url: &str) {
    if !crate::os::browser().is_some_and(|b| crate::os::launch(&b, &[format!("--app={url}")])) {
        ctx.open_url(egui::OpenUrl::new_tab(url));
    }
}

impl Ide {
    /// Another folder is open.
    pub fn moved(&mut self, f: &Path) {
        *self = Ide { window: self.window, new: self.new.take(), ..Ide::default() };
        self.project = django::detect(f);
        self.looked = Some(Instant::now());
    }

    #[cfg(test)]
    pub fn no_window(&mut self) {
        self.window = false;
    }

    fn busy(&self) -> bool {
        self.task.as_ref().is_some_and(|t| t.done.is_none())
    }

    pub fn running(&self) -> bool {
        self.server.as_ref().is_some_and(|s| s.done.is_none())
    }
}

impl App {
    pub(super) fn ide_news(&mut self, ctx: &egui::Context) {
        let i = &mut self.ide;
        if let Some(f) = &self.folder
            && i.looked.is_none_or(|l| l.elapsed() > Duration::from_secs(3))
        {
            i.project = django::detect(f);
            i.looked = Some(Instant::now());
        }
        if i.project.docker.is_some() && i.docker.is_none() && i.docker_rx.is_none() {
            i.docker_rx = aside(ctx, || Ok(docker::look()));
        }
        if let Some(r) = take(&mut i.docker_rx) {
            i.docker = Some(r.unwrap_or(State::Missing));
            if std::mem::take(&mut i.run_later) {
                self.start_server_as(self.ide.debug_later, ctx);
            }
        }
        let i = &mut self.ide;
        let mut show = None;
        if let Some(s) = &mut i.server {
            let from = s.lines.len();
            s.poll();
            if i.url.is_none()
                && let Some(u) = s.lines[from.min(s.lines.len())..].iter().find_map(|l| l.split_once("server at ")?.1.split_whitespace().next())
            {
                i.url = Some(i.docker_port.map_or_else(|| u.replace("0.0.0.0", "127.0.0.1"), |p| format!("http://127.0.0.1:{p}/")));
                if i.window {
                    show = i.url.clone();
                }
            }
            if s.done.is_some() {
                i.url = None;
            }
        }
        if let Some(u) = show {
            site_window(ctx, &u);
        }
        if i.task.as_mut().is_some_and(|t| t.poll()) {
            i.listed = false;
            i.newer.clear();
            // (Packages may have changed, or the hints been installed.)
            self.assist.restart();
        }
        if let Some(r) = take(&mut i.list_rx) {
            match r {
                Ok(v) => (i.packages, i.error) = (v, String::new()),
                Err(e) => i.error = e,
            }
        }
        if let Some(r) = take(&mut i.newer_rx) {
            match r {
                Ok(v) => {
                    if v.is_empty() {
                        self.note = Some((t("Все пакеты свежие", "All packages are up to date").into(), Instant::now()));
                    }
                    i.newer = v.into_iter().filter_map(|p| Some((p.name, p.latest_version?))).collect();
                }
                Err(e) => i.error = e,
            }
        }
        if i.term.as_mut().is_some_and(|t| !t.alive()) {
            i.term = None;
            if i.tab == Some(Tab::Terminal) {
                i.tab = None;
                self.refocus = true;
            }
        }
        if let Some(n) = &mut i.new {
            if let Some(r) = take(&mut n.pythons_rx) {
                n.pythons = r;
            }
            if let Some(r) = take(&mut n.releases_rx) {
                n.releases = r;
            }
            if let Some(r) = take(&mut n.docker_rx) {
                n.docker = r.ok();
                n.plan.engine = n.docker.as_ref().and_then(|d| d.engine().cloned());
            }
            if let Some(j) = &mut n.job {
                j.poll();
            }
            // The newest Python that Django was made for.
            if n.plan.python.is_empty()
                && n.releases_rx.is_none()
                && let Ok(p) = &n.pythons
            {
                let fit = |p: &&Python| n.release().is_none_or(|r| r.pythons.contains(&p.minor));
                n.plan.python = p.iter().find(fit).or(p.first()).map(|p| p.minor.clone()).unwrap_or_default();
            }
        }
    }

    /// (Debugged before, it is again.)
    pub(super) fn start_server(&mut self, ctx: &egui::Context) {
        self.start_server_as(self.debug.on(crate::dap::Run::Site), ctx);
    }

    /// (The debugger works on this machine only, containers or not.)
    pub(super) fn start_server_as(&mut self, debug: bool, ctx: &egui::Context) {
        if debug {
            // (Python sees only the disk.)
            if let Some(dir) = self.ide.project.manage.clone()
                && self.git_saved(&dir, ctx).is_none()
            {
                return;
            }
        }
        self.debug.over(crate::dap::Run::Site);
        let i = &mut self.ide;
        let (Some(py), Some(dir)) = (i.project.python.clone(), i.project.manage.clone()) else {
            self.say(t("В папке нет manage.py или окружения .venv", "The folder has no manage.py or no .venv"));
            return;
        };
        if i.project.docker.is_some() && i.docker.is_none() {
            (i.run_later, i.debug_later) = (true, debug);
            return;
        }
        let was = i.running();
        let was_docker = i.docker_port.take().filter(|_| was);
        if let Some(mut s) = i.server.take() {
            // (Its containers are stopped by the first step below, not aside.)
            s.end = None;
        }
        i.url = None;
        let host = i.host.trim().to_string();
        let port = i.port.trim().parse().unwrap_or(8000);
        // (The one just stopped lets its port go in a moment.)
        for _ in 0..if was && was_docker.is_none() { 40 } else { 0 } {
            if TcpListener::bind((host.as_str(), port)).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        if let Some(e) = i.docker.as_ref().and_then(State::engine).filter(|_| !debug && i.in_docker && i.project.docker.is_some()) {
            let free = was_docker.unwrap_or_else(|| free_port("127.0.0.1", port));
            let stop = e.step("stop", &dir, &["stop", "web"]);
            let mut steps = if was_docker.is_some() { vec![stop.clone()] } else { Vec::new() };
            steps.push(e.step("web", &dir, &["up", "--build", "web"]).env("SITE_PORT", &free.to_string()));
            let mut j = Job::start("Docker", steps, ctx);
            j.end = Some(stop);
            i.docker_port = Some(free);
            i.server = Some(j);
            i.tab = Some(Tab::Server);
            return;
        }
        let free = free_port(&host, port);
        let at = format!("{host}:{free}");
        let mut steps = self.db_first();
        let run = Step::run("runserver", &dir, py.clone(), &["manage.py", "runserver", &at]);
        steps.extend(if debug { self.debugged_step(run, &py, crate::dap::Run::Site, ctx) } else { vec![run] });
        let i = &mut self.ide;
        let mut j = Job::start("runserver", steps, ctx);
        j.hard = debug;
        if free != port {
            j.lines.push(format!("{} {port} {} {free}", t("Порт", "Port"), t("занят, взят", "is taken, using")));
        }
        i.server = Some(j);
        i.tab = Some(if debug { Tab::Debug } else { Tab::Server });
    }

    /// The project's own database started, if it's in a container.
    pub(super) fn db_first(&self) -> Vec<Step> {
        let i = &self.ide;
        match (&i.project, i.docker.as_ref().and_then(State::engine)) {
            (Project { python: Some(py), manage: Some(dir), docker: Some(true) }, Some(e)) => e.db(dir, py),
            _ => Vec::new(),
        }
    }

    pub(super) fn stop_server(&mut self) {
        self.ide.run_later = false;
        if let Some(s) = &self.ide.server {
            s.stop();
        }
    }

    pub(super) fn open_site(&mut self, ctx: &egui::Context) {
        match self.ide.url.clone() {
            Some(u) => site_window(ctx, &u),
            None => {
                self.ide.window = true;
                if !self.ide.running() {
                    self.start_server(ctx);
                }
            }
        }
    }

    pub(super) fn toggle_terminal(&mut self, ctx: &egui::Context) {
        if self.ide.tab == Some(Tab::Terminal) {
            self.ide.tab = None;
            self.refocus = true;
        } else {
            self.terminal(ctx);
        }
    }

    /// The terminal, started if need be.
    fn terminal(&mut self, ctx: &egui::Context) -> Option<&mut Term> {
        if self.ide.term.is_none() {
            let dir = self.folder.clone().or_else(dirs::home_dir).unwrap_or_default();
            let venv = self.ide.project.python.as_ref().and_then(|p| p.parent()?.parent()).map(Path::to_path_buf);
            match Term::start(&dir, venv.as_deref(), ctx) {
                Ok(t) => self.ide.term = Some(t),
                Err(e) => {
                    self.say(e);
                    return None;
                }
            }
        }
        self.ide.tab = Some(Tab::Terminal);
        let t = self.ide.term.as_mut()?;
        t.focus = true;
        Some(t)
    }

    /// A command for the user to see through.
    pub(super) fn type_in_terminal(&mut self, line: &str, ctx: &egui::Context) {
        if let Some(t) = self.terminal(ctx) {
            t.send(&format!("{line}\r"));
        }
    }

    pub(super) fn task(&mut self, title: &str, steps: Vec<Step>, ctx: &egui::Context) {
        if self.ide.busy() {
            self.say(t("Ещё выполняется прошлая команда", "The last command is still running"));
            return;
        }
        self.ide.task = Some(Job::start(title, steps, ctx));
        self.ide.tab = Some(Tab::Tasks);
    }

    /// Packages changed: then requirements.txt too, when it's ours.
    fn pip(&mut self, title: &str, args: &[&str], ctx: &egui::Context) {
        let (Some(py), Some(f)) = (self.ide.project.python.clone(), self.folder.clone()) else { return };
        let uv = django::uv::path();
        let pys = py.to_string_lossy().into_owned();
        let mut a = vec!["pip", args[0], "--python", &pys];
        a.extend(&args[1..]);
        let mut steps = vec![Step::run(title, &f, uv, &a)];
        let at = self.ide.project.manage.clone().unwrap_or(f);
        if django::frozen_by_us(&at) {
            steps.push(Step::make("requirements.txt", move || django::freeze(&at, &py)));
        }
        self.task(title, django::uv::with(steps), ctx);
    }

    pub(super) fn server_light(&mut self, ui: &mut Ui) {
        let i = &self.ide;
        if i.project.manage.is_none() {
            return;
        }
        let ctx = ui.ctx().clone();
        let mut cmd = None;
        if !i.running() {
            return;
        }
        let (text, col) = match &i.url {
            Some(u) => (u.trim_start_matches("http://").trim_end_matches('/').to_string(), GREEN),
            None => (t("запускается…", "starting…").into(), self.ide_weak()),
        };
        ui.colored_label(col, "●");
        if ui.add(egui::Label::new(RichText::new(text).color(col)).sense(Sense::click())).on_hover_text(t("Открыть окно сайта", "Open the site's window")).clicked() {
            cmd = Some(Cmd::Site);
        }
        ui.separator();
        if let Some(c) = cmd {
            self.run(c, &ctx);
        }
    }

    fn ide_weak(&self) -> Color32 {
        c(self.scheme().weak)
    }

    pub(super) fn django_ui(&mut self, ui: &mut Ui, folder: PathBuf) {
        let ctx = ui.ctx().clone();
        let mut cmd = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let Some(py) = self.ide.project.python.clone() else {
                ui.label(t("В этой папке нет окружения Python (.venv).", "There's no Python environment (.venv) in this folder."));
                if django::can_prepare(&folder)
                    && ui.add(look::tinted(crate::icons::Ic::Project, Some(t("Подготовить проект", "Set the project up")), look::GREEN)).on_hover_text(t("bootstrap.py из проекта: .venv, пакеты, .env и база", "The project's bootstrap.py: .venv, packages, .env and the database")).clicked()
                {
                    self.task("bootstrap.py", django::prepare(&folder), &ctx);
                }
                let req = folder.join("requirements.txt").is_file();
                if ui.button(if req { t("Создать и поставить requirements.txt", "Make it and install requirements.txt") } else { t("Создать .venv", "Make .venv") }).clicked() {
                    let uv = django::uv::path();
                    let mut steps = vec![Step::run("venv", &folder, uv.clone(), &["venv", "--seed", ".venv"])];
                    if req {
                        let p = django::python_in(&folder.join(".venv"));
                        steps.push(Step::run("pip", &folder, uv, &["pip", "install", "--python", &p.to_string_lossy(), "-r", "requirements.txt"]));
                    }
                    self.task("venv", django::uv::with(steps), &ctx);
                }
                if ui.button(t("Новый проект Django…", "New Django project…")).clicked() {
                    cmd = Some(Cmd::NewProject);
                }
                return;
            };
            if let Some(dir) = self.ide.project.manage.clone() {
                self.run_ui(ui, &mut cmd);
                ui.add_space(8.0);
                if ui.button(t("Модели и запросы (ORM)", "Models and queries (ORM)")).on_hover_text(crate::os::keys("Ctrl+Shift+M")).clicked() {
                    cmd = Some(Cmd::Models);
                }
                if ui.button(t("Собрать релиз…", "Build a release…")).on_hover_text(t("Архив для сервера: nginx или Apache", "An archive for a server: nginx or Apache")).clicked() {
                    cmd = Some(Cmd::Release);
                }
                ui.add_space(8.0);
                self.manage_ui(ui, &dir, &py);
                ui.add_space(8.0);
            }
            self.packages_ui(ui, &folder, &py);
        });
        if let Some(c) = cmd {
            self.run(c, &ctx);
        }
    }

    fn run_ui(&mut self, ui: &mut Ui, cmd: &mut Option<Cmd>) {
        ui.strong(t("Сайт на этом компьютере", "The site on this computer"));
        let on = self.ide.running();
        let url = self.ide.url.clone();
        let i = &mut self.ide;
        ui.horizontal(|ui| {
            ui.add_enabled(!on, egui::TextEdit::singleline(&mut i.host).desired_width(90.0)).on_hover_text(t("127.0.0.1 — только этот компьютер, 0.0.0.0 — вся сеть (впишите адрес в ALLOWED_HOSTS в .env)", "127.0.0.1: this computer only, 0.0.0.0: the whole network (put the address into ALLOWED_HOSTS in .env)"));
            ui.label(":");
            ui.add_enabled(!on, egui::TextEdit::singleline(&mut i.port).desired_width(45.0));
        });
        ui.checkbox(&mut i.window, t("Открывать окно сайта", "Open the site's window"));
        let mut db = None;
        if let Some(own_db) = i.project.docker {
            let works = i.docker.as_ref().is_some_and(|d| d.engine().is_some());
            ui.add_enabled_ui(works && !on, |ui| {
                let mut v = works && i.in_docker;
                if ui.checkbox(&mut v, t("Запускать в Docker", "Run in Docker")).on_hover_text("compose.yaml").changed() {
                    i.in_docker = v;
                }
            });
            match &i.docker {
                None => _ = ui.spinner(),
                Some(d) if !works => {
                    if docker_state(ui, d) {
                        i.docker = None;
                    }
                }
                Some(_) if own_db => {
                    ui.horizontal(|ui| {
                        ui.label(t("База в Docker", "Database in Docker"));
                        if ui.small_button(t("Включить", "Start")).clicked() {
                            db = Some(true);
                        }
                        if ui.small_button(t("Выключить", "Stop")).clicked() {
                            db = Some(false);
                        }
                    });
                }
                Some(_) => {}
            }
        }
        ui.horizontal_wrapped(|ui| {
            if on {
                if ui.button(t("⏹ Остановить", "⏹ Stop")).clicked() {
                    *cmd = Some(Cmd::Stop);
                }
                if ui.button(t("Перезапустить", "Restart")).clicked() {
                    *cmd = Some(Cmd::Run);
                }
            } else if ui.button(t("▶ Запустить", "▶ Run")).clicked() {
                *cmd = Some(Cmd::Run);
            }
            if let Some(u) = &url {
                if ui.button(t("Окно", "Window")).clicked() {
                    site_window(ui.ctx(), u);
                }
                if ui.button(t("Админка", "Admin")).clicked() {
                    site_window(ui.ctx(), &format!("{u}admin/"));
                }
                if ui.button(t("В браузере", "In the browser")).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(u));
                }
            }
        });
        if let Some(start) = db {
            let e = self.ide.docker.as_ref().and_then(State::engine);
            let steps = match (start, e, &self.ide.project.manage) {
                (false, Some(e), Some(dir)) => vec![e.step("db", dir, &["stop", "db"])],
                _ => self.db_first(),
            };
            let ctx = ui.ctx().clone();
            self.task(t("База в Docker", "Database in Docker"), steps, &ctx);
        }
    }

    fn manage_ui(&mut self, ui: &mut Ui, dir: &Path, py: &Path) {
        let ctx = ui.ctx().clone();
        ui.strong("manage.py");
        let mut go: Option<String> = None;
        let mut talk = None;
        let mut tests = false;
        ui.horizontal_wrapped(|ui| {
            for (name, a, tip) in [
                (t("Создать миграции", "Make migrations"), "makemigrations", t("Модели изменились: записать, как менять таблицы", "Models have changed: write down how to change the tables")),
                (t("Применить", "Migrate"), "migrate", t("Изменить таблицы в базе", "Change the tables in the database")),
                (t("Тесты", "Tests"), "test", t("Запустить все тесты", "Run all the tests")),
                (t("Проверка", "Check"), "check", "manage.py check"),
            ] {
                if ui.button(name).on_hover_text(tip).clicked() {
                    // (With its questions, which a plain run can't ask.)
                    match a {
                        "makemigrations" => self.open_migration(&ctx),
                        "test" => tests = true,
                        _ => go = Some(a.into()),
                    }
                }
            }
            if ui.button("Shell").on_hover_text(t("Python с моделями проекта, в терминале", "Python with the project's models, in the terminal")).clicked() {
                talk = Some("shell");
            }
            if ui.button(t("Администратор", "Administrator")).on_hover_text("createsuperuser").clicked() {
                talk = Some("createsuperuser");
            }
        });
        if tests {
            self.run(Cmd::TestAll, &ctx);
        }
        let r = ui.add(egui::TextEdit::singleline(&mut self.ide.manage).id(Id::new("manage")).hint_text(t("другая команда, Enter", "another command, Enter")).desired_width(f32::INFINITY));
        if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !self.ide.manage.trim().is_empty() {
            go = Some(std::mem::take(&mut self.ide.manage));
        }
        if let Some(a) = go {
            let a: Vec<&str> = std::iter::once("manage.py").chain(a.split_whitespace()).collect();
            let mut steps = self.db_first();
            steps.push(Step::run("manage.py", dir, py, &a));
            self.task(&a.join(" "), steps, &ctx);
        }
        if let Some(a) = talk {
            let line = format!("cd {}; python manage.py {a}\r", crate::term::quote(dir));
            if let Some(t) = self.terminal(&ctx) {
                t.send(&line);
            }
        }
    }

    fn packages_ui(&mut self, ui: &mut Ui, folder: &Path, py: &Path) {
        let ctx = ui.ctx().clone();
        if !self.ide.listed && !self.ide.busy() {
            self.ide.listed = true;
            let (f, p) = (folder.to_path_buf(), py.to_path_buf());
            self.ide.list_rx = aside(&ctx, move || django::packages(&f, &p, false));
        }
        let mut go: Option<(String, Vec<String>)> = None;
        let words = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        ui.horizontal(|ui| {
            ui.strong(t("Пакеты", "Packages"));
            ui.weak(self.ide.packages.len().to_string());
        });
        let r = ui.add(egui::TextEdit::singleline(&mut self.ide.install).id(Id::new("install")).hint_text(t("поставить: имя или имя==версия, Enter", "install: name or name==version, Enter")).desired_width(f32::INFINITY));
        if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !self.ide.install.trim().is_empty() {
            let w = std::mem::take(&mut self.ide.install);
            go = Some((format!("pip install {}", w.trim()), [vec!["install".into()], words(&w)].concat()));
        }
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(self.ide.newer_rx.is_none(), egui::Button::new(t("Есть новее?", "Any newer?"))).clicked() {
                let (f, p) = (folder.to_path_buf(), py.to_path_buf());
                self.ide.newer_rx = aside(&ctx, move || django::packages(&f, &p, true));
            }
            if self.ide.newer_rx.is_some() {
                ui.spinner();
            }
            let at = self.ide.project.manage.clone().unwrap_or(folder.to_path_buf());
            let ours = django::frozen_by_us(&at);
            let tip = if ours { t("Записать точные версии всех пакетов", "Write down the exact versions of all packages") } else { t("requirements.txt написан вручную: IDE его не меняет", "requirements.txt is written by hand: the IDE doesn't change it") };
            if ui.add_enabled(ours, egui::Button::new("requirements.txt")).on_hover_text(tip).on_disabled_hover_text(tip).clicked() {
                let p = py.to_path_buf();
                self.task("requirements.txt", vec![Step::make("requirements.txt", move || django::freeze(&at, &p))], &ctx);
            }
        });
        if !self.ide.error.is_empty() {
            if self.ide.error == django::NO_UV {
                if get_uv(ui, self.ide.list_rx.is_some()) {
                    let (f, p) = (folder.to_path_buf(), py.to_path_buf());
                    self.ide.list_rx = aside(&ctx, move || django::uv::get().and_then(|_| django::packages(&f, &p, false)));
                }
            } else {
                ui.colored_label(RED, &self.ide.error);
            }
        }
        for p in &self.ide.packages {
            let newer = self.ide.newer.get(&p.name);
            let r = ui.horizontal(|ui| {
                ui.label(&p.name);
                ui.weak(&p.version);
                if let Some(n) = newer
                    && ui.small_button(format!("→ {n}")).on_hover_text(t("Обновить", "Upgrade")).clicked()
                {
                    go = Some((format!("pip install -U {}", p.name), words(&format!("install -U {}", p.name))));
                }
            });
            r.response.interact(Sense::click()).context_menu(|ui| {
                if ui.button(t("Обновить", "Upgrade")).clicked() {
                    go = Some((format!("pip install -U {}", p.name), words(&format!("install -U {}", p.name))));
                }
                if ui.button(t("Удалить пакет", "Uninstall")).clicked() {
                    go = Some((format!("pip uninstall {}", p.name), words(&format!("uninstall {}", p.name))));
                }
                if ui.button(t("Страница на PyPI", "Page on PyPI")).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(format!("https://pypi.org/project/{}/", p.name)));
                }
            });
        }
        if let Some((title, a)) = go {
            let a: Vec<&str> = a.iter().map(String::as_str).collect();
            self.pip(&title, &a, &ctx);
        }
    }

    pub(super) fn bottom_ui(&mut self, ui: &mut Ui) {
        let Some(tab) = self.ide.tab else { return };
        let ctx = ui.ctx().clone();
        let s = self.scheme();
        let mut open = None;
        let mut close = false;
        look::without_lines(ui, |ui, own| egui::Panel::bottom("below").resizable(true).show_separator_line(false).default_size(240.0).min_size(90.0).max_size((ui.available_height() - 90.0).max(90.0)).frame(egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 0, top: 6, bottom: 0 })).show(ui, |ui| {
            ui.set_style(own);
            ui.horizontal(|ui| {
                for (x, name) in [(Tab::Server, t("Сайт", "Site")), (Tab::Tasks, t("Команды", "Commands")), (Tab::Tests, t("Тесты", "Tests")), (Tab::Debug, t("Отладка", "Debug")), (Tab::Terminal, t("Терминал", "Terminal"))] {
                    if matches!(x, Tab::Tests | Tab::Debug) && self.ide.project.manage.is_none() {
                        continue;
                    }
                    if ui.selectable_label(tab == x, name).clicked() && tab != x {
                        if x == Tab::Terminal { _ = self.terminal(&ctx) } else { self.ide.tab = Some(x) }
                    }
                }
                if tab == Tab::Debug {
                    self.debug_bar(ui);
                }
                let j = match tab {
                    Tab::Server => self.ide.server.as_ref(),
                    Tab::Tasks => self.ide.task.as_ref(),
                    Tab::Terminal | Tab::Tests | Tab::Debug => None,
                };
                if tab == Tab::Tests
                    && let Some(a) = self.tests.words().0.and_then(|a| a.last().cloned())
                {
                    ui.separator();
                    ui.strong(a);
                    if ui.small_button(t("Весь вывод", "The whole output")).clicked() {
                        self.tests.show_all();
                    }
                }
                if let Some(j) = j {
                    ui.separator();
                    ui.weak(&j.title);
                    match j.done {
                        None => {
                            ui.spinner();
                            if ui.small_button(t("Остановить", "Stop")).clicked() {
                                j.stop();
                            }
                        }
                        Some(true) => _ = ui.colored_label(GREEN, t("готово", "done")),
                        Some(false) if tab == Tab::Tasks => _ = ui.colored_label(RED, t("ошибка", "failed")),
                        Some(false) => _ = ui.weak(t("остановлен", "stopped")),
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(6.0);
                    close = look::cross(ui, None).clicked();
                });
            });
            let size = self.settings.font * 0.92;
            match tab {
                Tab::Terminal => {
                    if let Some(t) = &mut self.ide.term {
                        t.show(ui, s, size);
                    }
                }
                Tab::Debug => self.debug_ui(ui),
                Tab::Tests => {
                    let (one, words) = self.tests.words();
                    let v = if one.is_some() { &words } else { &self.tests.suite.log };
                    let (id, end) = (one.map(|a| a.join("/")), one.is_none());
                    egui::Frame::new().fill(c(s.field)).corner_radius(look::RADIUS).inner_margin(6.0).show(ui, |ui| {
                        ui.push_id(id, |ui| {
                            if v.is_empty() {
                                ui.weak(if end { t("Тесты ещё не запускались.", "The tests haven't been run yet.") } else { t("Тест ничего не напечатал.", "The test has printed nothing.") });
                                ui.allocate_space(ui.available_size());
                            } else {
                                open = log(ui, v, size, s);
                            }
                        });
                    });
                }
                _ => {
                    let j = if tab == Tab::Server { self.ide.server.as_ref() } else { self.ide.task.as_ref() };
                    egui::Frame::new().fill(c(s.field)).corner_radius(look::RADIUS).inner_margin(6.0).show(ui, |ui| match j {
                        Some(j) => open = log(ui, &j.lines, size, s),
                        None => {
                            ui.weak(t("Пока ничего не запускалось.", "Nothing has been run yet."));
                            ui.allocate_space(ui.available_size());
                        }
                    });
                }
            }
        }));
        if close {
            self.ide.tab = None;
            self.refocus = true;
        }
        if let Some((p, l)) = open {
            let p = self.ide.project.manage.as_ref().or(self.folder.as_ref()).map_or(p.clone(), |d| d.join(&p));
            self.open_at(&p, l, 0, 0);
        }
    }

    pub(super) fn new_project(&mut self, ctx: &egui::Context) {
        let mut plan = Plan::default();
        if let Some(p) = self.folder.as_ref().and_then(|f| f.parent()) {
            plan.parent = p.to_path_buf();
        }
        self.ide.new = Some(New { plan, pythons: Ok(Vec::new()), releases: Ok(Vec::new()), pythons_rx: aside(ctx, django::pythons), releases_rx: aside(ctx, django::releases), docker: None, docker_rx: aside(ctx, || Ok(docker::look())), job: None });
    }

    pub(super) fn new_ui(&mut self, ctx: &egui::Context) {
        let Some(mut n) = self.ide.new.take() else { return };
        let (mut close, mut browse) = (false, false);
        let s = self.scheme();
        let m = egui::Modal::new("new-project".into()).show(ctx, |ui| {
            ui.set_width(600.0f32.min(ctx.content_rect().width() - 60.0));
            ui.heading(t("Новый проект Django", "New Django project"));
            ui.add_space(6.0);
            let high = ctx.content_rect().height() - 190.0;
            if n.job.is_some() { close = n.progress(ui, high, s) } else { browse = egui::ScrollArea::vertical().max_height(high).show(ui, |ui| n.questions(ui)).inner }
            if n.job.is_none() {
                ui.add_space(8.0);
                let wrong = n.plan.wrong();
                ui.horizontal(|ui| {
                    if ui.add_enabled(wrong.is_none(), egui::Button::new(RichText::new(t("Создать проект", "Create the project")).strong())).clicked() {
                        n.job = Some(Job::start(n.plan.name.trim(), n.plan.steps(), ctx));
                    }
                    if ui.button(t("Отмена", "Cancel")).clicked() {
                        close = true;
                    }
                    if let Some(w) = wrong {
                        ui.weak(w);
                    }
                });
            }
        });
        if browse {
            let d = self.chooser(Some(&n.plan.parent));
            self.dialog(ctx, move || d.pick_folder().map(Pick::Parent));
        }
        // (While it's being made it isn't lost by a click aside.)
        close |= n.job.is_none() && !browse && self.pick.is_none() && m.should_close();
        if !close {
            self.ide.new = Some(n);
            return;
        }
        self.refocus = true;
        if n.job.as_ref().is_some_and(|j| j.done == Some(true)) {
            let d = n.plan.dir();
            self.open_folder(d.clone(), ctx);
            self.open(&d.join(if n.plan.ready { "main/models.py" } else { "config/settings.py" }));
        }
    }
}

/// There's no uv; true: to download it.
fn get_uv(ui: &mut Ui, busy: bool) -> bool {
    if busy {
        ui.spinner();
        ui.weak(t("скачивается uv…", "downloading uv…"));
        return false;
    }
    let tip = t("uv находит и скачивает версии Python и ставит пакеты. Ляжет в папку Verstak, система не изменится", "uv finds and downloads Python versions and installs packages. It goes to Verstak's folder, the system stays as it is");
    ui.button(t("Скачать установщик Python (uv, 20 МБ)", "Download the Python installer (uv, 20 MB)")).on_hover_text(tip).clicked()
}

/// Why containers can't be run; true: to look again.
fn docker_state(ui: &mut Ui, d: &State) -> bool {
    let (what, how) = d.words();
    ui.colored_label(if d.engine().is_some() { GREEN } else { Color32::from_rgb(230, 150, 60) }, what);
    if !how.is_empty() {
        ui.weak(how);
    }
    let mut again = false;
    if d.engine().is_none() {
        ui.horizontal(|ui| {
            again = ui.small_button(t("Проверить снова", "Look again")).clicked();
            if matches!(d, State::Missing | State::NoCompose(_)) && ui.small_button(t("Как установить", "How to install")).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(docker::HOW));
            }
        });
    }
    again
}

impl New {
    #[cfg(test)]
    pub fn without_uv(&mut self) {
        (self.pythons, self.pythons_rx) = (Err(django::NO_UV.into()), None);
    }

    fn release(&self) -> Option<&Release> {
        let r = self.releases.as_ref().ok()?;
        if self.plan.django.is_empty() { r.first() } else { r.iter().find(|r| r.series == self.plan.django) }
    }

    /// True: to choose the folder.
    fn questions(&mut self, ui: &mut Ui) -> bool {
        let mut browse = false;
        let was = self.plan.name.clone();
        let release = self.release().cloned();
        let p = &mut self.plan;
        egui::Grid::new("new").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
            ui.label(t("Имя проекта", "Project's name"));
            ui.add(egui::TextEdit::singleline(&mut p.name).id(Id::new("new-name")).desired_width(260.0));
            ui.end_row();
            ui.label(t("Где", "Where"));
            ui.horizontal(|ui| {
                ui.label(p.parent.to_string_lossy());
                browse = ui.button(t("Выбрать…", "Choose…")).clicked();
            });
            ui.end_row();
            ui.label("Django");
            ui.horizontal(|ui| {
                let name = |r: &Release| format!("{}{}", r.full, if r.lts { " LTS" } else { "" });
                let now = release.as_ref().map(name).unwrap_or_else(|| t("самая новая", "the newest").into());
                egui::ComboBox::from_id_salt("django").selected_text(now).width(150.0).show_ui(ui, |ui| {
                    for (k, r) in self.releases.iter().flatten().enumerate() {
                        let on = release.as_ref().is_some_and(|x| x.series == r.series);
                        if ui.selectable_label(on, name(r)).clicked() {
                            p.django = if k == 0 { String::new() } else { r.series.clone() };
                        }
                    }
                });
                if self.releases_rx.is_some() {
                    ui.spinner();
                }
                if let Err(e) = &self.releases {
                    ui.colored_label(RED, format!("PyPI: {e}"));
                }
                if release.as_ref().is_some_and(|r| r.lts) {
                    ui.weak(t("долгая поддержка", "long support"));
                }
            });
            ui.end_row();
            ui.label("Python");
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("python").selected_text(&p.python).width(150.0).show_ui(ui, |ui| {
                    for v in self.pythons.iter().flatten() {
                        let fits = release.as_ref().is_none_or(|r| r.pythons.contains(&v.minor));
                        let text = format!("{}  {}", v.full, if v.here { t("есть", "here") } else { t("скачается", "to download") });
                        let text = RichText::new(text);
                        if ui.selectable_label(p.python == v.minor, if fits { text } else { text.weak() }).clicked() {
                            p.python = v.minor.clone();
                        }
                    }
                });
                if self.pythons.as_ref().is_err_and(|e| e == django::NO_UV) {
                    if get_uv(ui, self.pythons_rx.is_some()) {
                        self.pythons_rx = aside(ui.ctx(), || django::uv::get().and_then(|_| django::pythons()));
                    }
                } else if self.pythons_rx.is_some() {
                    ui.spinner();
                } else if let Err(e) = &self.pythons {
                    // (The network may come back.)
                    let again = ui.small_button(t("Ещё раз", "Again")).clicked();
                    ui.colored_label(RED, e);
                    if again {
                        self.pythons_rx = aside(ui.ctx(), || django::uv::get().and_then(|_| django::pythons()));
                    }
                }
                if let Some(r) = release.as_ref().filter(|r| !p.python.is_empty() && !r.pythons.contains(&p.python)) {
                    ui.colored_label(Color32::from_rgb(230, 150, 60), format!("Django {} {} {}", r.series, t("рассчитан на", "is made for"), r.pythons.join(", ")));
                }
            });
            ui.end_row();
            ui.label(t("База данных", "Database"));
            ui.horizontal(|ui| {
                for d in Db::ALL {
                    ui.selectable_value(&mut p.db, d, d.name());
                }
            });
            ui.end_row();
            ui.label("Docker");
            ui.vertical(|ui| {
                ui.checkbox(&mut p.docker, t("Dockerfile и compose.yaml для разработки", "Dockerfile and compose.yaml for development"));
                if p.docker {
                    if p.db != Db::Sqlite && p.engine.is_some() {
                        ui.checkbox(&mut p.db_docker, t("База в контейнере: ставить сервер не нужно", "The database in a container: no server to install"));
                    }
                    match &self.docker {
                        None => _ = ui.spinner(),
                        Some(d) => {
                            if docker_state(ui, d) {
                                self.docker = None;
                                self.docker_rx = aside(ui.ctx(), || Ok(docker::look()));
                            }
                        }
                    }
                }
            });
            ui.end_row();
            if p.db != Db::Sqlite && !p.db_inside() {
                ui.label(t("Сервер", "Server"));
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut p.host).desired_width(160.0));
                    ui.add(egui::TextEdit::singleline(&mut p.port).hint_text(p.db.port()).desired_width(60.0));
                });
                ui.end_row();
                ui.label(t("Имя базы", "Database's name"));
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut p.base).desired_width(160.0));
                    ui.weak(t("создастся, если её нет", "made if it isn't there"));
                });
                ui.end_row();
                ui.label(t("Пользователь и пароль", "User and password"));
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut p.user).desired_width(160.0));
                    ui.add(egui::TextEdit::singleline(&mut p.password).password(true).desired_width(160.0));
                });
                ui.end_row();
            }
            if p.db == Db::Mysql {
                ui.label("");
                ui.weak(t("mysqlclient собирается на месте: нужны компилятор и libmariadb", "mysqlclient is built here: it needs a compiler and libmariadb"));
                ui.end_row();
            }
            ui.label(t("Шаблон", "Template"));
            ui.horizontal(|ui| {
                ui.selectable_value(&mut p.ready, true, t("Готовый сайт", "Ready site")).on_hover_text(t("Статьи и разделы: модели, админка, страницы, тесты", "Articles and categories: models, admin, pages, tests"));
                ui.selectable_value(&mut p.ready, false, t("Пустой проект", "Empty project"));
            });
            ui.end_row();
            ui.label(t("Вход в админку", "Admin login"));
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut p.admin).id(Id::new("new-admin")).desired_width(160.0));
                ui.add(egui::TextEdit::singleline(&mut p.admin_password).id(Id::new("new-password")).password(true).hint_text(t("пароль", "password")).desired_width(160.0));
            });
            ui.end_row();
        });
        if p.name != was && p.base == was {
            p.base = p.name.clone();
        }
        ui.add_space(6.0);
        ui.strong(t("Дополнительно", "Extras"));
        egui::Grid::new("extras").num_columns(2).spacing([14.0, 4.0]).show(ui, |ui| {
            for (e, on) in EXTRAS.iter().zip(&mut p.extras) {
                ui.checkbox(on, e.package);
                ui.weak(t(e.about.0, e.about.1));
                ui.end_row();
            }
        });
        ui.horizontal(|ui| {
            ui.label(t("Другие пакеты", "Other packages"));
            ui.add(egui::TextEdit::singleline(&mut p.more).hint_text(t("через пробел", "by spaces")).desired_width(300.0));
        });
        ui.checkbox(&mut p.git, t("Создать репозиторий git", "Make a git repository"));
        browse
    }

    /// True: it's over with.
    fn progress(&mut self, ui: &mut Ui, high: f32, s: &Scheme) -> bool {
        let Some(j) = &self.job else { return false };
        steps(ui, j, s);
        ui.add_space(6.0);
        let left = (high - j.steps.len() as f32 * 24.0).clamp(80.0, 260.0);
        egui::Frame::new().fill(c(s.field)).inner_margin(6.0).show(ui, |ui| {
            ui.set_height(left);
            log(ui, &j.lines, 12.0, s);
        });
        ui.add_space(8.0);
        let (mut close, mut again, mut back) = (false, false, false);
        ui.horizontal(|ui| match j.done {
            None => {
                if ui.button(t("Остановить", "Stop")).clicked() {
                    j.stop();
                }
            }
            Some(true) => close = ui.button(RichText::new(t("Открыть проект", "Open the project")).strong()).clicked(),
            Some(false) => {
                again = ui.button(t("Повторить этот шаг", "Try this step again")).clicked();
                back = j.at == 0 && ui.button(t("Назад к вопросам", "Back to the questions")).clicked();
                close = ui.button(t("Закрыть", "Close")).clicked();
                ui.weak(self.plan.dir().to_string_lossy());
            }
        });
        if again && let Some(j) = self.job.take() {
            self.job = Some(j.again(ui.ctx()));
        }
        if back {
            self.job = None;
        }
        close
    }
}

/// The steps and where it is among them.
pub fn steps(ui: &mut Ui, j: &Job, s: &Scheme) {
    for (k, step) in j.steps.iter().enumerate() {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
            match (k.cmp(&j.at), j.done) {
                (std::cmp::Ordering::Equal, None) => _ = ui.put(r, egui::Spinner::new().size(13.0)),
                (std::cmp::Ordering::Equal, Some(false)) => _ = ui.painter().circle_filled(r.center(), 5.0, RED),
                (std::cmp::Ordering::Greater, _) => _ = ui.painter().circle_stroke(r.center(), 4.5, Stroke::new(1.0, c(s.weak))),
                _ => _ = ui.painter().circle_filled(r.center(), 5.0, GREEN),
            }
            if k <= j.at { ui.label(&step.title) } else { ui.weak(&step.title) };
        });
    }
}

/// Lines of output; a place in a file (a traceback's) opens on a click.
pub fn log(ui: &mut Ui, lines: &[String], size: f32, s: &Scheme) -> Option<(PathBuf, usize)> {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r#"File "([^"<>]+)", line (\d+)|^((?:[A-Za-z]:)?[^\s:"]+\.py):(\d+): "#).unwrap());
    let font = FontId::monospace(size);
    let row = ui.fonts_mut(|f| f.row_height(&font)) + 1.0;
    let mut open = None;
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::both().auto_shrink(false).stick_to_bottom(true).show_rows(ui, row, lines.len(), |ui, r| {
        for l in &lines[r] {
            let place = re.captures(l).map(|m| (PathBuf::from(m.get(1).or(m.get(3)).unwrap().as_str()), m.get(2).or(m.get(4)).unwrap().as_str().parse::<usize>().unwrap_or(1)));
            let bad = ["Error", "Exception", "error:", "Traceback", "FAILED"].iter().any(|w| l.contains(w));
            let col = if place.is_some() { c(s.accent) } else if bad { RED } else if l.starts_with("$ ") { c(s.weak) } else { c(s.text) };
            let g = ui.painter().layout_no_wrap(l.clone(), font.clone(), col);
            let (at, resp) = ui.allocate_exact_size(vec2(g.size().x, row), if place.is_some() { Sense::click() } else { Sense::hover() });
            ui.painter().galley(at.min, g, col);
            if let Some((p, n)) = place {
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    open = Some((p, n.saturating_sub(1)));
                }
            }
        }
    });
    open
}
