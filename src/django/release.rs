//! A release: one archive that installs itself on a Linux server (nginx or
//! Apache, gunicorn, systemd) or starts in containers.

use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::proc::{Step, command, output};
use crate::t;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Web {
    #[default]
    Nginx,
    Apache,
}

/// The answers, remembered for the next time.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Release {
    #[serde(skip)]
    pub dir: PathBuf,
    #[serde(skip)]
    pub python: PathBuf,
    /// On the server: folder, service, user.
    pub name: String,
    /// The site's addresses, by spaces; the first is the main one.
    pub hosts: String,
    pub web: Web,
    pub port: String,
    pub https: bool,
    pub email: String,
    pub server: bool,
    pub docker: bool,
    /// The database on the same server (else its access is asked for there).
    pub db_here: bool,
    /// Today's SQLite base and media go along, for the first install.
    pub data: bool,
}

impl Default for Release {
    fn default() -> Self {
        Release { dir: PathBuf::new(), python: PathBuf::new(), name: String::new(), hosts: String::new(), web: Web::Nginx, port: "80".into(), https: false, email: String::new(), server: true, docker: true, db_here: true, data: false }
    }
}

#[derive(Deserialize, Debug)]
struct Info {
    settings: String,
    wsgi: String,
    engine: String,
    db_name: String,
    db_host: String,
    db_port: String,
    base: Option<String>,
    #[serde(rename = "static")]
    statics: String,
    media: String,
    static_dirs: Vec<String>,
    made: Vec<String>,
    media_dir: Option<String>,
    python: String,
}

/// A name fit for a folder, a user and a service.
pub fn slug(s: &str) -> String {
    let s: String = s.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let s = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    let s: String = s.trim_start_matches(|c: char| c.is_ascii_digit() || c == '-').chars().take(24).collect();
    let s = s.trim_end_matches('-');
    if s.is_empty() { "site".into() } else { s.into() }
}

/// An address as typed → as a server knows it ("https://Пример.рф/" too).
fn host(s: &str) -> Option<String> {
    let s = s.trim();
    let s = s.split_once("://").map_or(s, |x| x.1);
    let s = s.split('/').next()?;
    let h = idna::domain_to_ascii(s).ok()?;
    let part = |p: &str| !p.is_empty() && p.len() < 64 && !p.starts_with('-') && !p.ends_with('-') && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    (h.len() < 254 && h.split('.').all(part)).then_some(h)
}

/// A plain one is in single quotes in the shell and as it is elsewhere.
fn url_path(s: &str) -> bool {
    s.starts_with('/') && s.ends_with('/') && s.len() > 1 && s.chars().all(|c| c.is_ascii_alphanumeric() || "/_-.".contains(c))
}

impl Release {
    pub fn hosts(&self) -> Option<Vec<String>> {
        let mut v: Vec<String> = Vec::new();
        for h in self.hosts.split([' ', ',', ';']).filter(|h| !h.trim().is_empty()) {
            let h = host(h)?;
            if !v.contains(&h) {
                v.push(h);
            }
        }
        Some(v)
    }

    pub fn wrong(&self) -> Option<&'static str> {
        let Some(h) = self.hosts() else {
            return Some(t("Адрес сайта — домен или IP, без порта", "The site's address is a domain or an IP, without a port"));
        };
        if h.is_empty() {
            return Some(t("Укажите адрес сайта: домен или IP сервера", "Give the site's address: a domain or the server's IP"));
        }
        if self.name != slug(&self.name) {
            return Some(t("Имя на сервере — латиница, цифры и дефис", "The name on the server: latin letters, digits, hyphens"));
        }
        if !self.port.trim().parse::<u16>().is_ok_and(|p| p > 0) {
            return Some(t("Порт — число от 1 до 65535", "The port is a number from 1 to 65535"));
        }
        if self.https {
            if h.iter().any(|h| h.parse::<IpAddr>().is_ok() || !h.contains('.')) {
                return Some(t("Для HTTPS нужен домен: на IP сертификат не выдать", "HTTPS needs a domain: there's no certificate for an IP"));
            }
            if self.port.trim() != "80" {
                return Some(t("Для HTTPS порт должен быть 80: через него выдают сертификат", "For HTTPS the port has to be 80: the certificate comes through it"));
            }
            let e = self.email.trim();
            if !e.is_empty() && !(e.contains('@') && e.chars().all(|c| c.is_ascii_alphanumeric() || "@._+-".contains(c))) {
                return Some(t("Проверьте адрес почты", "Check the e-mail address"));
            }
        }
        if !self.server && !self.docker {
            return Some(t("Выберите хотя бы один способ установки", "Choose at least one way to install"));
        }
        None
    }

    pub fn file(&self) -> PathBuf {
        self.dir.join("release").join(format!("{}.tar.gz", self.name))
    }

    pub fn steps(&self) -> Vec<Step> {
        let me = self.clone();
        let py = &self.python;
        vec![
            Step::run(t("Проверка проекта", "Checking the project"), &self.dir, py, &["manage.py", "check"]),
            Step::run(t("Все ли изменения моделей в миграциях", "Whether all the models' changes are in migrations"), &self.dir, py, &["manage.py", "makemigrations", "--check", "--dry-run"]),
            Step::make(t("Сборка архива", "Making the archive"), move || me.build()),
        ]
    }

    fn info(&self, base: Option<&Path>) -> Result<Info, String> {
        let mut c = command(&self.python, &self.dir);
        c.args(["-c", include_str!("release/info.py")]).args(base);
        let out = output(c)?;
        serde_json::from_str(out.lines().last().unwrap_or("")).map_err(|e| format!("{e}: {out}"))
    }

    fn build(&self) -> Result<(), String> {
        let err = |e: std::io::Error| e.to_string();
        let out = self.file();
        let folder = out.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&folder).map_err(err)?;
        let base = folder.join(".base.tmp");
        let part = folder.join(".part.tmp");
        let done = self.pack(&base, &part);
        let _ = std::fs::remove_file(&base);
        if done.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        done?;
        std::fs::rename(&part, &out).map_err(err)
    }

    fn pack(&self, base: &Path, part: &Path) -> Result<(), String> {
        let err = |e: std::io::Error| e.to_string();
        let i = self.info(self.data.then_some(base))?;
        for u in [&i.statics, &i.media] {
            if !url_path(u) {
                return Err(format!("STATIC_URL / MEDIA_URL: {u} — {}", t("нужен путь на этом же сайте, вроде /static/", "a path on the same site is needed, like /static/")));
            }
        }
        if i.statics == i.media {
            return Err("STATIC_URL = MEDIA_URL".into());
        }
        if !["sqlite", "postgresql", "mysql"].contains(&i.engine.as_str()) {
            return Err(format!("{}: {}", t("База не поддерживается", "The database isn't supported"), i.engine));
        }
        let plain = |s: &str| s.chars().all(|c| c.is_ascii_alphanumeric() || "_.-/".contains(c));
        let module = |s: &str| s.chars().all(|c| c.is_ascii_alphanumeric() || "_.()".contains(c));
        if !module(&i.settings) || !module(&i.wsgi) || !i.wsgi.contains('.') {
            return Err(format!("{} / {}", i.settings, i.wsgi));
        }
        let (a, b) = i.wsgi.rsplit_once('.').unwrap();
        let wsgi = format!("{a}:{b}");

        let app = self.app(&i)?;
        let hosts = self.hosts().unwrap_or_default();
        let yes = |b: bool| if b { "1" } else { "0" };
        let web = if self.web == Web::Nginx { "nginx" } else { "apache" };
        // (Nothing in it but what the shell takes as it is.)
        let conf = [
            ("NAME", self.name.as_str()),
            ("HOSTS", &hosts.join(" ")),
            ("MAIN", &hosts[0]),
            ("WEB", web),
            ("PORT", self.port.trim()),
            ("HTTPS", yes(self.https)),
            ("EMAIL", if self.https { self.email.trim() } else { "" }),
            ("DB", &i.engine),
            ("DB_HERE", yes(self.db_here || i.engine == "sqlite")),
            ("DB_DEFAULT_NAME", if plain(&i.db_name) { &i.db_name } else { "" }),
            ("DB_DEFAULT_HOST", if plain(&i.db_host) { &i.db_host } else { "" }),
            ("DB_DEFAULT_PORT", if plain(&i.db_port) { &i.db_port } else { "" }),
            ("PYTHON", &i.python),
            ("WSGI", &wsgi),
            ("STATIC_URL", &i.statics),
            ("MEDIA_URL", &i.media),
            ("RU", yes(t("ru", "en") == "ru")),
        ]
        .map(|(k, v)| format!("{k}='{v}'\n"))
        .concat();

        let f = std::fs::File::create(part).map_err(err)?;
        let mut z = Tar::new(flate2::write::GzEncoder::new(f, flate2::Compression::default()), &self.name);
        z.text("site.conf", &conf)?;
        z.put("app.tar.gz", &app, false)?;
        z.text("requirements.txt", &self.requirements()?)?;
        z.text("README.md", &self.readme(&hosts, &i))?;
        for (n, text) in web_files(self.web) {
            z.text(&format!("web/{n}"), text)?;
        }
        if self.server {
            z.put("install.sh", include_bytes!("release/install.sh"), true)?;
        }
        let mut seed = false;
        if self.data {
            if let Some(n) = &i.base {
                z.put(&format!("seed/data/{n}"), &std::fs::read(base).map_err(err)?, false)?;
                seed = true;
            }
            if let Some(m) = i.media_dir.as_ref().filter(|m| !m.is_empty() && *m != ".") {
                for (p, rel) in walk(&self.dir.join(m), &[], false) {
                    z.put(&format!("seed/media/{rel}"), &std::fs::read(p).map_err(err)?, false)?;
                    seed = true;
                }
            }
        }
        if self.docker {
            z.put("docker.sh", include_bytes!("release/docker.sh"), true)?;
            z.put("start.sh", include_bytes!("release/start.sh"), true)?;
            z.text("Dockerfile", &dockerfile(&i, &wsgi, seed))?;
            z.text("compose.yaml", &self.compose(&i))?;
            z.text(".dockerignore", "site.env\ndb.env\nweb\n*.md\n")?;
        }
        z.end()
    }

    /// The project's own files, packed.
    fn app(&self, i: &Info) -> Result<Vec<u8>, String> {
        let mut z = Tar::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default()), "");
        let mut files = walk(&self.dir, &i.made, true);
        // (Built styles and scripts are often left out of git, but the site
        // needs them.)
        for d in &i.static_dirs {
            files.extend(walk(&self.dir.join(d), &[], false).into_iter().map(|(p, rel)| (p, format!("{d}/{rel}"))));
        }
        files.sort_by(|a, b| a.1.cmp(&b.1));
        files.dedup_by(|a, b| a.1 == b.1);
        if !files.iter().any(|f| f.1 == "manage.py") {
            return Err(t("manage.py не попал в сборку: он в .gitignore?", "manage.py isn't among the files: is it in .gitignore?").into());
        }
        for (p, rel) in files {
            z.put(&rel, &std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?, rel == "manage.py")?;
        }
        let s = include_str!("release/settings.py").replace("@SETTINGS@", &i.settings).replace("@STATIC_URL@", &i.statics).replace("@MEDIA_URL@", &i.media);
        z.text("release_settings.py", &s)?;
        z.out()
    }

    fn requirements(&self) -> Result<String, String> {
        let mut s = match std::fs::read_to_string(self.dir.join("requirements.txt")) {
            Ok(s) => s,
            Err(_) => {
                let mut c = command(&crate::proc::find("uv").unwrap_or("uv".into()), &self.dir);
                c.args(["pip", "freeze", "--python"]).arg(&self.python);
                output(c)?
            }
        };
        let has = s.lines().any(|l| l.trim().to_lowercase().starts_with("gunicorn"));
        if !has {
            s = format!("{}\ngunicorn>=23\n", s.trim_end());
        }
        Ok(s)
    }

    fn compose(&self, i: &Info) -> String {
        let db = i.engine != "sqlite" && self.db_here;
        let nginx = self.web == Web::Nginx;
        let mut s = format!("name: {}\n\nservices:\n  app:\n    build: .\n    restart: unless-stopped\n    env_file: site.env\n    volumes:\n      - data:/site/data\n      - static:/site/static\n      - media:/site/media\n", self.name);
        if db {
            s += "    depends_on:\n      db:\n        condition: service_healthy\n";
        }
        s += &format!("\n  web:\n    image: docker.io/library/{}\n    restart: unless-stopped\n    ports:\n      - \"{}:80\"\n", if nginx { "nginx:stable-alpine" } else { "httpd:2.4-alpine" }, self.port.trim());
        if self.https {
            s += "      - \"443:443\"\n";
        }
        s += "    volumes:\n";
        s += if nginx { "      - ./web/live:/etc/nginx/conf.d:ro\n" } else { "      - ./web/live:/site/web:ro\n" };
        s += "      - static:/site/static:ro\n      - media:/site/media:ro\n      - acme:/site/acme:ro\n";
        if self.https {
            s += "      - certs:/etc/letsencrypt:ro\n";
        }
        s += "    depends_on:\n      - app\n";
        // (A certificate renewed is taken up without a restart.)
        let mut start = if nginx { "exec nginx -g 'daemon off;'".to_string() } else { format!("exec httpd-foreground {} -c 'Include /site/web/*.conf'", ["proxy", "proxy_http", "ssl", "socache_shmcb"].map(|m| format!("-c 'LoadModule {m}_module modules/mod_{m}.so'")).join(" ")) };
        if self.https {
            start = format!("(while sleep 21600; do {}; done) & {start}", if nginx { "nginx -s reload" } else { "httpd -k graceful" });
        }
        if self.https || !nginx {
            s += &format!("    command: [\"sh\", \"-c\", {}]\n", serde_json::to_string(&start).unwrap());
        }
        if db {
            let (image, at, test) = if i.engine == "mysql" { ("mysql:8.4", "/var/lib/mysql", "mysqladmin ping -h 127.0.0.1 -u $$MYSQL_USER -p$$MYSQL_PASSWORD") } else { ("postgres:17-alpine", "/var/lib/postgresql/data", "pg_isready -h 127.0.0.1 -U $$POSTGRES_USER") };
            s += &format!("\n  db:\n    image: docker.io/library/{image}\n    restart: unless-stopped\n    env_file: db.env\n    volumes:\n      - db:{at}\n    healthcheck:\n      test: [\"CMD-SHELL\", \"{test}\"]\n      interval: 3s\n      timeout: 5s\n      retries: 40\n");
        }
        if self.https {
            s += "\n  certbot:\n    image: docker.io/certbot/certbot\n    restart: unless-stopped\n    volumes:\n      - acme:/site/acme\n      - certs:/etc/letsencrypt\n    entrypoint: [\"sh\", \"-c\", \"trap exit TERM; while :; do certbot renew -q; sleep 43200 & wait $$!; done\"]\n";
        }
        s += "\nvolumes:\n  data:\n  static:\n  media:\n  acme:\n";
        if db {
            s += "  db:\n";
        }
        if self.https {
            s += "  certs:\n";
        }
        s
    }

    /// (What's in the archive by name, how to put it on a server.)
    pub fn howto(&self) -> Vec<(&'static str, String)> {
        let n = &self.name;
        let h = self.hosts().and_then(|h| h.into_iter().next()).unwrap_or_default();
        let mut v = vec![(t("Скопировать на сервер", "Copy to the server"), format!("scp {} root@{h}:", crate::term::quote(&self.file())))];
        if self.server {
            v.push((t("Поставить на сервер", "Install on the server"), format!("tar xzf {n}.tar.gz && sudo ./{n}/install.sh")));
        }
        if self.docker {
            v.push((t("Или запустить в Docker", "Or start in Docker"), format!("tar xzf {n}.tar.gz && ./{n}/docker.sh")));
        }
        v
    }

    fn readme(&self, hosts: &[String], i: &Info) -> String {
        let n = &self.name;
        let mut s = format!("# {n}\n\n{}: {}\n", t("Адрес", "Address"), hosts.join(", "));
        if self.server {
            s += &format!(
                "\n## {}\n\n```\nsudo ./install.sh\n```\n\n{}\n\n- `/srv/{n}` — {}\n- `/srv/{n}/site.env` — {}\n- `sudo /srv/{n}/manage createsuperuser` — manage.py\n- `journalctl -u site-{n} -f` — {}\n\n{}\n\n```\nsystemctl disable --now site-{n}\nrm /etc/systemd/system/site-{n}.service\n# {}\nrm -f /etc/nginx/conf.d/site-{n}.conf /etc/httpd/conf.d/site-{n}.conf /etc/apache2/sites-*/site-{n}.conf\n```\n",
                t("На сервер Linux", "On a Linux server"),
                t("Debian, Ubuntu, Fedora, Arch и похожие, с systemd и интернетом. Та же команда из нового архива обновляет сайт: данные остаются, копия базы ложится в backups, при ошибке продолжает работать прежняя версия.", "Debian, Ubuntu, Fedora, Arch and the like, with systemd and the network. The same command from a new archive updates the site: the data stay, a copy of the database goes to backups, and if something fails the old version goes on."),
                t("сам сайт, данные, копии базы", "the site itself, data, copies of the database"),
                t("секреты и настройки", "secrets and settings"),
                t("журнал", "log"),
                t("Убрать сайт (данные останутся в /srv):", "To take the site away (the data stay in /srv):"),
                t("и перезапустите веб-сервер", "and restart the web server"),
            );
        }
        if self.docker {
            s += &format!(
                "\n## Docker\n\n```\n./docker.sh\n./docker.sh manage createsuperuser\n```\n\n{}\n",
                t("Нужен Docker с Compose. Чтобы обновить, распакуйте новый архив поверх и запустите ту же команду: данные лежат в томах Docker, секреты — в site.env.", "Docker with Compose is needed. To update, unpack the new archive over this one and run the same command: the data are in Docker's volumes, the secrets in site.env.")
            );
        }
        if i.engine != "sqlite" && !self.db_here {
            s += &format!("\n{}\n", t("База на своём сервере: при первом запуске установка попросит вписать доступ в site.env.", "The database is on a server of its own: the first run asks to write its access into site.env."));
        }
        s
    }
}

fn dockerfile(i: &Info, wsgi: &str, seed: bool) -> String {
    let mut s = format!("FROM docker.io/library/python:{}-slim\n", i.python);
    if i.engine == "mysql" {
        s += "RUN apt-get update && apt-get install -y --no-install-recommends gcc pkg-config default-libmysqlclient-dev && rm -rf /var/lib/apt/lists/*\n";
    }
    s += "RUN useradd --system site && mkdir -p /site/app /site/data /site/static /site/media && chown site: /site/data /site/static /site/media\n";
    s += "COPY requirements.txt /site/\nRUN pip install --no-cache-dir -r /site/requirements.txt\n";
    if seed {
        s += "COPY --chown=site seed /site/seed\n";
    }
    s += "COPY start.sh /site/\nADD app.tar.gz /site/app/\nWORKDIR /site/app\n";
    s += &format!("ENV DJANGO_SETTINGS_MODULE=release_settings SITE_DATA=/site/data SITE_STATIC=/site/static SITE_MEDIA=/site/media PYTHONUNBUFFERED=1 WSGI={wsgi}\n");
    s + "CMD [\"sh\", \"/site/start.sh\"]\n"
}

fn web_files(w: Web) -> [(&'static str, &'static str); 3] {
    match w {
        Web::Nginx => [("nginx-body.conf", include_str!("release/nginx-body.conf")), ("nginx-http.conf", include_str!("release/nginx-http.conf")), ("nginx-https.conf", include_str!("release/nginx-https.conf"))],
        Web::Apache => [("apache-body.conf", include_str!("release/apache-body.conf")), ("apache-http.conf", include_str!("release/apache-http.conf")), ("apache-https.conf", include_str!("release/apache-https.conf"))],
    }
}

/// The files under a folder and their paths there. For the project's own
/// (`tidy`): without what git leaves out, secrets, databases, tools' folders.
fn walk(dir: &Path, but: &[String], tidy: bool) -> Vec<(PathBuf, String)> {
    let root = dir.to_path_buf();
    let but = but.to_vec();
    let mut w = ignore::WalkBuilder::new(dir);
    w.standard_filters(false).git_ignore(tidy).require_git(false).follow_links(true);
    w.filter_entry(move |e| {
        let n = e.file_name().to_string_lossy();
        let rel = e.path().strip_prefix(&root).unwrap_or(e.path()).to_string_lossy().replace('\\', "/");
        if n == "__pycache__" || n == ".DS_Store" || n == ".git" {
            return false;
        }
        if !tidy || rel.is_empty() {
            return true;
        }
        let is_dir = e.file_type().is_some_and(|t| t.is_dir());
        if is_dir {
            return !but.contains(&rel) && rel != "release" && !matches!(&*n, "node_modules" | ".venv" | ".idea" | ".vscode" | ".pytest_cache" | ".ruff_cache" | ".mypy_cache" | ".tox") && !["bin/python", "Scripts/python.exe"].iter().any(|p| e.path().join(p).exists());
        }
        let secret = n.starts_with(".env") || n.ends_with(".pem") || n.ends_with(".key");
        let base = [".sqlite3", ".sqlite3-journal", ".sqlite3-wal", ".sqlite3-shm", ".sqlite", ".db", ".pyc"].iter().any(|x| n.ends_with(x));
        !secret && !base && rel != "release_settings.py"
    });
    w.build().flatten().filter(|e| e.file_type().is_some_and(|t| t.is_file())).filter_map(|e| Some((e.path().to_path_buf(), e.path().strip_prefix(dir).ok()?.to_string_lossy().replace('\\', "/")))).collect()
}

struct Tar<W: Write> {
    b: tar::Builder<flate2::write::GzEncoder<W>>,
    top: String,
    now: u64,
}

impl<W: Write> Tar<W> {
    fn new(z: flate2::write::GzEncoder<W>, top: &str) -> Self {
        Tar { b: tar::Builder::new(z), top: top.into(), now: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
    }
    fn put(&mut self, name: &str, data: &[u8], run: bool) -> Result<(), String> {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(if run { 0o755 } else { 0o644 });
        h.set_mtime(self.now);
        let p = if self.top.is_empty() { name.to_string() } else { format!("{}/{name}", self.top) };
        self.b.append_data(&mut h, p, data).map_err(|e| format!("{name}: {e}"))
    }
    fn text(&mut self, name: &str, s: &str) -> Result<(), String> {
        self.put(name, s.replace("\r\n", "\n").as_bytes(), false)
    }
    fn out(self) -> Result<W, String> {
        self.b.into_inner().and_then(|z| z.finish()).map_err(|e| e.to_string())
    }
    fn end(self) -> Result<(), String> {
        self.out()?.flush().map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(host(" https://Пример.рф/x ").as_deref(), Some("xn--e1afmkfd.xn--p1ai"));
        assert_eq!(host("10.0.0.5").as_deref(), Some("10.0.0.5"));
        for bad in ["a b", "a_b.ru", "x;rm", "'", "a..b", "-a.ru", "site.ru:80"] {
            assert_eq!(host(bad), None, "{bad}");
        }
        assert_eq!(slug("Мой Shop_2"), "shop-2");
        assert_eq!(slug("мой сайт"), "site");
        let mut r = Release { name: "shop".into(), ..Default::default() };
        assert!(r.wrong().is_some(), "the address has to be given");
        r.hosts = "shop.ru, www.shop.ru".into();
        assert_eq!(r.wrong(), None);
        assert_eq!(r.hosts().unwrap(), ["shop.ru", "www.shop.ru"]);
        r.https = true;
        assert_eq!(r.wrong(), None);
        r.email = "a@b.ru; rm".into();
        assert!(r.wrong().is_some());
        r.email.clear();
        r.hosts = "10.0.0.5".into();
        assert!(r.wrong().is_some(), "no certificate for an IP");
        for bad in ["static/", "/", "https://cdn/x/", "/a b/", "/a'/"] {
            assert!(!url_path(bad), "{bad}");
        }
    }

    #[test]
    fn what_goes_along() {
        let d = std::env::temp_dir().join(format!("verstak-rel-{}", std::process::id()));
        for (p, s) in [("manage.py", ""), (".gitignore", "dist/\n"), (".env", "SECRET"), (".env.local", "x"), ("db.sqlite3", ""), ("a/b.py", ""), ("a/__pycache__/b.pyc", ""), ("static/dist/x.css", ""), ("staticfiles/x.css", ""), ("release/old.tar.gz", ""), ("node_modules/x/y.js", ""), ("env2/bin/python", ""), (".git/config", "")] {
            std::fs::create_dir_all(d.join(p).parent().unwrap()).unwrap();
            std::fs::write(d.join(p), s).unwrap();
        }
        let names = |v: Vec<(PathBuf, String)>| {
            let mut v: Vec<_> = v.into_iter().map(|x| x.1).collect();
            v.sort();
            v
        };
        assert_eq!(names(walk(&d, &["staticfiles".into()], true)), [".gitignore", "a/b.py", "manage.py"]);
        assert_eq!(names(walk(&d.join("static"), &[], false)), ["dist/x.css"]);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// VERSTAK_TEST_RELEASE=project:out:web:port:host[:data] — the archive
    /// for trying on servers (see tests/release.sh).
    #[test]
    #[ignore]
    fn real_release() {
        let Ok(v) = std::env::var("VERSTAK_TEST_RELEASE") else { return };
        let v: Vec<&str> = v.split(':').collect();
        let dir = PathBuf::from(v[0]);
        let r = Release { python: crate::django::python_in(&dir.join(".venv")), dir, name: "shop".into(), web: if v[2] == "apache" { Web::Apache } else { Web::Nginx }, port: v[3].into(), hosts: v[4].into(), https: v.contains(&"https"), data: v.contains(&"data"), ..Default::default() };
        assert_eq!(r.wrong(), None);
        r.build().unwrap();
        std::fs::rename(r.file(), v[1]).unwrap();
    }
}
