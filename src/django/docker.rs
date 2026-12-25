//! Containers for work on a project: whether the system has them, and the
//! files a new project gets. (A release has its own: release.rs.)

use std::net::TcpListener;
use std::path::{Path, PathBuf};

use super::{Db, Plan};
use crate::proc::{Step, command, output};
use crate::t;

/// What runs `compose`.
#[derive(Clone, Debug, PartialEq)]
pub struct Engine {
    pub name: String,
    program: PathBuf,
    args: Vec<String>,
    /// Whom the site runs as in there: files it makes in the project's folder
    /// have to be the user's own.
    user: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Ready(Engine),
    Missing,
    /// It's there, but without Compose.
    NoCompose(&'static str),
    /// It's there and doesn't answer.
    Off(&'static str),
    /// The user isn't let in.
    Denied,
}

impl State {
    pub fn engine(&self) -> Option<&Engine> {
        if let State::Ready(e) = self { Some(e) } else { None }
    }

    /// In a few words, and what to do about it.
    pub fn words(&self) -> (String, String) {
        let s = |a: String, b: &str| (a, b.to_string());
        match self {
            State::Ready(e) => s(format!("{} {}", e.name, t("работает", "works")), ""),
            State::Missing => s(t("Docker не найден в системе", "Docker isn't found in the system").into(), t("Файлы для Docker можно создать и без него, запускать будет нечем.", "The files can be made without it, but there's nothing to run them.")),
            State::NoCompose(n) => s(format!("{n}: {}", t("не хватает Compose", "Compose is missing")), if *n == "Podman" { t("Поставьте пакет podman-compose.", "Install the package podman-compose.") } else { t("Поставьте пакет docker-compose (в Debian и Ubuntu — docker-compose-plugin).", "Install the package docker-compose (docker-compose-plugin in Debian and Ubuntu).") }),
            State::Off(n) => s(format!("{n} {}", t("установлен, но не запущен", "is installed but isn't running")), if !cfg!(target_os = "linux") { t("Запустите его приложение.", "Start its application.") } else { "sudo systemctl start docker" }),
            State::Denied => s(t("Docker запущен, но у вас нет к нему доступа", "Docker is running, but you have no access to it").into(), t("sudo usermod -aG docker $USER, затем войдите в систему заново.", "sudo usermod -aG docker $USER, then log in again.")),
        }
    }
}

pub const HOW: &str = "https://docs.docker.com/get-started/get-docker/";

pub fn look() -> State {
    // (For tests, and for one put somewhere unusual.)
    if let Ok(v) = std::env::var("VERSTAK_COMPOSE") {
        let mut w = v.split_whitespace().map(String::from);
        if let Some(p) = w.next() {
            let user = if v.contains("podman") { ROOT.into() } else { me() };
            return State::Ready(Engine { name: "Compose".into(), program: p.into(), args: w.collect(), user });
        }
    }
    look_in(&crate::os::find)
}

const ROOT: &str = "0:0";

/// The user's numbers where files of a container are the user's by them.
/// (Docker Desktop and rootless ones do it by themselves.)
fn me() -> String {
    #[cfg(target_os = "linux")]
    if let Some(m) = dirs::home_dir().and_then(|h| h.metadata().ok()) {
        use std::os::unix::fs::MetadataExt;
        return format!("{}:{}", m.uid(), m.gid());
    }
    ROOT.into()
}

fn look_in(find: &dyn Fn(&str) -> Option<PathBuf>) -> State {
    let ask = |p: &Path, a: &[&str]| {
        let mut c = command(p, Path::new("."));
        c.args(a);
        output(c)
    };
    let compose = |own: &Path, other: &str| -> Option<(PathBuf, Vec<String>)> {
        if ask(own, &["compose", "version"]).is_ok() {
            return Some((own.into(), vec!["compose".into()]));
        }
        find(other).filter(|p| ask(p, &["version"]).is_ok()).map(|p| (p, Vec::new()))
    };
    let mut bad = State::Missing;
    // (The package podman-docker calls itself docker.)
    let docker = find("docker").filter(|p| !ask(p, &["--version"]).unwrap_or_default().to_lowercase().contains("podman"));
    if let Some(p) = docker {
        match ask(&p, &["info", "--format", "{{.ServerVersion}} {{.SecurityOptions}}"]) {
            // (Older ones say of a dead server in the output, and end well.)
            Ok(o) if o.trim().starts_with(|c: char| c.is_ascii_digit()) => match compose(&p, "docker-compose") {
                Some((program, args)) => {
                    let user = if o.contains("rootless") { ROOT.into() } else { me() };
                    return State::Ready(Engine { name: format!("Docker {}", o.split_whitespace().next().unwrap_or("")), program, args, user });
                }
                None => bad = State::NoCompose("Docker"),
            },
            Err(e) if e.contains("permission denied") => bad = State::Denied,
            _ => bad = State::Off("Docker"),
        }
    }
    if let Some(p) = find("podman") {
        let works = ask(&p, &["info", "--format", "{{.Version.Version}}"]);
        match (works, compose(&p, "podman-compose")) {
            (Ok(v), Some((program, args))) => return State::Ready(Engine { name: format!("Podman {}", v.trim()), program, args, user: ROOT.into() }),
            _ if bad != State::Missing => {}
            (Ok(_), None) => bad = State::NoCompose("Podman"),
            (Err(_), _) => bad = State::Off("Podman"),
        }
    }
    bad
}

impl Engine {
    pub fn step(&self, title: &str, dir: &Path, args: &[&str]) -> Step {
        let all: Vec<&str> = self.args.iter().map(String::as_str).chain(args.iter().copied()).collect();
        Step::run(title, dir, self.program.clone(), &all).env("APP_USER", &self.user)
    }

    /// The database's container started, and answering.
    pub fn db(&self, dir: &Path, python: &Path) -> Vec<Step> {
        vec![
            self.step(t("База в контейнере", "The database's container"), dir, &["up", "-d", "db"]),
            Step::run(t("Ожидание базы", "Waiting for the database"), dir, python, &["-c", include_str!("wait_db.py")]),
        ]
    }
}

const MARK: &str = "# verstak: ";

/// The folder's compose.yaml, when it's one of ours: whether it has a database.
pub fn has_db(dir: &Path) -> Option<bool> {
    let s = std::fs::read_to_string(dir.join("compose.yaml")).ok()?;
    s.starts_with(MARK).then(|| s.lines().any(|l| l.trim_end() == "  db:"))
}

pub fn free_port(host: &str, from: u16) -> u16 {
    (from..from.saturating_add(50)).find(|p| TcpListener::bind((host, *p)).is_ok()).unwrap_or(from)
}

fn hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("the system's random numbers");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Plan {
    /// The database is in a container too.
    pub fn db_inside(&self) -> bool {
        self.docker && self.db_docker && self.db != Db::Sqlite && self.engine.is_some()
    }

    /// The answers that needn't be asked for.
    pub(super) fn settled(&self) -> Plan {
        let mut p = self.clone();
        let name = super::release::slug(&self.name);
        // (Its volumes go by the name: one like it, made before, has a
        // database with another password.)
        p.tag = format!("{name}-{}", hex(2));
        if self.db_inside() {
            // (Not "localhost": MySQL's client takes it for a socket.)
            p.host = "127.0.0.1".into();
            p.port = free_port("127.0.0.1", self.db.port().parse().unwrap_or(0)).to_string();
            p.base = name.replace('-', "_");
            // (MySQL's own user may not make a database for tests.)
            p.user = if self.db == Db::Mysql { "root" } else { "app" }.into();
            p.password = hex(16);
        }
        p
    }

    pub(super) fn docker_env(&self) -> String {
        format!("# Docker\nAPP_USER={}\nSITE_PORT=8000\n", self.engine.as_ref().map_or_else(me, |e| e.user.clone()))
    }

    pub(super) fn docker_files(&self) -> Vec<(&'static str, String)> {
        let mut d = format!("FROM docker.io/library/python:{}-slim\n", self.python);
        if self.db == Db::Mysql {
            d += "RUN apt-get update && apt-get install -y --no-install-recommends gcc pkg-config default-libmysqlclient-dev && rm -rf /var/lib/apt/lists/*\n";
        }
        d += "ENV PYTHONUNBUFFERED=1 PYTHONDONTWRITEBYTECODE=1 HOME=/tmp\nWORKDIR /app\nCOPY requirements.txt .\nRUN pip install --no-cache-dir -r requirements.txt\nCOPY . .\nEXPOSE 8000\nCMD [\"python\", \"manage.py\", \"runserver\", \"0.0.0.0:8000\"]\n";

        let mut c = format!("{MARK}{}\n", t("сайт для разработки: docker compose up --build", "the site for development: docker compose up --build"));
        c += &format!("name: {}\n\nservices:\n  web:\n    build: .\n    init: true\n    user: \"${{APP_USER:-0:0}}\"\n", self.tag);
        c += "    command: [\"sh\", \"-c\", \"python manage.py migrate --noinput && exec python manage.py runserver 0.0.0.0:8000\"]\n    volumes:\n      - .:/app:z\n    ports:\n      - \"127.0.0.1:${SITE_PORT:-8000}:8000\"\n";
        if self.db_inside() {
            let (image, at, port, env, test) = if self.db == Db::Mysql {
                ("mysql:8.4", "/var/lib/mysql", 3306, "      MYSQL_DATABASE: \"${DB_NAME}\"\n      MYSQL_ROOT_PASSWORD: \"${DB_PASSWORD}\"\n", "mysqladmin ping -h 127.0.0.1 -uroot -p$$MYSQL_ROOT_PASSWORD")
            } else {
                ("postgres:17-alpine", "/var/lib/postgresql/data", 5432, "      POSTGRES_DB: \"${DB_NAME}\"\n      POSTGRES_USER: \"${DB_USER}\"\n      POSTGRES_PASSWORD: \"${DB_PASSWORD}\"\n", "pg_isready -h 127.0.0.1 -U $$POSTGRES_USER")
            };
            c += &format!("    environment:\n      DB_HOST: db\n      DB_PORT: \"{port}\"\n    depends_on:\n      db:\n        condition: service_healthy\n");
            c += &format!("\n  db:\n    image: docker.io/library/{image}\n    environment:\n{env}    ports:\n      - \"127.0.0.1:${{DB_PORT}}:{port}\"\n    volumes:\n      - db:{at}\n    healthcheck:\n      test: [\"CMD-SHELL\", \"{test}\"]\n      interval: 3s\n      timeout: 5s\n      retries: 40\n\nvolumes:\n  db:\n");
        } else if self.db != Db::Sqlite && matches!(self.host.trim(), "localhost" | "127.0.0.1") {
            // (This computer, as seen from a container.)
            c += "    environment:\n      DB_HOST: host.docker.internal\n    extra_hosts:\n      - \"host.docker.internal:host-gateway\"\n";
        }
        vec![("Dockerfile", d), ("compose.yaml", c), (".dockerignore", ".venv\n.git\n.env\n**/__pycache__\ndb.sqlite3\nmedia\nstaticfiles\nrelease\n".into())]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Programs that answer as the real ones do.
    #[cfg(unix)]
    #[test]
    fn what_the_system_has() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("verstak-docker-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let put = |name: &str, body: &str| {
            let p = d.join(name);
            // (Written aside: a file still open for writing can't be run.)
            let tmp = d.join("tmp");
            std::fs::write(&tmp, format!("#!/bin/sh\ncase \"$1\" in\n{body}\nesac\n")).unwrap();
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::rename(tmp, p).unwrap();
        };
        let look = || {
            // (Another test's fork may hold the file for a moment.)
            std::thread::sleep(std::time::Duration::from_millis(30));
            look_in(&|n| Some(d.join(n)).filter(|p| p.exists()))
        };
        assert_eq!(look(), State::Missing);
        put("docker", "--version) echo Docker version 28;; info) echo 'Cannot connect to the Docker daemon' >&2; exit 1;; compose) echo v2;;");
        assert_eq!(look(), State::Off("Docker"));
        put("docker", "info) echo 'permission denied while trying to connect' >&2; exit 1;; compose) echo v2;;");
        assert_eq!(look(), State::Denied);
        put("docker", "info) echo '28.1.0 [name=seccomp]';; *) exit 1;;");
        assert_eq!(look(), State::NoCompose("Docker"));
        put("docker-compose", "version) echo 2;;");
        let e = look().engine().cloned().unwrap();
        assert_eq!((e.name.as_str(), &e.program, e.args.len(), e.user), ("Docker 28.1.0", &d.join("docker-compose"), 0, me()));
        put("docker", "info) echo '28.1.0 [name=rootless]';; compose) echo v2;; *) exit 1;;");
        let e = look().engine().cloned().unwrap();
        assert_eq!((e.args, e.user.as_str()), (vec!["compose".to_string()], ROOT));
        // Podman under docker's name, first without Compose.
        std::fs::remove_file(d.join("docker-compose")).unwrap();
        put("docker", "--version) echo podman version 6;; *) exit 1;;");
        put("podman", "info) echo 6.2.1;; *) exit 1;;");
        assert_eq!(look(), State::NoCompose("Podman"));
        put("podman-compose", "version) echo 1;;");
        assert_eq!(look().engine().unwrap().name, "Podman 6.2.1");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn files() {
        let e = Engine { name: "Docker".into(), program: "docker".into(), args: vec!["compose".into()], user: "1000:1000".into() };
        let p = Plan { name: "Мой shop".into(), python: "3.13".into(), docker: true, db: Db::Postgres, engine: Some(e), ..Default::default() };
        let s = p.settled();
        assert!(s.tag.starts_with("shop-") && s.base == "shop" && s.user == "app" && s.password.len() == 32, "{s:?}");
        let f = |p: &Plan, n: &str| p.docker_files().into_iter().find(|f| f.0 == n).unwrap().1;
        assert!(f(&s, "compose.yaml").contains("condition: service_healthy") && f(&s, "compose.yaml").contains("127.0.0.1:${DB_PORT}:5432"));
        assert!(f(&s, "Dockerfile").starts_with("FROM docker.io/library/python:3.13-slim\n"));
        // No Docker here: the database is somebody else's, the files are made.
        let s = Plan { engine: None, user: "me".into(), ..p.clone() }.settled();
        assert!(!s.db_inside() && s.user == "me" && f(&s, "compose.yaml").contains("host.docker.internal"));
        let s = Plan { db: Db::Sqlite, ..p }.settled();
        assert!(!f(&s, "compose.yaml").contains("DB_") && !f(&s, "compose.yaml").contains("volumes:\n  db"));
    }
}
