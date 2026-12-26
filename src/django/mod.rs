//! Django projects: made anew (venv, packages, database, a site that works
//! at once), found in a folder, their packages.

pub mod docker;
pub mod release;
pub mod scan;
pub mod testing;
pub mod uv;

use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::Deserialize;

use crate::proc::{Step, command, find, output};
use crate::t;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Db {
    Sqlite,
    Postgres,
    Mysql,
}

impl Db {
    pub const ALL: [Db; 3] = [Db::Sqlite, Db::Postgres, Db::Mysql];
    pub fn name(self) -> &'static str {
        ["SQLite", "PostgreSQL", "MySQL / MariaDB"][self as usize]
    }
    pub fn port(self) -> &'static str {
        ["", "5432", "3306"][self as usize]
    }
}

/// A package offered with a new project, and what it needs in the settings.
pub struct Extra {
    pub package: &'static str,
    pub about: (&'static str, &'static str),
    app: &'static str,
    /// After SecurityMiddleware.
    middleware: &'static str,
    settings: &'static str,
}

const fn extra(package: &'static str, ru: &'static str, en: &'static str, app: &'static str, middleware: &'static str, settings: &'static str) -> Extra {
    Extra { package, about: (ru, en), app, middleware, settings }
}

const TOOLBAR: &str = "django-debug-toolbar";

pub const EXTRAS: &[Extra] = &[
    extra("djangorestframework", "REST API", "REST API", "rest_framework", "", "REST_FRAMEWORK = {\n    \"DEFAULT_PERMISSION_CLASSES\": [\"rest_framework.permissions.DjangoModelPermissionsOrAnonReadOnly\"],\n}"),
    extra("django-filter", "фильтры списков и API", "filters for lists and API", "django_filters", "", ""),
    extra("django-cors-headers", "запросы с другого домена (отдельный фронтенд)", "requests from another domain (a separate frontend)", "corsheaders", "corsheaders.middleware.CorsMiddleware", "CORS_ALLOWED_ORIGINS = env_list(\"CORS_ALLOWED_ORIGINS\")"),
    extra(TOOLBAR, "SQL и время каждой страницы при разработке", "each page's SQL and timing while developing", "", "", ""),
    extra("django-extensions", "shell_plus и другие команды", "shell_plus and other commands", "django_extensions", "", ""),
    extra("whitenoise", "раздача статики самим приложением", "static files served by the app itself", "", "whitenoise.middleware.WhiteNoiseMiddleware", ""),
    extra("Pillow", "картинки в моделях (ImageField)", "pictures in models (ImageField)", "", "", ""),
    extra("gunicorn", "сервер для релиза", "server for a release", "", "", ""),
    extra("pytest-django", "тесты на pytest", "tests with pytest", "", "", ""),
    extra("ruff", "проверка и форматирование кода", "code checks and formatting", "", "", ""),
];

#[derive(Clone, Debug)]
pub struct Plan {
    pub parent: PathBuf,
    pub name: String,
    pub python: String,
    /// "5.2" (its latest fix), "5.2.1", or empty for the newest.
    pub django: String,
    pub db: Db,
    pub host: String,
    pub port: String,
    pub base: String,
    pub user: String,
    pub password: String,
    /// Chosen in EXTRAS.
    pub extras: Vec<bool>,
    /// Others, by spaces.
    pub more: String,
    /// The ready site, not an empty project.
    pub ready: bool,
    pub admin: String,
    pub admin_password: String,
    pub git: bool,
    /// Dockerfile and compose.yaml for work on it.
    pub docker: bool,
    /// The database in a container, when there's an engine for it.
    pub db_docker: bool,
    pub engine: Option<docker::Engine>,
    /// What Compose calls it.
    pub tag: String,
}

impl Default for Plan {
    fn default() -> Self {
        Plan {
            parent: dirs::home_dir().unwrap_or_default(),
            name: "mysite".into(),
            python: String::new(),
            django: String::new(),
            db: Db::Sqlite,
            host: "localhost".into(),
            port: String::new(),
            base: "mysite".into(),
            user: String::new(),
            password: String::new(),
            extras: vec![false; EXTRAS.len()],
            more: String::new(),
            ready: true,
            admin: "admin".into(),
            admin_password: String::new(),
            git: true,
            docker: false,
            db_docker: true,
            engine: None,
            tag: String::new(),
        }
    }
}

fn secret() -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut b = [0u8; 60];
    getrandom::fill(&mut b).expect("the system's random numbers");
    b.iter().map(|x| ABC[(*x & 63) as usize] as char).collect()
}

/// The system's time zone, by name.
fn zone() -> String {
    let link = std::fs::read_link("/etc/localtime").unwrap_or_default();
    let s = link.to_string_lossy();
    s.split_once("zoneinfo/").map(|z| z.1.to_string()).filter(|z| z.contains('/')).unwrap_or_else(|| "UTC".into())
}

fn write(p: PathBuf, text: &str) -> Result<(), String> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))
}

/// Puts a text in the place of a known one of startproject's.
fn swap(s: &mut String, from: &str, to: &str) -> Result<(), String> {
    if !s.contains(from) {
        return Err(format!("{}: {from}", t("В settings.py нет ожидаемой строки", "settings.py hasn't got the line")));
    }
    *s = s.replacen(from, to, 1);
    Ok(())
}

impl Plan {
    pub fn dir(&self) -> PathBuf {
        self.parent.join(self.name.trim())
    }

    /// What's wrong with the answers.
    pub fn wrong(&self) -> Option<String> {
        let n = self.name.trim();
        let s = |a, b| Some(t(a, b).to_string());
        if n.is_empty() || n.contains(['/', '\\']) || n.starts_with(['.', '-']) {
            return s("Укажите имя проекта", "Give the project a name");
        }
        if !self.parent.is_dir() {
            return s("Папки для проекта нет", "The folder for the project isn't there");
        }
        if std::fs::read_dir(self.dir()).is_ok_and(|mut d| d.next().is_some()) || self.dir().is_file() {
            return s("Такая папка уже есть, и она не пустая", "There is such a folder already, and it isn't empty");
        }
        if self.python.is_empty() {
            return s("Выберите версию Python", "Choose a Python version");
        }
        let one_line = [&self.host, &self.port, &self.base, &self.user, &self.password].iter().all(|v| !v.contains('\n'));
        if self.db != Db::Sqlite && !self.db_inside() && (self.base.trim().is_empty() || self.user.trim().is_empty() || !one_line) {
            return s("Укажите имя базы и пользователя", "Give the database's name and user");
        }
        // (Compose reads .env as well, and takes a quote for the start of one.)
        if self.docker && self.db != Db::Sqlite && [&self.host, &self.base, &self.user, &self.password].iter().any(|v| v.trim().starts_with(['"', '\''])) {
            return s("С Docker имя базы, пользователь и пароль не могут начинаться с кавычки", "With Docker the database's name, user and password can't start with a quote");
        }
        if self.admin.trim().is_empty() || self.admin_password.is_empty() {
            return s("Придумайте логин и пароль администратора", "Think up the administrator's login and password");
        }
        if self.more.split_whitespace().any(|p| p.starts_with('-')) {
            return s("Дополнительные пакеты — только имена", "Other packages: names only");
        }
        None
    }

    fn has(&self, package: &str) -> bool {
        EXTRAS.iter().zip(&self.extras).any(|(e, on)| *on && e.package == package)
    }

    fn chosen(&self) -> impl Iterator<Item = &'static Extra> {
        EXTRAS.iter().zip(&self.extras).filter(|x| *x.1).map(|x| x.0)
    }

    pub fn packages(&self) -> Vec<String> {
        let d = self.django.trim();
        let mut v = vec![match d.split('.').count() {
            _ if d.is_empty() => "Django".to_string(),
            2 => format!("Django~={d}.0"),
            _ => format!("Django=={d}"),
        }];
        match self.db {
            Db::Sqlite => {}
            Db::Postgres => v.push("psycopg[binary]".into()),
            Db::Mysql => v.push("mysqlclient".into()),
        }
        v.extend(self.chosen().map(|e| e.package.to_string()));
        v.extend(self.more.split_whitespace().map(String::from));
        v
    }

    fn settings(&self, mut s: String) -> Result<String, String> {
        // (startproject runs black when the system has it: one kind of quotes
        // either way.)
        let re = regex::Regex::new(r#"'([^'"]*)'"#).unwrap();
        s = s.lines().map(|l| if l.trim_start().starts_with('#') { format!("{l}\n") } else { format!("{}\n", re.replace_all(l, "\"$1\"")) }).collect();
        swap(&mut s, "from pathlib import Path\n", "import sys\nfrom pathlib import Path\n\nfrom .env import env, env_list\n")?;
        let line = |s: &str, start: &str| s.lines().find(|l| l.starts_with(start)).map(String::from).unwrap_or(start.into());
        let l = line(&s, "SECRET_KEY = ");
        swap(&mut s, &l, "SECRET_KEY = env(\"SECRET_KEY\")")?;
        swap(&mut s, "DEBUG = True", "DEBUG = env(\"DEBUG\", \"0\") == \"1\"")?;
        swap(&mut s, "ALLOWED_HOSTS = []", "ALLOWED_HOSTS = env_list(\"ALLOWED_HOSTS\")\nCSRF_TRUSTED_ORIGINS = env_list(\"CSRF_TRUSTED_ORIGINS\")")?;
        let mut apps = String::new();
        for e in self.chosen().filter(|e| !e.app.is_empty()) {
            apps += &format!("    \"{}\",\n", e.app);
        }
        if self.ready {
            apps += "    \"main\",\n";
        }
        swap(&mut s, "    \"django.contrib.staticfiles\",\n", &format!("    \"django.contrib.staticfiles\",\n{apps}"))?;
        let mut mid = String::new();
        for e in self.chosen().filter(|e| !e.middleware.is_empty()) {
            mid += &format!("    \"{}\",\n", e.middleware);
        }
        const SEC: &str = "    \"django.middleware.security.SecurityMiddleware\",\n";
        swap(&mut s, SEC, &format!("{SEC}{mid}"))?;
        swap(&mut s, "\"DIRS\": []", "\"DIRS\": [BASE_DIR / \"templates\"]")?;
        if self.db != Db::Sqlite {
            let a = s.find("DATABASES = {").ok_or("DATABASES")?;
            let z = a + s[a..].find("\n}\n").ok_or("DATABASES")? + 3;
            let engine = if self.db == Db::Postgres { "postgresql" } else { "mysql" };
            s.replace_range(a..z, &format!("DATABASES = {{\n    \"default\": {{\n        \"ENGINE\": \"django.db.backends.{engine}\",\n        \"NAME\": env(\"DB_NAME\"),\n        \"USER\": env(\"DB_USER\"),\n        \"PASSWORD\": env(\"DB_PASSWORD\", \"\"),\n        \"HOST\": env(\"DB_HOST\", \"localhost\"),\n        \"PORT\": env(\"DB_PORT\", \"{}\"),\n    }}\n}}\n", self.db.port()));
        }
        if t("ru", "en") == "ru" {
            swap(&mut s, "LANGUAGE_CODE = \"en-us\"", "LANGUAGE_CODE = \"ru\"")?;
        }
        swap(&mut s, "TIME_ZONE = \"UTC\"", &format!("TIME_ZONE = \"{}\"", zone()))?;
        s = s.trim_end().to_string();
        s += "\nSTATIC_ROOT = BASE_DIR / \"staticfiles\"\nSTATICFILES_DIRS = [BASE_DIR / \"static\"]\n\nMEDIA_URL = \"media/\"\nMEDIA_ROOT = BASE_DIR / \"media\"\n";
        for e in self.chosen().filter(|e| !e.settings.is_empty()) {
            s += &format!("\n{}\n", e.settings);
        }
        if self.has(TOOLBAR) {
            s += "\nif DEBUG and \"test\" not in sys.argv:\n    INSTALLED_APPS += [\"debug_toolbar\"]\n    MIDDLEWARE.insert(1, \"debug_toolbar.middleware.DebugToolbarMiddleware\")\n    INTERNAL_IPS = [\"127.0.0.1\"]\n";
        } else {
            s = s.replacen("import sys\n", "", 1);
        }
        Ok(s)
    }

    fn urls(&self) -> String {
        let mut s = String::from("from django.conf import settings\nfrom django.conf.urls.static import static\nfrom django.contrib import admin\nfrom django.urls import include, path\n\nurlpatterns = [\n    path(\"admin/\", admin.site.urls),\n");
        if self.has("djangorestframework") {
            s += "    path(\"api-auth/\", include(\"rest_framework.urls\")),\n";
        }
        if self.ready {
            s += "    path(\"\", include(\"main.urls\")),\n";
        }
        s += "]\n\nif settings.DEBUG:\n    urlpatterns += static(settings.MEDIA_URL, document_root=settings.MEDIA_ROOT)\n";
        if self.has(TOOLBAR) {
            s += "    if \"debug_toolbar\" in settings.INSTALLED_APPS:\n        urlpatterns += [path(\"__debug__/\", include(\"debug_toolbar.urls\"))]\n";
        }
        if !s.contains("include(") {
            s = s.replacen("import include, path", "import path", 1);
        }
        s
    }

    fn env_file(&self, example: bool) -> String {
        let mut s = format!("SECRET_KEY={}\nDEBUG=1\nALLOWED_HOSTS=localhost,127.0.0.1\n", if example { String::new() } else { secret() });
        if self.db != Db::Sqlite {
            let port = if self.port.trim().is_empty() { self.db.port() } else { self.port.trim() };
            s += &format!("DB_NAME={}\nDB_USER={}\nDB_PASSWORD={}\nDB_HOST={}\nDB_PORT={port}\n", self.base.trim(), if example && !self.db_inside() { "" } else { self.user.trim() }, if example { "" } else { &self.password }, self.host.trim());
        }
        if self.has("django-cors-headers") {
            s += "CORS_ALLOWED_ORIGINS=http://localhost:5173\n";
        }
        if self.docker {
            s += &if example { "# Docker\nAPP_USER=\nSITE_PORT=8000\n".to_string() } else { self.docker_env() };
        }
        s
    }

    fn write_config(&self) -> Result<(), String> {
        let d = self.dir();
        let f = d.join("config/settings.py");
        let s = std::fs::read_to_string(&f).map_err(|e| e.to_string())?;
        // (Done already when the step is run again.)
        if !s.contains("from .env import") {
            write(f, &self.settings(s)?)?;
        }
        write(d.join("config/urls.py"), &self.urls())?;
        write(d.join("config/env.py"), include_str!("env.py"))?;
        write(d.join(".env"), &self.env_file(false))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(d.join(".env"), std::fs::Permissions::from_mode(0o600));
        }
        write(d.join(".env.example"), &self.env_file(true))?;
        write(d.join(".gitignore"), ".venv/\n__pycache__/\n*.pyc\n.env\ndb.sqlite3\nstaticfiles/\nmedia/\nrelease/\n")?;
        write(d.join(".python-version"), &format!("{}\n", self.python))?;
        write(d.join("bootstrap.py"), include_str!("bootstrap.py"))?;
        if self.docker {
            for (p, text) in self.docker_files() {
                write(d.join(p), &text)?;
            }
        }
        if self.has("pytest-django") {
            write(d.join("pytest.ini"), "[pytest]\nDJANGO_SETTINGS_MODULE = config.settings\npython_files = tests.py test_*.py\n")?;
        }
        std::fs::create_dir_all(d.join("templates")).map_err(|e| e.to_string())?;
        write(d.join("static/site.css"), if self.ready { include_str!("main/site.css") } else { "" })?;
        if self.ready {
            for (p, text) in [
                ("main/__init__.py", ""),
                ("main/apps.py", "from django.apps import AppConfig\n\n\nclass MainConfig(AppConfig):\n    default_auto_field = \"django.db.models.BigAutoField\"\n    name = \"main\"\n    verbose_name = \"Сайт\"\n"),
                ("main/migrations/__init__.py", ""),
                ("main/management/__init__.py", ""),
                ("main/management/commands/__init__.py", ""),
                ("main/management/commands/demo.py", include_str!("main/demo.py")),
                ("main/models.py", include_str!("main/models.py")),
                ("main/admin.py", include_str!("main/admin.py")),
                ("main/views.py", include_str!("main/views.py")),
                ("main/urls.py", include_str!("main/urls.py")),
                ("main/tests.py", include_str!("main/tests.py")),
                ("templates/base.html", include_str!("main/base.html")),
                ("templates/main/article_list.html", include_str!("main/article_list.html")),
                ("templates/main/article_detail.html", include_str!("main/article_detail.html")),
            ] {
                write(d.join(p), text)?;
            }
        }
        write(
            d.join("README.md"),
            &format!(
                "# {}\n\nDjango, {}, Python {}.\n\n{}\n\n```\npython bootstrap.py\n```\n{}",
                self.name.trim(),
                self.db.name(),
                self.python,
                t("Развернуть у себя после клонирования (venv, зависимости, .env, база):", "Set up after a clone (venv, dependencies, .env, database):"),
                if self.docker { format!("\n{}\n\n```\npython bootstrap.py --docker\n```\n", t("Или в Docker, без venv:", "Or in Docker, without a venv:")) } else { String::new() }
            ),
        )
    }

    pub fn steps(&self) -> Vec<Step> {
        uv::with(self.settled().all_steps())
    }

    fn all_steps(&self) -> Vec<Step> {
        let d = self.dir();
        let uv = uv::path();
        let py = python_in(&d.join(".venv"));
        let pys = py.to_string_lossy().into_owned();
        let p = |f: fn(&Plan) -> Result<(), String>| {
            let me = self.clone();
            move || f(&me)
        };
        let manage = |title: &str, a: &[&str]| Step::run(title, &d, py.clone(), &[&["manage.py"], a].concat());
        let mut v = vec![
            Step::make(t("Папка проекта", "The project's folder"), p(|me| std::fs::create_dir_all(me.dir()).map_err(|e| e.to_string()))),
            Step::run(format!("Python {} + venv", self.python), &d, uv.clone(), &["venv", "--seed", "--allow-existing", "--python", &self.python, ".venv"]),
        ];
        let packs = self.packages();
        let mut a = vec!["pip", "install", "--python", &pys];
        a.extend(packs.iter().map(String::as_str));
        v.push(Step::run(t("Django и зависимости", "Django and dependencies"), &d, uv, &a));
        let start = self.clone();
        v.push(Step::make(t("Проект Django", "Django project"), move || {
            if start.dir().join("manage.py").exists() {
                return Ok(());
            }
            let mut c = command(&python_in(&start.dir().join(".venv")), &start.dir());
            c.args(["-m", "django", "startproject", "config", "."]);
            output(c).map(|_| ())
        }));
        v.push(Step::make(t("Настройки и шаблон", "Settings and template"), p(Plan::write_config)));
        if let Some(e) = self.engine.as_ref().filter(|_| self.db_inside()) {
            v.extend(e.db(&d, &py));
        } else if self.db != Db::Sqlite {
            v.push(Step::run(t("База данных", "Database"), &d, py.clone(), &["-c", include_str!("create_db.py")]));
        }
        if self.ready {
            v.push(manage(t("Миграции", "Migrations"), &["makemigrations", "main"]));
        }
        v.push(manage(t("Таблицы в базе", "Tables in the database"), &["migrate"]));
        if self.ready {
            v.push(manage(t("Пример статей", "Example articles"), &["demo"]));
        }
        v.push(
            Step::run(t("Администратор", "Administrator"), &d, py.clone(), &["-c", include_str!("create_admin.py")])
                .env("VERSTAK_ADMIN", self.admin.trim())
                .env("DJANGO_SUPERUSER_PASSWORD", &self.admin_password),
        );
        v.push(Step::make("requirements.txt", p(|me| freeze(&me.dir(), &python_in(&me.dir().join(".venv"))))));
        v.push(manage(t("Проверка", "Check"), &["check"]));
        if self.git && find("git").is_some() {
            v.push(Step::run("git", &d, "git", &["init", "-q", "-b", "main"]));
        }
        v
    }
}

/// Written by the IDE: rewritten when packages change; one without the
/// mark is somebody's own and stays as it is.
const MARK: &str = "# verstak: pip install -r requirements.txt\n";

pub fn frozen_by_us(dir: &Path) -> bool {
    match std::fs::read_to_string(dir.join("requirements.txt")) {
        Ok(s) => s.starts_with(MARK),
        Err(_) => true,
    }
}

pub fn freeze(dir: &Path, python: &Path) -> Result<(), String> {
    let mut c = command(&uv::path(), dir);
    c.args(["pip", "freeze", "--python"]).arg(python);
    let list = output(c)?;
    // (What --seed put there isn't the project's.)
    let list: String = list.lines().filter(|l| !["pip==", "setuptools==", "wheel=="].iter().any(|p| l.starts_with(p))).map(|l| format!("{l}\n")).collect();
    write(dir.join("requirements.txt"), &format!("{MARK}{list}"))
}

pub fn python_in(venv: &Path) -> PathBuf {
    venv.join(if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" })
}

/// A project of ours just cloned: what sets it up.
pub fn can_prepare(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("bootstrap.py")).is_ok_and(|s| s.starts_with("\"\"\"Sets the project up after a clone"))
}

/// …by a Python uv finds or brings, as another user may have none.
pub fn prepare(dir: &Path) -> Vec<Step> {
    let uv = uv::path();
    let mut path: Vec<PathBuf> = uv.parent().map(Path::to_path_buf).into_iter().collect();
    path.extend(std::env::var_os("PATH").iter().flat_map(std::env::split_paths));
    let v = std::fs::read_to_string(dir.join(".python-version")).unwrap_or_default();
    let mut args = vec!["run", "--no-project"];
    if !v.trim().is_empty() {
        args.extend(["--python", v.trim()]);
    }
    args.push("bootstrap.py");
    let path = std::env::join_paths(path).unwrap_or_default();
    uv::with(vec![Step::run("bootstrap.py", dir, uv, &args).env("PATH", &path.to_string_lossy())])
}

/// What the open folder is.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Project {
    /// The venv's interpreter.
    pub python: Option<PathBuf>,
    /// Where manage.py is.
    pub manage: Option<PathBuf>,
    /// It has our compose.yaml; whether with a database.
    pub docker: Option<bool>,
}

pub fn detect(dir: &Path) -> Project {
    let python = [".venv", "venv", "env"].iter().map(|v| python_in(&dir.join(v))).find(|p| p.exists());
    let manage = std::iter::once(dir.to_path_buf()).chain(crate::files::list(dir).into_iter().filter(|e| e.dir && !e.name.starts_with('.') && e.name != "node_modules").map(|e| e.path)).find(|d| d.join("manage.py").is_file());
    let docker = manage.as_deref().and_then(docker::has_db);
    Project { python, manage, docker }
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Package {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub latest_version: Option<String>,
}

pub fn packages(dir: &Path, python: &Path, outdated: bool) -> Result<Vec<Package>, String> {
    let mut c = command(&find("uv").ok_or(NO_UV)?, dir);
    c.args(["pip", "list", "--format", "json", "--python"]).arg(python);
    if outdated {
        c.arg("--outdated");
    }
    serde_json::from_str(&output(c)?).map_err(|e| e.to_string())
}

pub const NO_UV: &str = "uv is not installed: https://docs.astral.sh/uv/";

#[derive(Clone, Debug, PartialEq)]
pub struct Python {
    pub minor: String,
    pub full: String,
    pub here: bool,
}

/// CPython's versions, one of each minor, the newest first.
pub fn pythons() -> Result<Vec<Python>, String> {
    #[derive(Deserialize)]
    struct Row {
        version: String,
        path: Option<String>,
        implementation: String,
        #[serde(default)]
        variant: String,
    }
    let mut c = command(&find("uv").ok_or(NO_UV)?, Path::new("."));
    c.args(["python", "list", "--output-format", "json"]).stderr(Stdio::null());
    let rows: Vec<Row> = serde_json::from_str(&output(c)?).map_err(|e| e.to_string())?;
    let mut v: Vec<Python> = Vec::new();
    for r in rows.into_iter().filter(|r| r.implementation == "cpython" && (r.variant.is_empty() || r.variant == "default")) {
        let n = numbers(&r.version);
        if n.len() != 3 || !r.version.chars().all(|c| c.is_ascii_digit() || c == '.') {
            continue;
        }
        let minor = format!("{}.{}", n[0], n[1]);
        match v.iter_mut().find(|p| p.minor == minor) {
            // (An installed one is what a venv of this minor gets.)
            Some(p) if !p.here && r.path.is_some() => (p.full, p.here) = (r.version, true),
            Some(_) => {}
            None => v.push(Python { minor, full: r.version, here: r.path.is_some() }),
        }
    }
    v.sort_by_key(|p| std::cmp::Reverse(numbers(&p.minor)));
    Ok(v)
}

pub fn numbers(v: &str) -> Vec<u32> {
    v.split('.').map_while(|p| p.parse().ok()).collect()
}

#[derive(Clone, Debug)]
pub struct Release {
    pub series: String,
    pub full: String,
    pub lts: bool,
    /// Pythons it was made for.
    pub pythons: Vec<String>,
}

fn get(url: &str) -> Result<serde_json::Value, String> {
    let a: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(20))).build().into();
    a.get(url).call().map_err(|e| e.to_string())?.body_mut().with_config().limit(50_000_000).read_json().map_err(|e| e.to_string())
}

/// Django's series on PyPI, the newest first.
pub fn releases() -> Result<Vec<Release>, String> {
    let all = get("https://pypi.org/pypi/Django/json")?;
    let mut last: std::collections::BTreeMap<(u32, u32), Vec<u32>> = Default::default();
    for (v, files) in all["releases"].as_object().into_iter().flatten() {
        let n = numbers(v);
        let live = files.as_array().is_some_and(|f| f.iter().any(|f| f["yanked"] != true));
        if n.len() >= 2 && n[0] >= 4 && live && v.split('.').all(|p| p.parse::<u32>().is_ok()) {
            let e = last.entry((n[0], n[1])).or_default();
            *e = e.clone().max(n);
        }
    }
    let newest: Vec<Vec<u32>> = last.into_values().rev().take(6).collect();
    let jobs: Vec<_> = newest
        .into_iter()
        .map(|n| {
            std::thread::spawn(move || {
                let full = n.iter().map(u32::to_string).collect::<Vec<_>>().join(".");
                let d = get(&format!("https://pypi.org/pypi/Django/{full}/json"))?;
                let pythons = d["info"]["classifiers"].as_array().into_iter().flatten().filter_map(|c| c.as_str()?.strip_prefix("Programming Language :: Python :: ")).filter(|p| p.contains('.')).map(String::from).collect();
                Ok(Release { series: format!("{}.{}", n[0], n[1]), full, lts: n[1] == 2, pythons })
            })
        })
        .collect();
    jobs.into_iter().map(|j| j.join().map_err(|_| "?".to_string())?).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proc::Job;

    fn plan(name: &str) -> Plan {
        let parent = std::env::temp_dir().join(format!("verstak-dj-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&parent).unwrap();
        Plan { parent, name: "мой сайт".into(), python: "3.13".into(), admin_password: "pa ss'1".into(), ..Default::default() }
    }

    fn finish(steps: Vec<Step>) -> Job {
        let mut j = Job::start("new", steps, &Default::default());
        while !j.poll() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        j
    }

    #[test]
    fn wrong_answers() {
        let mut p = plan("wrong");
        assert_eq!(p.wrong(), None);
        p.name = "../x".into();
        assert!(p.wrong().is_some());
        p.name = "x".into();
        p.db = Db::Postgres;
        assert!(p.wrong().is_some());
        p.user = "me".into();
        assert_eq!(p.wrong(), None);
        std::fs::create_dir_all(p.dir().join("a")).unwrap();
        assert!(p.wrong().is_some());
        std::fs::remove_dir_all(&p.parent).unwrap();
        p.django = "5.2".into();
        assert_eq!(p.packages(), ["Django~=5.2.0", "psycopg[binary]"]);
        p.django = "5.2.1".into();
        assert_eq!(p.packages()[0], "Django==5.2.1");
    }

    fn check(p: &Plan) {
        let d = p.dir();
        let j = finish(p.steps());
        assert_eq!(j.done, Some(true), "{}", j.lines.join("\n"));
        assert!(!j.lines.iter().any(|l| l.contains(&p.admin_password)));
        let py = python_in(&d.join(".venv"));
        let py_run = |a: &[&str]| {
            let mut c = command(&py, &d);
            c.args(a);
            output(c).unwrap()
        };
        if p.ready {
            py_run(&["manage.py", "test"]);
        }
        // The administrator gets in, and sees the models.
        let code = format!("from django.test import Client\nc = Client(SERVER_NAME='localhost')\nassert c.login(username='admin', password={:?})\nfor u in ['/admin/', {}]:\n    r = c.get(u); assert r.status_code == 200, (u, r.status_code)\nprint('fine')", p.admin_password, if p.ready { "'/', '/admin/main/article/', '/articles/it-works/'" } else { "'/admin/auth/user/'" });
        assert!(py_run(&["manage.py", "shell", "-c", &code]).contains("fine"));
        let req = std::fs::read_to_string(d.join("requirements.txt")).unwrap();
        assert!(req.contains("django==") && !req.contains("\npip=="), "{req}");
        assert_eq!(detect(&d), Project { python: Some(py), manage: Some(d.clone()), docker: p.docker.then(|| p.db_inside()) });
    }

    /// Needs the network: `cargo test real_ -- --ignored`.
    #[test]
    #[ignore]
    fn real_project_with_everything() {
        let mut p = plan("all");
        p.extras = vec![true; EXTRAS.len()];
        check(&p);
        // Another user: a copy without what git leaves out, one command.
        let to = p.parent.join("clone");
        std::fs::create_dir_all(&to).unwrap();
        let mut c = command(Path::new("sh"), &p.dir());
        c.args(["-c", "tar c --exclude=.venv --exclude=.env --exclude=db.sqlite3 . | tar x -C \"$0\""]).arg(&to);
        output(c).unwrap();
        let mut c = command(Path::new("python3"), &to);
        c.arg("bootstrap.py");
        let out = output(c).unwrap();
        assert!(out.contains("Ready"), "{out}");
        assert!(to.join("db.sqlite3").exists());
        std::fs::remove_dir_all(&p.parent).unwrap();
    }

    #[test]
    #[ignore]
    fn real_empty_lts() {
        let p = Plan { ready: false, django: "5.2".into(), python: "3.12".into(), ..plan("lts") };
        check(&p);
        assert!(std::fs::read_to_string(p.dir().join("requirements.txt")).unwrap().contains("django==5.2."));
        std::fs::remove_dir_all(&p.parent).unwrap();
    }

    /// VERSTAK_TEST_PG=port:user:password
    #[test]
    #[ignore]
    fn real_postgres() {
        let Ok(v) = std::env::var("VERSTAK_TEST_PG") else { return };
        let v: Vec<&str> = v.split(':').collect();
        let p = Plan { db: Db::Postgres, port: v[0].into(), user: v[1].into(), password: v[2].into(), base: "my-site".into(), ..plan("pg") };
        check(&p);
        std::fs::remove_dir_all(&p.parent).unwrap();
    }

    #[test]
    #[ignore]
    fn real_versions() {
        let r = releases().unwrap();
        println!("{r:?}\n{:?}", pythons().unwrap());
        assert!(r.iter().any(|r| r.series == "5.2" && r.lts && r.pythons.contains(&"3.13".to_string())));
        assert!(pythons().unwrap().iter().any(|p| p.minor == "3.13" && p.here));
    }
}
