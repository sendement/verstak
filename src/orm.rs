//! The models: a diagram, queries with their SQL and rows, forms that
//! change models.py, migrations with their questions. The work itself is
//! done inside the project's Python (django/orm.py).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::sync::atomic::AtomicU32;

use egui::text::{LayoutJob, TextFormat};
use egui::{Pos2, Vec2};
use serde_json::{Value, json};

use super::ide::{GREEN, RED, site_window};
use super::*;
use crate::proc;
use crate::themes::Rgb;

pub(crate) const SCRIPT: &str = include_str!("django/orm.py");
const PAGE: usize = 200;
const ORANGE: Color32 = Color32::from_rgb(230, 150, 60);

#[derive(Deserialize, Clone, Default, Debug)]
pub struct Source {
    call: String,
    args: Vec<String>,
    kwargs: Vec<(String, String)>,
    line: usize,
}

#[derive(Deserialize, Clone, Default, Debug)]
pub struct Field {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    column: String,
    null: bool,
    unique: bool,
    pk: bool,
    many: bool,
    to: Option<String>,
    source: Option<Source>,
}

#[derive(Deserialize, Clone, Default, Debug)]
struct Back {
    name: String,
    to: String,
    many: bool,
}

#[derive(Deserialize, Clone, Default, Debug)]
pub struct Model {
    pub label: String,
    app: String,
    pub name: String,
    alias: String,
    table: String,
    title: String,
    /// Only of the project's own.
    file: Option<PathBuf>,
    line: usize,
    pub fields: Vec<Field>,
    back: Vec<Back>,
}

#[derive(Deserialize, Default)]
struct Models {
    models: Vec<Model>,
    apps: Vec<String>,
    files: Vec<PathBuf>,
    admin: Option<String>,
}

#[derive(Deserialize, Clone, Default)]
struct Sql {
    sql: String,
    ms: f64,
    write: bool,
}

#[derive(Deserialize, Clone, Default)]
struct Column {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    edit: bool,
    to: Option<String>,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Answer {
    columns: Vec<Column>,
    pub rows: Vec<Vec<Option<String>>>,
    keys: Vec<Option<String>>,
    model: Option<String>,
    more: bool,
    total: Option<usize>,
    pub text: Option<String>,
    sql: Vec<Sql>,
    writes: usize,
    pub changed: usize,
    pub kept: bool,
    repeats: usize,
    printed: String,
    pub error: Option<String>,
    trace: String,
    line: Option<usize>,
    #[serde(skip)]
    wide: Vec<f32>,
}

#[derive(Deserialize, Clone)]
struct Pending {
    name: String,
    sql: String,
    what: Vec<String>,
    loses: bool,
}

impl Answer {
    /// Rows from elsewhere, to be looked at only (`edit`: not greyed).
    pub(super) fn plain(names: &[String], rows: &[Vec<Option<String>>]) -> Self {
        let columns = names.iter().map(|n| Column { name: n.clone(), edit: true, ..Default::default() }).collect();
        Answer { columns, rows: rows.to_vec(), ..Default::default() }
    }
}

/// A question to the project, on its way; dropped, it's given up.
struct Call {
    rx: Receiver<Value>,
    pid: Arc<AtomicU32>,
}

impl Drop for Call {
    fn drop(&mut self) {
        proc::kill(self.pid.swap(0, Ordering::SeqCst), true);
    }
}

impl Call {
    fn take(slot: &mut Option<Call>) -> Option<Value> {
        let v = match slot.as_ref()?.rx.try_recv() {
            Ok(v) => v,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => json!({"error": "?"}),
        };
        *slot = None;
        Some(v)
    }
}

fn ask(python: &Path, dir: &Path, q: &Value, pid: &AtomicU32) -> Value {
    let mut c = proc::command(python, dir);
    // (The script by stdin too: a command line may be too short for it.)
    c.args(["-c", "import sys; exec(compile(sys.stdin.buffer.read(int(sys.stdin.buffer.readline())), 'orm.py', 'exec'))"]);
    c.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    crate::os::group(&mut c);
    let run = || -> std::io::Result<std::process::Output> {
        let mut p = c.spawn()?;
        pid.store(p.id(), Ordering::SeqCst);
        let mut i = p.stdin.take().unwrap();
        // (One that died at once doesn't read: its own words tell more.)
        let _ = i.write_all(format!("{}\n{SCRIPT}{q}", SCRIPT.len()).as_bytes());
        drop(i);
        p.wait_with_output()
    };
    let out = { run }();
    pid.store(0, Ordering::SeqCst);
    match out {
        Err(e) => json!({"error": e.to_string()}),
        Ok(o) => serde_json::from_slice(&o.stdout).unwrap_or_else(|_| {
            let e = String::from_utf8_lossy(&o.stderr);
            json!({"error": e.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("?"), "trace": e})
        }),
    }
}

fn call(ctx: &egui::Context, python: &Path, dir: &Path, q: Value) -> Option<Call> {
    let (tx, rx) = channel();
    let pid = Arc::new(AtomicU32::new(0));
    let (ctx, python, dir, p) = (ctx.clone(), python.to_path_buf(), dir.to_path_buf(), pid.clone());
    std::thread::spawn(move || {
        let _ = tx.send(ask(&python, &dir, &q, &p));
        ctx.request_repaint();
    });
    Some(Call { rx, pid })
}

// ---- code from forms

/// (class, what it is in Russian and English)
const TYPES: &[(&str, &str, &str)] = &[
    ("CharField", "строка", "a line of text"),
    ("TextField", "длинный текст", "long text"),
    ("SlugField", "часть адреса страницы", "a part of a page's address"),
    ("EmailField", "почта", "e-mail"),
    ("URLField", "ссылка", "a link"),
    ("BooleanField", "да / нет", "yes / no"),
    ("IntegerField", "целое число", "whole number"),
    ("PositiveIntegerField", "целое от нуля", "whole number from zero"),
    ("BigIntegerField", "большое целое", "big whole number"),
    ("DecimalField", "точное дробное: деньги", "exact fraction: money"),
    ("FloatField", "дробное", "fraction"),
    ("DateField", "дата", "date"),
    ("DateTimeField", "дата и время", "date and time"),
    ("TimeField", "время", "time"),
    ("DurationField", "длительность", "duration"),
    ("UUIDField", "UUID", "UUID"),
    ("JSONField", "JSON", "JSON"),
    ("FileField", "файл", "a file"),
    ("ImageField", "картинка (нужен Pillow)", "a picture (needs Pillow)"),
    ("ForeignKey", "связь: много к одному", "link: many to one"),
    ("OneToOneField", "связь: один к одному", "link: one to one"),
    ("ManyToManyField", "связь: многие ко многим", "link: many to many"),
];

const ON_DELETE: &[(&str, &str, &str)] = &[
    ("CASCADE", "удалить и эту запись", "delete this row too"),
    ("PROTECT", "не давать удалить", "don't let it be deleted"),
    ("SET_NULL", "оставить пустым (нужно NULL)", "leave empty (needs NULL)"),
    ("RESTRICT", "не давать, пока есть ссылки", "don't let while it's linked"),
    ("DO_NOTHING", "ничего не делать", "do nothing"),
];

fn text_like(kind: &str) -> bool {
    matches!(kind, "CharField" | "TextField" | "SlugField" | "EmailField" | "URLField" | "FileField" | "FilePathField" | "GenericIPAddressField")
}
fn number_like(kind: &str) -> bool {
    kind.contains("Integer") || matches!(kind, "AutoField" | "BigAutoField" | "SmallAutoField" | "DecimalField" | "FloatField")
}
fn link(kind: &str) -> bool {
    matches!(kind, "ForeignKey" | "OneToOneField" | "ManyToManyField")
}

/// A Python string.
fn quote(s: &str) -> String {
    let mut o = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' | '\\' => o.extend(['\\', ch]),
            '\n' => o += "\\n",
            '\r' => o += "\\r",
            _ => o.push(ch),
        }
    }
    o + "\""
}

/// The text of a plain string of Python's; None when it's more than that.
fn unquote(s: &str) -> Option<String> {
    let q = s.chars().next().filter(|q| "'\"".contains(*q))?;
    let body = s.strip_prefix(q)?.strip_suffix(q)?;
    (!body.contains([q, '\\', '\n'])).then(|| body.to_string())
}

/// A name fit for a field or a class.
fn fit(s: &str) -> bool {
    const TAKEN: &[&str] = &["False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while", "with", "yield", "objects", "pk"];
    s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !s.contains("__") && !s.ends_with('_') && !TAKEN.contains(&s)
}

/// A field in a form.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub name: String,
    /// A class of `models`, or a whole call ("MoneyField").
    pub kind: String,
    title: String,
    /// The title is code, not a plain string.
    title_code: bool,
    null: bool,
    blank: bool,
    unique: bool,
    index: bool,
    /// Code: `Category` or `"shop.Category"`.
    to: String,
    on_delete: String,
    related: String,
    length: String,
    digits: String,
    places: String,
    auto: String,
    upload: String,
    default: String,
    /// The rest, as code: `choices=KINDS, help_text="…"`.
    more: String,
    open: bool,
}

impl Default for Row {
    fn default() -> Self {
        let s = String::new;
        Row { name: s(), kind: "CharField".into(), title: s(), title_code: false, null: false, blank: false, unique: false, index: false, to: s(), on_delete: "CASCADE".into(), related: s(), length: "200".into(), digits: "10".into(), places: "2".into(), auto: s(), upload: s(), default: s(), more: s(), open: false }
    }
}

impl Row {
    fn of(name: &str, s: &Source) -> Row {
        let kind = s.call.strip_prefix("models.").filter(|k| TYPES.iter().any(|t| t.0 == *k)).unwrap_or(&s.call).to_string();
        let mut r = Row { name: name.into(), length: String::new(), digits: String::new(), places: String::new(), on_delete: String::new(), open: true, ..Row::default() };
        let mut rest: Vec<String> = Vec::new();
        let title = |r: &mut Row, v: &str| match unquote(v) {
            Some(t) => r.title = t,
            None => (r.title, r.title_code) = (v.into(), true),
        };
        for (i, a) in s.args.iter().enumerate() {
            match i {
                0 if link(&kind) => r.to = a.clone(),
                0 => title(&mut r, a),
                1 if kind == "ForeignKey" || kind == "OneToOneField" => r.on_delete = a.strip_prefix("models.").unwrap_or(a).into(),
                _ => rest.push(a.clone()),
            }
        }
        for (k, v) in &s.kwargs {
            let yes = v == "True";
            match k.as_str() {
                "null" | "blank" | "unique" | "db_index" if yes || v == "False" => match k.as_str() {
                    "null" => r.null = yes,
                    "blank" => r.blank = yes,
                    "unique" => r.unique = yes,
                    _ if yes => r.index = true,
                    // (A foreign key has one unless told not to.)
                    _ => rest.push(format!("{k}={v}")),
                },
                "verbose_name" => title(&mut r, v),
                "to" if link(&kind) => r.to = v.clone(),
                "on_delete" if link(&kind) => r.on_delete = v.strip_prefix("models.").unwrap_or(v).into(),
                "related_name" if unquote(v).is_some() && link(&kind) => r.related = unquote(v).unwrap(),
                "max_length" if text_like(&kind) => r.length = v.clone(),
                "max_digits" if kind == "DecimalField" => r.digits = v.clone(),
                "decimal_places" if kind == "DecimalField" => r.places = v.clone(),
                "auto_now" | "auto_now_add" if yes && matches!(kind.as_str(), "DateField" | "DateTimeField" | "TimeField") => r.auto = k.clone(),
                "upload_to" if unquote(v).is_some() && matches!(kind.as_str(), "FileField" | "ImageField") => r.upload = unquote(v).unwrap(),
                "default" => r.default = v.clone(),
                _ => rest.push(format!("{k}={v}")),
            }
        }
        r.more = rest.join(", ");
        r.kind = kind;
        r
    }

    fn wrong(&self) -> Option<&'static str> {
        if !fit(&self.name) {
            return Some(t("Имя поля — латиницей, без пробелов", "A field's name: latin letters, no spaces"));
        }
        if link(&self.kind) && self.to.trim().is_empty() {
            return Some(t("Выберите, с какой моделью связь", "Choose the model it links to"));
        }
        None
    }

    fn code(&self) -> String {
        let mut a: Vec<String> = Vec::new();
        let title = if self.title_code { self.title.clone() } else { quote(self.title.trim()) };
        let has_title = !self.title.trim().is_empty();
        let links = link(&self.kind);
        // (Positional arguments left over go first of all.)
        let more = self.more.trim().trim_end_matches(',');
        let bare = !more.is_empty() && !more.split(['(', '"', '\'', '[', '{']).next().unwrap_or("").contains('=');
        if links {
            a.push(self.to.trim().into());
        } else if has_title {
            a.push(title.clone());
        }
        if bare {
            a.push(more.into());
        }
        let mut put = |k: &str, v: &str| {
            if !v.trim().is_empty() {
                a.push(format!("{k}={}", v.trim()));
            }
        };
        if links {
            if self.kind != "ManyToManyField" {
                let d = if self.on_delete.is_empty() { "CASCADE" } else { &self.on_delete };
                let known = ON_DELETE.iter().any(|o| o.0 == d);
                put("on_delete", &if known { format!("models.{d}") } else { d.to_string() });
            }
            if !self.related.trim().is_empty() {
                put("related_name", &quote(self.related.trim()));
            }
            if has_title {
                put("verbose_name", &title);
            }
        }
        match self.kind.as_str() {
            "CharField" if self.length.trim().is_empty() => put("max_length", "200"),
            "DecimalField" => {
                put("max_digits", if self.digits.trim().is_empty() { "10" } else { &self.digits });
                put("decimal_places", if self.places.trim().is_empty() { "2" } else { &self.places });
            }
            "DateField" | "DateTimeField" | "TimeField" if !self.auto.is_empty() => put(&self.auto, "True"),
            "FileField" | "ImageField" if !self.upload.trim().is_empty() => put("upload_to", &quote(self.upload.trim())),
            _ => {}
        }
        if text_like(&self.kind) && !(self.kind == "CharField" && self.length.trim().is_empty()) && (self.kind == "CharField" || self.length != "200") {
            put("max_length", &self.length);
        }
        for (k, on) in [("null", self.null && self.kind != "ManyToManyField"), ("blank", self.blank), ("unique", self.unique), ("db_index", self.index)] {
            if on {
                put(k, "True");
            }
        }
        if !links || self.kind != "ManyToManyField" {
            put("default", &self.default);
        }
        if !bare && !more.is_empty() {
            a.push(more.into());
        }
        let class = if TYPES.iter().any(|t| t.0 == self.kind) { format!("models.{}", self.kind) } else { self.kind.clone() };
        format!("{} = {class}({})", self.name.trim(), a.join(", "))
    }
}

/// What a form is for.
#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Model,
    App,
    /// Of the model; the field's old name when it's being changed.
    Field(String, Option<String>),
    /// Whether to remove it.
    Remove(String, String),
}

pub struct Form {
    pub what: What,
    pub app: String,
    pub name: String,
    title: String,
    titles: String,
    order: String,
    shown: String,
    admin: bool,
    pub rows: Vec<Row>,
    error: String,
    /// It can be written in spite of the error.
    force: bool,
    fresh: bool,
}

impl Form {
    fn new(what: What, app: &str) -> Self {
        let s = String::new;
        Form { what, app: app.into(), name: s(), title: s(), titles: s(), order: s(), shown: s(), admin: true, rows: vec![Row { open: true, ..Row::default() }], error: s(), force: false, fresh: true }
    }

    fn wrong(&self) -> Option<&'static str> {
        match &self.what {
            What::Model => {
                if !fit(&self.name) {
                    return Some(t("Имя модели — латиницей, например Product", "A model's name: latin letters, like Product"));
                }
                let mut seen = HashSet::new();
                if self.rows.iter().any(|r| !seen.insert(r.name.trim())) {
                    return Some(t("Два поля с одним именем", "Two fields of the same name"));
                }
                self.rows.iter().find_map(Row::wrong)
            }
            What::App => (!fit(&self.name)).then(|| t("Имя приложения — латиницей, например shop", "An app's name: latin letters, like shop")),
            What::Field(..) => self.rows[0].wrong(),
            What::Remove(..) => None,
        }
    }

    pub fn code(&self) -> String {
        if self.what != What::Model {
            return self.rows[0].code();
        }
        let mut s = format!("class {}(models.Model):\n", self.name.trim());
        for r in &self.rows {
            s += &format!("    {}\n", r.code());
        }
        let mut meta = String::new();
        for (k, v) in [("verbose_name", &self.title), ("verbose_name_plural", &self.titles)] {
            if !v.trim().is_empty() {
                meta += &format!("        {k} = {}\n", quote(v.trim()));
            }
        }
        if !self.order.is_empty() {
            meta += &format!("        ordering = [{}]\n", quote(&self.order));
        }
        if !meta.is_empty() {
            s += &format!("\n    class Meta:\n{meta}");
        }
        if let Some(r) = self.rows.iter().find(|r| r.name == self.shown).or(self.rows.iter().find(|r| text_like(&r.kind))) {
            s += &format!("\n    def __str__(self):\n        return {}\n", if text_like(&r.kind) && !r.null { format!("self.{}", r.name) } else { format!("str(self.{})", r.name) });
        }
        s
    }

    fn question(&self, force: bool) -> Value {
        match &self.what {
            What::Model => {
                let columns: Vec<&str> = self.rows.iter().filter(|r| !matches!(r.kind.as_str(), "ManyToManyField" | "TextField" | "JSONField")).map(|r| r.name.trim()).take(6).collect();
                json!({"do": "model", "app": self.app, "name": self.name.trim(), "code": self.code(), "admin": self.admin, "columns": columns, "force": force})
            }
            What::App => json!({"do": "app", "name": self.name.trim()}),
            What::Field(m, old) => json!({"do": "field", "model": m, "old": old, "code": self.code(), "force": force}),
            What::Remove(m, f) => json!({"do": "field", "model": m, "old": f, "force": force}),
        }
    }
}

// ---- the query builder

const LOOKUPS: &[(&str, &str, &str)] = &[
    ("exact", "равно", "is"),
    ("icontains", "содержит", "contains"),
    ("istartswith", "начинается с", "starts with"),
    ("gt", ">", ">"),
    ("gte", "≥", "≥"),
    ("lt", "<", "<"),
    ("lte", "≤", "≤"),
    ("in", "одно из", "one of"),
    ("isnull", "пусто", "is empty"),
];

#[derive(Clone, Default)]
pub struct Cond {
    pub path: String,
    pub look: usize,
    pub value: String,
    pub not: bool,
}

#[derive(Clone, Default)]
pub struct Build {
    pub conds: Vec<Cond>,
    pub sort: String,
    pub desc: bool,
    pub group: String,
    /// 0: Count.
    pub sum: usize,
    pub of: String,
}

const SUMS: [&str; 5] = ["Count", "Sum", "Avg", "Min", "Max"];

/// A value as code: a number, True, a string; after "=", code as it is.
fn literal(kind: &str, v: &str) -> String {
    let v = v.trim();
    if let Some(code) = v.strip_prefix('=') {
        return code.trim().into();
    }
    if kind == "BooleanField" {
        return if matches!(v.to_lowercase().as_str(), "" | "0" | "нет" | "no" | "false") { "False" } else { "True" }.into();
    }
    let number = v.trim_start_matches('-');
    let plain = !number.is_empty() && number.chars().all(|c| c.is_ascii_digit() || c == '.') && number.matches('.').count() <= 1 && number.chars().any(|c| c.is_ascii_digit());
    if plain && (number_like(kind) || link(kind)) && !(number.len() > 1 && number.starts_with('0') && !number.starts_with("0.")) { v.into() } else { quote(v) }
}

impl Build {
    fn code(&self, alias: &str, kind: impl Fn(&str) -> (String, bool)) -> String {
        let mut s = format!("{alias}.objects");
        let mut many = false;
        for not in [false, true] {
            let mut group: Vec<(String, String)> = Vec::new();
            let mut put = |g: &mut Vec<(String, String)>| {
                if !g.is_empty() {
                    s += &format!(".{}({})", if not { "exclude" } else { "filter" }, g.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(", "));
                    g.clear();
                }
            };
            for x in self.conds.iter().filter(|x| x.not == not && !x.path.is_empty()) {
                let (k, m) = kind(&x.path);
                many |= m && !not;
                let look = LOOKUPS[x.look].0;
                let value = match look {
                    "isnull" => literal("BooleanField", if x.value.is_empty() { "1" } else { &x.value }),
                    "in" => format!("[{}]", x.value.split(',').filter(|v| !v.trim().is_empty()).map(|v| literal(&k, v)).collect::<Vec<_>>().join(", ")),
                    _ => literal(&k, &x.value),
                };
                let key = if look == "exact" { x.path.clone() } else { format!("{}__{look}", x.path) };
                // (Of one key twice, and "neither" of several: calls of their own.)
                if not || group.iter().any(|g| g.0 == key) {
                    put(&mut group);
                }
                group.push((key, value));
            }
            put(&mut group);
        }
        if !self.group.is_empty() {
            let of = if self.of.is_empty() { "pk" } else { &self.of };
            let name = ["n", "sum", "avg", "min", "max"][self.sum];
            return s + &format!(".values({}).annotate({name}={}({})).order_by(\"-{name}\")", quote(&self.group), SUMS[self.sum], quote(of));
        }
        if !self.sort.is_empty() {
            s += &format!(".order_by({})", quote(&format!("{}{}", if self.desc { "-" } else { "" }, self.sort)));
        }
        if many {
            s += ".distinct()";
        }
        if s.ends_with(".objects") { s + ".all()" } else { s }
    }
}

// ---- the state

struct Edit {
    model: String,
    key: String,
    field: String,
    kind: String,
    text: String,
    null: bool,
    can_null: bool,
    error: String,
    fresh: bool,
}

#[derive(Default)]
pub struct Migration {
    answers: BTreeMap<String, String>,
    call: Option<Call>,
    pub question: Option<Value>,
    pub new: Option<String>,
    pending: Vec<Pending>,
    error: String,
    pub ready: bool,
    input: String,
}

#[derive(Default)]
pub struct Orm {
    /// Its tab is there; it's the one looked at.
    pub open: bool,
    pub front: bool,
    /// The workspace its tab is in.
    pub space: u64,
    pub queries: bool,
    all: Models,
    pub error: String,
    models_call: Option<Call>,
    /// When the files of the models were changed.
    seen: Option<Vec<Option<SystemTime>>>,
    looked: Option<Instant>,
    /// By label.
    pub current: String,
    service: bool,
    pub query: String,
    pub build: Option<Build>,
    run: Option<Call>,
    /// The query the answer is to.
    asked: String,
    offset: usize,
    pub answer: Option<Answer>,
    sql_hidden: bool,
    history: Vec<String>,
    cell: Option<(usize, usize)>,
    edit: Option<Edit>,
    edit_call: Option<Call>,
    pub form: Option<Form>,
    form_call: Option<Call>,
    pub migration: Option<Migration>,
    places: HashMap<String, Pos2>,
    pan: Vec2,
    zoom: f32,
    /// Moved by hand: no longer fitted to the window by itself.
    fitted: bool,
}

impl Orm {
    #[cfg(test)]
    pub fn models(&self) -> &[Model] {
        &self.all.models
    }
    /// A question is on the screen.
    pub fn dialog(&self) -> bool {
        self.form.is_some() || self.edit.is_some() || self.migration.is_some()
    }
    #[cfg(test)]
    pub fn busy(&self) -> bool {
        self.run.is_some() || self.models_call.is_some() || self.form_call.is_some() || self.edit_call.is_some()
    }
    pub fn model(&self) -> Option<&Model> {
        self.find(&self.current)
    }
    fn find(&self, label: &str) -> Option<&Model> {
        self.all.models.iter().find(|m| m.label == label)
    }
    /// Its own models, and with them Django's when wanted.
    fn shown(&self) -> impl Iterator<Item = &Model> {
        self.all.models.iter().filter(|m| self.service || m.file.is_some())
    }

    /// What may stand in a condition: fields, and those one link away.
    fn paths(&self, m: &Model) -> Vec<String> {
        let mut v: Vec<String> = m.fields.iter().map(|f| f.name.clone()).collect();
        let far = m.fields.iter().filter_map(|f| Some((&f.name, f.to.as_ref()?))).chain(m.back.iter().map(|b| (&b.name, &b.to)));
        for (name, to) in far {
            if let Some(x) = self.find(to) {
                v.extend(x.fields.iter().filter(|f| f.to.is_none()).map(|f| format!("{name}__{}", f.name)));
            }
        }
        v
    }

    /// The type of what a path leads to, and whether through many rows.
    fn kind(&self, m: &Model, path: &str) -> (String, bool) {
        let (mut m, mut many, mut kind) = (m, false, String::new());
        for p in path.split("__") {
            let to = if let Some(f) = m.fields.iter().find(|f| f.name == p) {
                many |= f.many;
                kind = f.kind.clone();
                f.to.as_ref()
            } else if let Some(b) = m.back.iter().find(|b| b.name == p) {
                many |= b.many;
                Some(&b.to)
            } else {
                break;
            };
            match to.and_then(|t| self.find(t)) {
                Some(x) => m = x,
                None => break,
            }
        }
        (kind, many)
    }

    fn built(&mut self) {
        if let (Some(b), Some(m)) = (&self.build, self.model()) {
            self.query = b.code(&m.alias, |p| self.kind(m, p));
        }
    }
}

/// What's asked for while drawing.
enum Go {
    Run { offset: usize, write: bool, explain: bool },
    Open(PathBuf, usize),
    Look(String),
    Form(Form),
    Migration,
    Admin(String),
    Again,
}

fn paint(text: &str, lang: Lang, s: &Scheme, size: f32, wrap: f32) -> LayoutJob {
    let rope = ropey::Rope::from_str(text);
    let toks = Syntax::new(lang, &rope).colours(&rope, 0..text.len());
    let mut job = LayoutJob::default();
    let mut from = 0;
    while from < text.len() {
        let mut to = from + 1;
        while to < text.len() && (toks[to] == toks[from] || !text.is_char_boundary(to)) {
            to += 1;
        }
        job.append(&text[from..to], 0.0, TextFormat { font_id: FontId::monospace(size), color: crate::view::colour(s, toks[from]), ..Default::default() });
        from = to;
    }
    if text.is_empty() {
        job.append("", 0.0, TextFormat { font_id: FontId::monospace(size), ..Default::default() });
    }
    job.wrap.max_width = wrap;
    job
}

/// SQL in colour: its big words, strings, numbers.
pub(super) fn sql(text: &str, s: &Scheme, size: f32) -> LayoutJob {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r#"(--[^\n]*)|('(?:[^']|'')*')|("[^"]*")|\b([A-Z]{2,}[A-Z_]*)\b|\b(\d+(?:\.\d+)?)\b"#).unwrap());
    let mut job = LayoutJob::default();
    let mut put = |t: &str, k: Rgb| job.append(t, 0.0, TextFormat { font_id: FontId::monospace(size), color: c(k), ..Default::default() });
    let mut at = 0;
    for m in re.captures_iter(text) {
        let all = m.get(0).unwrap();
        put(&text[at..all.start()], s.text);
        let k = (1..6).find(|i| m.get(*i).is_some()).unwrap();
        put(all.as_str(), s.words[[5, 3, 9, 0, 4][k - 1]]);
        at = all.end();
    }
    put(&text[at..], s.text);
    job
}

fn choose(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, now: &mut String, all: &[String], none: &str, width: f32) -> bool {
    let was = now.clone();
    egui::ComboBox::from_id_salt(id).selected_text(if now.is_empty() { none } else { now.as_str() }).width(width).height(360.0).show_ui(ui, |ui| {
        if !none.is_empty() {
            ui.selectable_value(now, String::new(), none);
        }
        for p in all {
            ui.selectable_value(now, p.clone(), p);
        }
    });
    *now != was
}

impl App {
    fn project(&self) -> Option<(PathBuf, PathBuf)> {
        Some((self.ide.project.python.clone()?, self.ide.project.manage.clone()?))
    }

    pub(super) fn open_models(&mut self, ctx: &egui::Context) {
        if self.project().is_none() {
            return self.say(t("Откройте проект Django с окружением .venv", "Open a Django project with a .venv"));
        }
        self.ide.orm.space = self.here();
        (self.ide.orm.open, self.ide.orm.front) = (true, true);
        self.models_again(ctx);
    }

    pub(super) fn models_again(&mut self, ctx: &egui::Context) {
        if let Some((py, dir)) = self.project() {
            let o = &mut self.ide.orm;
            o.models_call = call(ctx, &py, &dir, json!({"do": "models"}));
            o.seen = Some(o.all.files.iter().map(|f| files::time(f)).collect());
        }
    }

    pub(super) fn open_migration(&mut self, ctx: &egui::Context) {
        if !self.unsaved() {
            self.ide.orm.migration = Some(Migration::default());
            self.migration_step(ctx, false);
        }
    }

    fn migration_step(&mut self, ctx: &egui::Context, write: bool) {
        let Some((py, dir)) = self.project() else { return };
        if let Some(m) = &mut self.ide.orm.migration {
            m.call = call(ctx, &py, &dir, json!({"do": "migration", "answers": m.answers, "write": write}));
            m.ready = false;
        }
    }

    /// Whether some Python here isn't saved yet (and says so).
    fn unsaved(&mut self) -> bool {
        let d = self.docs.iter().find(|d| d.dirty() && d.s.lang == Lang::Python).map(|d| d.name());
        if let Some(n) = &d {
            self.say(format!("{n}: {}", t("сначала сохраните файл (Ctrl+S)", "save the file first (Ctrl+S)")));
        }
        d.is_some()
    }

    pub(super) fn orm_news(&mut self, ctx: &egui::Context) {
        let Some((py, dir)) = self.project() else { return };
        let mut again = false;
        let mut open = None;
        let o = &mut self.ide.orm;
        if let Some(v) = Call::take(&mut o.models_call) {
            match serde_json::from_value::<Models>(v.clone()) {
                Ok(m) => {
                    o.error.clear();
                    let first = o.all.models.is_empty();
                    o.all = m;
                    o.seen = Some(o.all.files.iter().map(|f| files::time(f)).collect());
                    if o.model().is_none() {
                        o.current = o.all.models.iter().find(|m| m.file.is_some()).or(o.all.models.first()).map(|m| m.label.clone()).unwrap_or_default();
                    }
                    if first {
                        o.fitted = false;
                    }
                }
                Err(e) => o.error = v["error"].as_str().map(String::from).unwrap_or(e.to_string()),
            }
        }
        // (models.py changed in the editor or by git.)
        if o.front && o.models_call.is_none() && o.form_call.is_none() && o.looked.is_none_or(|l| l.elapsed() > Duration::from_secs(1)) {
            o.looked = Some(Instant::now());
            let now: Vec<_> = o.all.files.iter().map(|f| files::time(f)).collect();
            again = o.seen.as_ref().is_some_and(|s| *s != now);
        }
        if let Some(v) = Call::take(&mut o.run) {
            let mut a: Answer = serde_json::from_value(v).unwrap_or_else(|e| Answer { error: Some(e.to_string()), ..Default::default() });
            if a.error.is_some() && a.sql.is_empty() {
                a.columns.clear();
            }
            if a.error.is_none() && o.history.last() != Some(&o.asked) {
                o.history.retain(|h| *h != o.asked);
                o.history.push(o.asked.clone());
            }
            o.cell = None;
            o.answer = Some(a);
        }
        if let Some(v) = Call::take(&mut o.edit_call) {
            match (v["error"].as_str(), &mut o.edit) {
                (Some(e), Some(x)) => x.error = e.into(),
                _ => {
                    o.edit = None;
                    o.run = call(ctx, &py, &dir, json!({"do": "query", "code": o.asked, "offset": o.offset, "limit": PAGE}));
                }
            }
        }
        if let Some(v) = Call::take(&mut o.form_call) {
            match (v["error"].as_str(), &mut o.form) {
                (Some(e), Some(f)) => (f.error, f.force) = (e.into(), v["force"] == true),
                (_, Some(f)) => {
                    match &f.what {
                        What::Model => o.current = format!("{}.{}", f.app, f.name.trim()),
                        What::App => open = v["file"].as_str().map(PathBuf::from),
                        _ => {}
                    }
                    o.form = None;
                    again = true;
                    self.note = Some((t("Записано. Чтобы изменить и базу — «Миграции»", "Written. To change the database too: Migrations").into(), Instant::now()));
                    self.check_disk();
                }
                _ => {}
            }
        }
        if let Some(m) = &mut self.ide.orm.migration
            && let Some(v) = Call::take(&mut m.call)
        {
            m.ready = true;
            m.error = v["error"].as_str().unwrap_or("").into();
            m.question = v.get("question").cloned();
            m.new = v["new"].as_str().map(String::from).filter(|_| v["pending"].as_array().is_none_or(|p| p.is_empty()));
            m.pending = serde_json::from_value(v["pending"].clone()).unwrap_or_default();
            m.input.clear();
        }
        // (An app fresh made is given a model at once.)
        if let Some(p) = open
            && let Some(app) = p.parent().and_then(|d| d.file_name())
        {
            self.ide.orm.form = Some(Form::new(What::Model, &app.to_string_lossy()));
        }
        if again {
            self.models_again(ctx);
        }
    }

    pub(super) fn run_query(&mut self, ctx: &egui::Context, offset: usize, write: bool, explain: bool) {
        let Some((py, dir)) = self.project() else { return };
        let o = &mut self.ide.orm;
        if offset == 0 && !write {
            o.asked = o.query.trim().to_string();
        }
        if o.asked.is_empty() {
            return;
        }
        o.offset = offset;
        o.run = call(ctx, &py, &dir, json!({"do": "query", "code": o.asked, "offset": offset, "limit": PAGE, "write": write, "explain": explain}));
    }

    /// The models in the place of the text.
    pub(super) fn orm_ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let s = self.scheme();
        let size = self.settings.font * 0.92;
        let mut o = std::mem::take(&mut self.ide.orm);
        let mut go = None;
        let back = egui::Frame::new().fill(c(s.bg)).inner_margin(egui::Margin::symmetric(8, 5));
        egui::Panel::top("orm-top").frame(back).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut o.queries, false, t("Схема", "Diagram"));
                ui.selectable_value(&mut o.queries, true, t("Данные и запросы", "Data and queries"));
                ui.separator();
                let app = o.model().filter(|m| m.file.is_some()).map(|m| m.app.clone()).or(o.all.apps.first().cloned());
                if ui.add_enabled(app.is_some(), egui::Button::new(t("+ Модель", "+ Model"))).on_disabled_hover_text(t("Сначала нужно приложение", "An app is needed first")).clicked() {
                    go = Some(Go::Form(Form::new(What::Model, &app.unwrap_or_default())));
                }
                if ui.button(t("+ Приложение", "+ App")).on_hover_text("startapp + INSTALLED_APPS").clicked() {
                    go = Some(Go::Form(Form::new(What::App, "")));
                }
                if ui.button(t("Миграции", "Migrations")).on_hover_text(t("Перенести изменения моделей в базу", "Bring the models' changes into the database")).clicked() {
                    go = Some(Go::Migration);
                }
                if ui.button("⟳").on_hover_text(t("Прочитать модели заново", "Read the models again")).clicked() {
                    go = Some(Go::Again);
                }
                if o.models_call.is_some() {
                    ui.spinner();
                }
                ui.checkbox(&mut o.service, t("служебные", "Django's own")).on_hover_text(t("Модели Django и установленных пакетов", "Models of Django and the packages"));
            });
        });
        if !o.error.is_empty() {
            egui::Panel::top("orm-error").frame(back).show(ui, |ui| ui.colored_label(RED, format!("{}: {}", t("Проект не загрузился", "The project hasn't loaded"), o.error)));
        }
        egui::Panel::left("orm-models").resizable(true).default_size(190.0).frame(back).show(ui, |ui| o.list(ui, &mut go));
        if o.queries {
            o.query_ui(ui, s, size, &mut go);
        } else {
            egui::Panel::right("orm-model").resizable(true).default_size(330.0).frame(back).show(ui, |ui| o.details(ui, s, &mut go));
            egui::CentralPanel::default().frame(egui::Frame::new().fill(c(s.field))).show(ui, |ui| o.diagram(ui, s, &mut go));
        }
        self.ide.orm = o;
        match go {
            None => {}
            Some(Go::Run { offset, write, explain }) => self.run_query(&ctx, offset, write, explain),
            Some(Go::Open(p, line)) => self.open_at(&p, line.saturating_sub(1), 0, 0),
            Some(Go::Again) => self.models_again(&ctx),
            Some(Go::Migration) => self.open_migration(&ctx),
            Some(Go::Form(f)) => {
                if !self.unsaved() {
                    self.ide.orm.form = Some(f);
                }
            }
            Some(Go::Look(label)) => {
                let o = &mut self.ide.orm;
                o.current = label;
                o.queries = true;
                if o.build.is_some() {
                    o.build = Some(Build::default());
                }
                o.query = o.model().map(|m| format!("{}.objects.all()", m.alias)).unwrap_or_default();
                self.run_query(&ctx, 0, false, false);
            }
            Some(Go::Admin(path)) => match self.ide.url.clone() {
                Some(u) => site_window(&ctx, &format!("{}{path}", u.trim_end_matches('/'))),
                None => self.say(t("Сначала запустите сайт (F5)", "Run the site first (F5)")),
            },
        }
    }

    pub(super) fn orm_dialogs(&mut self, ctx: &egui::Context) {
        self.form_ui(ctx);
        self.edit_ui(ctx);
        self.migration_ui(ctx);
    }

    fn form_ui(&mut self, ctx: &egui::Context) {
        let Some(mut f) = self.ide.orm.form.take() else { return };
        let s = self.scheme();
        let o = &self.ide.orm;
        let wait = o.form_call.is_some();
        let (mut close, mut send) = (false, None);
        let m = egui::Modal::new("orm-form".into()).show(ctx, |ui| {
            let wide = match f.what {
                What::App | What::Remove(..) => 460.0,
                _ => 760.0f32,
            };
            ui.set_width(wide.min(ctx.content_rect().width() - 60.0));
            ui.heading(match &f.what {
                What::Model => t("Новая модель", "New model").to_string(),
                What::App => t("Новое приложение", "New app").into(),
                What::Field(m, None) => format!("{m}: {}", t("новое поле", "new field")),
                What::Field(m, Some(old)) => format!("{m}.{old}"),
                What::Remove(m, x) => format!("{} {m}.{x}?", t("Удалить поле", "Remove the field")),
            });
            ui.add_space(6.0);
            egui::ScrollArea::vertical().max_height(ctx.content_rect().height() - 240.0).show(ui, |ui| match &f.what {
                What::App => {
                    ui.horizontal(|ui| {
                        ui.label(t("Имя", "Name"));
                        let r = ui.add(egui::TextEdit::singleline(&mut f.name).id(Id::new("orm-name")).hint_text("shop"));
                        if f.fresh {
                            r.request_focus();
                        }
                    });
                    ui.weak(t("Раздел сайта со своими моделями и страницами: папка и строка в INSTALLED_APPS.", "A part of the site with its own models and pages: a folder and a line in INSTALLED_APPS."));
                }
                What::Remove(..) => {
                    ui.label(t("Строка исчезнет из models.py. Данные в базе удалит следующая миграция.", "The line goes from models.py. The next migration deletes the data in the database."));
                }
                What::Model => {
                    egui::Grid::new("orm-model-form").num_columns(4).spacing([10.0, 7.0]).show(ui, |ui| {
                        ui.label(t("Имя", "Name"));
                        let r = ui.add(egui::TextEdit::singleline(&mut f.name).id(Id::new("orm-name")).hint_text("Product").desired_width(180.0));
                        if f.fresh {
                            r.request_focus();
                        }
                        ui.label(t("Приложение", "App"));
                        choose(ui, "orm-app", &mut f.app, &o.all.apps, "", 160.0);
                        ui.end_row();
                        ui.label(t("По-русски", "Readable"));
                        ui.add(egui::TextEdit::singleline(&mut f.title).hint_text(t("товар", "product")).desired_width(180.0));
                        ui.label(t("Во множественном", "Plural"));
                        ui.add(egui::TextEdit::singleline(&mut f.titles).hint_text(t("товары", "products")).desired_width(180.0));
                        ui.end_row();
                        let names: Vec<String> = f.rows.iter().map(|r| r.name.clone()).filter(|n| !n.is_empty()).collect();
                        ui.label(t("Сортировка", "Order"));
                        let both: Vec<String> = names.iter().flat_map(|n| [n.clone(), format!("-{n}")]).collect();
                        choose(ui, "orm-order", &mut f.order, &both, t("нет", "none"), 160.0);
                        ui.label(t("Показывать как", "Shown as"));
                        choose(ui, "orm-shown", &mut f.shown, &names, t("первое текстовое", "first text field"), 160.0);
                        ui.end_row();
                    });
                    ui.checkbox(&mut f.admin, t("Добавить в админку", "Add to the admin"));
                    ui.add_space(6.0);
                    ui.strong(t("Поля", "Fields"));
                    let mut gone = None;
                    let n = f.rows.len();
                    for (i, r) in f.rows.iter_mut().enumerate() {
                        ui.push_id(i, |ui| {
                            if r.ui(ui, o, &f.app, n > 1) {
                                gone = Some(i);
                            }
                        });
                    }
                    if let Some(i) = gone {
                        f.rows.remove(i);
                    }
                    if ui.button(t("+ Поле", "+ Field")).clicked() {
                        f.rows.iter_mut().for_each(|r| r.open = false);
                        f.rows.push(Row { open: true, ..Row::default() });
                    }
                }
                What::Field(..) => {
                    f.rows[0].open = true;
                    f.rows[0].ui(ui, o, &f.app, false);
                }
            });
            f.fresh = false;
            let wrong = f.wrong();
            if matches!(f.what, What::Model | What::Field(..)) {
                ui.add_space(6.0);
                egui::Frame::new().fill(c(s.field)).inner_margin(8.0).corner_radius(4.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical().id_salt("code").max_height(170.0).show(ui, |ui| {
                        let job = paint(&f.code(), Lang::Python, s, 12.5, ui.available_width());
                        ui.add(egui::Label::new(job).selectable(true));
                    });
                });
            }
            if !f.error.is_empty() {
                ui.colored_label(RED, &f.error);
                if f.force {
                    ui.weak(t("Проект с этой правкой не загружается, поэтому она не записана.", "The project doesn't load with this change, so it isn't written."));
                }
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let name = if matches!(f.what, What::Remove(..)) { t("Удалить", "Remove") } else { t("Записать", "Write") };
                if ui.add_enabled(wrong.is_none() && !wait, egui::Button::new(RichText::new(name).strong())).clicked() {
                    send = Some(false);
                }
                if f.force && ui.add_enabled(!wait, egui::Button::new(t("Записать всё равно", "Write anyway"))).clicked() {
                    send = Some(true);
                }
                close = ui.button(t("Отмена", "Cancel")).clicked();
                if wait {
                    ui.spinner();
                } else if let Some(w) = wrong {
                    ui.weak(w);
                }
            });
        });
        close |= m.should_close() && !wait;
        if let Some(force) = send
            && let Some((py, dir)) = self.project()
        {
            f.error.clear();
            f.force = false;
            self.ide.orm.form_call = call(ctx, &py, &dir, f.question(force));
        }
        if close {
            self.ide.orm.form_call = None;
        } else {
            self.ide.orm.form = Some(f);
        }
    }

    fn edit_ui(&mut self, ctx: &egui::Context) {
        let Some(mut e) = self.ide.orm.edit.take() else { return };
        let wait = self.ide.orm.edit_call.is_some();
        let (mut close, mut send) = (false, false);
        let m = egui::Modal::new("orm-cell".into()).show(ctx, |ui| {
            ui.set_width(480.0);
            ui.strong(format!("{} {} · {}", e.model, e.key, e.field));
            ui.add_space(4.0);
            ui.add_enabled_ui(!e.null, |ui| {
                if e.kind == "BooleanField" {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut e.text, "True".into(), "True");
                        ui.selectable_value(&mut e.text, "False".into(), "False");
                    });
                } else {
                    let big = matches!(e.kind.as_str(), "TextField" | "JSONField");
                    let w = if big { egui::TextEdit::multiline(&mut e.text).desired_rows(8) } else { egui::TextEdit::singleline(&mut e.text) };
                    let r = ui.add(w.id(Id::new("orm-value")).desired_width(f32::INFINITY));
                    if e.fresh {
                        r.request_focus();
                    }
                    send = !big && r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                }
            });
            e.fresh = false;
            if e.can_null {
                ui.checkbox(&mut e.null, "NULL");
            }
            if !e.error.is_empty() {
                ui.colored_label(RED, &e.error);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                send |= ui.add_enabled(!wait, egui::Button::new(RichText::new(t("Записать в базу", "Write to the database")).strong())).clicked();
                close = ui.button(t("Отмена", "Cancel")).clicked();
                if wait {
                    ui.spinner();
                }
            });
        });
        if send
            && !wait
            && let Some((py, dir)) = self.project()
        {
            e.error.clear();
            self.ide.orm.edit_call = call(ctx, &py, &dir, json!({"do": "set", "model": e.model, "key": e.key, "field": e.field, "value": if e.null { None } else { Some(&e.text) }}));
        }
        if !close && !(m.should_close() && !wait) {
            self.ide.orm.edit = Some(e);
        }
    }

    fn migration_ui(&mut self, ctx: &egui::Context) {
        let Some(mut m) = self.ide.orm.migration.take() else { return };
        let s = self.scheme();
        let (mut close, mut step, mut apply) = (false, None, false);
        let r = egui::Modal::new("orm-migration".into()).show(ctx, |ui| {
            ui.set_width(720.0f32.min(ctx.content_rect().width() - 60.0));
            ui.heading(t("Миграции", "Migrations"));
            ui.add_space(6.0);
            let high = ctx.content_rect().height() - 230.0;
            if !m.ready {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(t("Сравниваю модели с базой…", "Comparing the models with the database…"));
                });
            } else if !m.error.is_empty() {
                ui.colored_label(RED, &m.error);
            } else if let Some(q) = m.question.clone() {
                let get = |k: &str| q[k].as_str().unwrap_or("").to_string();
                let key = get("key");
                let mut say = None;
                match get("kind").as_str() {
                    "rename" => {
                        let (old, new, of) = (get("old"), get("new"), get("model"));
                        ui.label(if of.is_empty() { format!("{} {old} → {new}?", t("Модель переименована:", "Was the model renamed:")) } else { format!("{of}: {} {old} → {new}?", t("поле переименовано:", "was the field renamed:")) });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui.button(RichText::new(t("Да, данные сохранить", "Yes, keep the data")).strong()).clicked() {
                                say = Some("yes".into());
                            }
                            if ui.button(format!("{} {old} {}", t("Нет, данные", "No, the data of"), t("удалить", "is to be deleted"))).clicked() {
                                say = Some("no".to_string());
                            }
                        });
                    }
                    "unique" => {
                        ui.label(format!("{}.{}: {}", get("model"), get("field"), t("поле уникальное, а значение по умолчанию вычислится один раз на все строки. Если строк больше одной, миграцию придётся дописать.", "the field is unique, but its default is worked out once for all the rows. With more than one row the migration will have to be finished by hand.")));
                        if ui.button(t("Продолжить", "Go on")).clicked() {
                            say = Some("ok".into());
                        }
                    }
                    kind => {
                        ui.label(format!("{}.{}: {}", get("model"), get("field"), if kind == "alter" { t("поле больше не может быть пустым. Что записать туда, где пусто?", "the field can't be empty any more. What goes where it's empty?") } else { t("новое обязательное поле. Что записать в строки, которые уже есть?", "a new field that can't be empty. What goes into the rows already there?") }));
                        ui.add_space(4.0);
                        let r = ui.add(egui::TextEdit::singleline(&mut m.input).id(Id::new("orm-default")).hint_text(t("код Python: 0, \"текст\", timezone.now()", "Python: 0, \"text\", timezone.now()")).desired_width(400.0));
                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        ui.horizontal(|ui| {
                            if (ui.add_enabled(!m.input.trim().is_empty(), egui::Button::new(t("Дальше", "Next"))).clicked() || enter) && !m.input.trim().is_empty() {
                                say = Some(m.input.trim().to_string());
                            }
                            if kind == "alter" && ui.button(t("Пустых строк нет", "There are no empty ones")).clicked() {
                                say = Some(String::new());
                            }
                        });
                    }
                }
                if let Some(a) = say {
                    m.answers.insert(key, a);
                    step = Some(false);
                }
            } else if let Some(text) = &m.new {
                ui.label(t("Модели изменились. Будет записана миграция:", "The models have changed. This migration will be written:"));
                egui::Frame::new().fill(c(s.field)).inner_margin(8.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::both().max_height(high).show(ui, |ui| {
                        let job = paint(text, Lang::Python, s, 12.5, f32::INFINITY);
                        ui.add(egui::Label::new(job).selectable(true).extend());
                    });
                });
                ui.add_space(6.0);
                if ui.button(RichText::new(t("Записать и посмотреть SQL", "Write it and see the SQL")).strong()).clicked() {
                    step = Some(true);
                }
            } else if m.pending.is_empty() {
                ui.colored_label(GREEN, t("База соответствует моделям, делать ничего не нужно.", "The database matches the models, there's nothing to do."));
            } else {
                ui.label(t("Ещё не применены к базе:", "Not applied to the database yet:"));
                egui::ScrollArea::vertical().max_height(high).show(ui, |ui| {
                    let few = m.pending.len() <= 3;
                    for p in &m.pending {
                        ui.horizontal(|ui| {
                            ui.strong(&p.name);
                            if p.loses {
                                ui.colored_label(RED, t("удаляет данные", "deletes data"));
                            }
                        });
                        for w in &p.what {
                            ui.weak(format!("  {w}"));
                        }
                        egui::CollapsingHeader::new("SQL").id_salt(&p.name).default_open(few).show(ui, |ui| ui.add(egui::Label::new(sql(&p.sql, s, 12.0)).selectable(true)));
                    }
                });
                ui.add_space(6.0);
                apply = ui.button(RichText::new(t("Применить к базе", "Apply to the database")).strong()).clicked();
            }
            ui.add_space(8.0);
            close = ui.button(t("Закрыть", "Close")).clicked();
        });
        close |= r.should_close();
        if apply
            && let Some((py, dir)) = self.project()
        {
            let mut steps = self.db_first();
            steps.push(proc::Step::run("migrate", &dir, py, &["manage.py", "migrate"]));
            self.task("migrate", steps, ctx);
            close = true;
        }
        if !close {
            self.ide.orm.migration = Some(m);
        }
        if let Some(write) = step {
            self.migration_step(ctx, write);
        }
    }
}

impl Row {
    /// True: to be thrown out.
    fn ui(&mut self, ui: &mut Ui, o: &Orm, app: &str, can_go: bool) -> bool {
        let mut gone = false;
        let about = |k: &str| TYPES.iter().find(|x| x.0 == k).map_or("", |x| t(x.1, x.2));
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.name).hint_text(t("имя", "name")).desired_width(130.0));
            egui::ComboBox::from_id_salt("kind").selected_text(&self.kind).width(165.0).height(420.0).show_ui(ui, |ui| {
                for (k, ..) in TYPES {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut self.kind, k.to_string(), *k);
                        ui.weak(about(k));
                    });
                }
            });
            if ui.add(egui::TextEdit::singleline(&mut self.title).hint_text(t("подпись", "label")).desired_width(150.0)).changed() {
                self.title_code = false;
            }
            ui.checkbox(&mut self.null, "null").on_hover_text(t("В базе может быть пусто", "May be empty in the database"));
            ui.checkbox(&mut self.blank, "blank").on_hover_text(t("В форме можно не заполнять", "May be left out in a form"));
            ui.toggle_value(&mut self.open, "…").on_hover_text(t("Остальное", "The rest"));
            if can_go {
                gone = ui.small_button("🗙").clicked();
            }
        });
        if !self.open {
            return gone;
        }
        ui.indent("more", |ui| {
            egui::Grid::new("more").num_columns(4).spacing([10.0, 6.0]).show(ui, |ui| {
                let field = |ui: &mut Ui, name: &str, v: &mut String, hint: &str| {
                    ui.label(name);
                    ui.add(egui::TextEdit::singleline(v).hint_text(hint).desired_width(190.0));
                };
                match self.kind.as_str() {
                    k if link(k) => {
                        ui.label(t("С моделью", "With the model"));
                        let now = unquote(&self.to).unwrap_or(self.to.clone());
                        egui::ComboBox::from_id_salt("to").selected_text(if now.is_empty() { t("выбрать", "choose") } else { &now }).width(180.0).height(360.0).show_ui(ui, |ui| {
                            if ui.selectable_label(now == "self", t("сама с собой", "itself")).clicked() {
                                self.to = "\"self\"".into();
                            }
                            for m in &o.all.models {
                                let name = if m.app == app { m.name.clone() } else { m.label.clone() };
                                if ui.selectable_label(now == name, &m.label).clicked() {
                                    // (The user's model may be another one some day.)
                                    self.to = if m.label == "auth.User" { "settings.AUTH_USER_MODEL".into() } else { quote(&name) };
                                }
                            }
                        });
                        field(ui, "related_name", &mut self.related, t("как звать отсюда туда", "the way back"));
                        ui.end_row();
                        if k != "ManyToManyField" {
                            ui.label(t("При удалении", "On delete"));
                            egui::ComboBox::from_id_salt("del").selected_text(&self.on_delete).width(180.0).show_ui(ui, |ui| {
                                for (k, ru, en) in ON_DELETE {
                                    ui.horizontal(|ui| {
                                        ui.selectable_value(&mut self.on_delete, k.to_string(), *k);
                                        ui.weak(t(ru, en));
                                    });
                                }
                            });
                            ui.end_row();
                        }
                    }
                    "CharField" | "SlugField" => {
                        field(ui, "max_length", &mut self.length, "200");
                        ui.end_row();
                    }
                    "DecimalField" => {
                        field(ui, t("Всего цифр", "Digits in all"), &mut self.digits, "10");
                        field(ui, t("После запятой", "After the point"), &mut self.places, "2");
                        ui.end_row();
                    }
                    "DateField" | "DateTimeField" | "TimeField" => {
                        ui.label(t("Ставить самому", "Set by itself"));
                        ui.horizontal(|ui| {
                            for (k, ru, en) in [("", "нет", "no"), ("auto_now_add", "при создании", "when made"), ("auto_now", "при изменении", "when changed")] {
                                ui.selectable_value(&mut self.auto, k.into(), t(ru, en));
                            }
                        });
                        ui.end_row();
                    }
                    "FileField" | "ImageField" => {
                        field(ui, t("Папка в media", "Folder in media"), &mut self.upload, "photos/%Y/");
                        ui.end_row();
                    }
                    _ => {}
                }
                if self.kind != "ManyToManyField" {
                    field(ui, t("По умолчанию", "Default"), &mut self.default, t("код: 0, \"текст\", timezone.now", "code: 0, \"text\", timezone.now"));
                }
                field(ui, t("Ещё параметры", "Other options"), &mut self.more, "help_text=\"…\"");
                ui.end_row();
                ui.label("");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.unique, t("уникальное", "unique"));
                    ui.checkbox(&mut self.index, t("индекс", "index")).on_hover_text(t("Быстрее поиск по этому полю", "Quicker search by this field"));
                });
                ui.end_row();
            });
        });
        gone
    }
}

impl Orm {
    fn list(&mut self, ui: &mut Ui, go: &mut Option<Go>) {
        let mut pick = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let mut app = "";
            for m in self.shown() {
                if m.app != app {
                    ui.add_space(4.0);
                    ui.weak(&m.app);
                    app = &m.app;
                }
                let r = ui.selectable_label(m.label == self.current, &m.name).on_hover_text(format!("{} · {}", m.title, m.table));
                if r.clicked() {
                    pick = Some(m.label.clone());
                }
                r.context_menu(|ui| m.menu(ui, &self.all.admin, go));
            }
            if self.shown().next().is_none() && self.models_call.is_none() && self.error.is_empty() {
                ui.weak(if self.all.apps.is_empty() { t("Своих приложений пока нет: «+ Приложение».", "There are no apps of your own yet: + App.") } else { t("Своих моделей пока нет: «+ Модель».", "There are no models of your own yet: + Model.") });
            }
        });
        if let Some(l) = pick {
            if self.queries { *go = Some(Go::Look(l)) } else { self.current = l }
        }
    }

    fn details(&mut self, ui: &mut Ui, s: &Scheme, go: &mut Option<Go>) {
        ui.set_min_width(ui.available_width());
        let Some(m) = self.model() else { return };
        ui.horizontal(|ui| {
            ui.heading(&m.name);
            ui.weak(&m.table);
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button(t("Данные", "Data")).clicked() {
                *go = Some(Go::Look(m.label.clone()));
            }
            if let Some(f) = &m.file {
                if ui.button(t("Код", "Code")).clicked() {
                    *go = Some(Go::Open(f.clone(), m.line));
                }
                if ui.button(t("+ Поле", "+ Field")).clicked() {
                    *go = Some(Go::Form(Form::new(What::Field(m.label.clone(), None), &m.app)));
                }
            }
        });
        ui.add_space(6.0);
        egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            egui::Grid::new(("orm-fields", &m.label)).num_columns(3).striped(true).spacing([10.0, 5.0]).show(ui, |ui| {
                for f in &m.fields {
                    let mut tip = f.column.clone();
                    for (on, w) in [(f.pk, "primary key"), (f.unique && !f.pk, "unique"), (f.null, "null")] {
                        if on {
                            tip += &format!("  {w}");
                        }
                    }
                    ui.label(RichText::new(&f.name).color(if f.pk { c(s.weak) } else { c(s.text) })).on_hover_text(tip);
                    ui.weak(match &f.to {
                        Some(to) => format!("{} {to}", if f.many { "⇄" } else { "→" }),
                        None => format!("{}{}", f.kind, if f.null { " ?" } else { "" }),
                    });
                    ui.horizontal(|ui| {
                        if let Some(src) = &f.source {
                            if ui.small_button("✏").on_hover_text(t("Изменить", "Change")).clicked() {
                                let mut x = Form::new(What::Field(m.label.clone(), Some(f.name.clone())), &m.app);
                                x.rows = vec![Row::of(&f.name, src)];
                                *go = Some(Go::Form(x));
                            }
                            if ui.small_button("🗑").on_hover_text(t("Удалить", "Remove")).clicked() {
                                *go = Some(Go::Form(Form::new(What::Remove(m.label.clone(), f.name.clone()), &m.app)));
                            }
                            if let Some(file) = &m.file
                                && ui.small_button("<>").on_hover_text(t("К строке в коде", "To its line in the code")).clicked()
                            {
                                *go = Some(Go::Open(file.clone(), src.line));
                            }
                        }
                    });
                    ui.end_row();
                }
            });
            if !m.back.is_empty() {
                ui.add_space(8.0);
                ui.weak(t("На неё ссылаются", "Linked from"));
                for b in &m.back {
                    ui.label(format!("{} ← {}", b.name, b.to));
                }
            }
        });
    }

    /// Those linked to stand to the left of those that link.
    fn arrange(&mut self) {
        let shown: Vec<Model> = self.shown().cloned().collect();
        let mut deep: HashMap<&str, usize> = HashMap::new();
        for _ in 0..shown.len().min(12) {
            for m in &shown {
                let d = m.fields.iter().filter_map(|f| f.to.as_deref()).filter(|t| *t != m.label && shown.iter().any(|x| x.label == **t)).map(|t| deep.get(t).copied().unwrap_or(0) + 1).max().unwrap_or(0);
                deep.insert(&m.label, d.min(12));
            }
        }
        // (Links in a circle would push each other away for ever.)
        let mut used: Vec<usize> = deep.values().copied().collect();
        used.sort();
        used.dedup();
        let mut y = vec![0.0; used.len()];
        for m in &shown {
            let mut k = used.iter().position(|d| *d == deep[m.label.as_str()]).unwrap();
            // (A column too long goes on beside.)
            while y[k] > 1400.0 {
                k += 1;
                if k == y.len() {
                    y.push(0.0);
                }
            }
            self.places.entry(m.label.clone()).or_insert(pos2(k as f32 * (BOX + 90.0), y[k]));
            y[k] += high(m) + 34.0;
        }
    }

    fn diagram(&mut self, ui: &mut Ui, s: &Scheme, go: &mut Option<Go>) {
        let area = ui.available_rect_before_wrap();
        let back = ui.interact(area, Id::new("orm-diagram"), Sense::click_and_drag());
        self.arrange();
        let shown: Vec<Model> = self.shown().cloned().collect();
        if shown.is_empty() {
            return;
        }
        let place = |o: &Orm, m: &Model| Rect::from_min_size(o.places[&m.label], vec2(BOX, high(m)));
        if !self.fitted {
            let all = shown.iter().map(|m| place(self, m)).reduce(|a, b| a.union(b)).unwrap();
            self.zoom = ((area.width() - 50.0) / all.width()).min((area.height() - 50.0) / all.height()).clamp(0.35, 1.0);
            self.pan = area.size() / 2.0 - all.center().to_vec2() * self.zoom;
        }
        if back.dragged() {
            self.pan += back.drag_delta();
            self.fitted = true;
        }
        if let Some(p) = ui.input(|i| i.pointer.hover_pos()).filter(|p| area.contains(*p) && ui.ui_contains_pointer()) {
            let turn = ui.input(|i| i.smooth_scroll_delta.y + (i.zoom_delta() - 1.0) * 400.0);
            if turn != 0.0 {
                let z = (self.zoom * (turn / 400.0).exp()).clamp(0.2, 2.0);
                let at = p - area.min - self.pan;
                self.pan += at * (1.0 - z / self.zoom);
                self.zoom = z;
                self.fitted = true;
            }
        }
        let z = self.zoom;
        let to = |p: Pos2, o: &Orm| area.min + o.pan + p.to_vec2() * z;
        // Boxes moved.
        for m in &shown {
            let r = place(self, m);
            let r = Rect::from_min_max(to(r.min, self), to(r.max, self)).intersect(area);
            if !r.is_positive() {
                continue;
            }
            let resp = ui.interact(r, Id::new(("orm-box", &m.label)), Sense::click_and_drag());
            if resp.dragged() {
                *self.places.get_mut(&m.label).unwrap() += resp.drag_delta() / z;
                self.fitted = true;
            }
            if resp.clicked() || resp.drag_started() {
                self.current = m.label.clone();
            }
            if resp.double_clicked() {
                *go = Some(Go::Look(m.label.clone()));
            }
            resp.context_menu(|ui| m.menu(ui, &self.all.admin, go));
        }
        let p = ui.painter_at(area);
        for m in &shown {
            let from = place(self, m);
            for (i, f) in m.fields.iter().enumerate() {
                let Some(x) = f.to.as_ref().and_then(|t| shown.iter().find(|x| x.label == *t)) else { continue };
                let there = place(self, x);
                let y = from.top() + HEAD + (i as f32 + 0.5) * LINE;
                let on = m.label == self.current || x.label == self.current;
                let col = if on { c(s.accent) } else { mix(c(s.field), c(s.text), 0.35) };
                // Out of the side that looks at the other.
                let left = there.center().x < from.center().x;
                let me = m.label == x.label;
                let a = pos2(if left && !me { from.left() } else { from.right() }, y);
                let b = pos2(if left || me { there.right() } else { there.left() }, there.top() + HEAD / 2.0);
                let k = ((a.x - b.x).abs() * 0.5).clamp(30.0, 120.0);
                let (ka, kb) = (if left && !me { -k } else { k }, if left || me { k } else { -k });
                let pts = [a, a + vec2(ka, 0.0), b + vec2(kb, 0.0), b].map(|p| to(p, self));
                p.add(egui::epaint::CubicBezierShape::from_points_stroke(pts, false, Color32::TRANSPARENT, Stroke::new(if on { 2.0 } else { 1.3 }, col)));
                p.circle_filled(pts[3], 3.5 * z.max(0.6), col);
                if f.many {
                    p.circle_filled(pts[0], 3.5 * z.max(0.6), col);
                }
            }
        }
        for m in &shown {
            let r = place(self, m);
            let r = Rect::from_min_max(to(r.min, self), to(r.max, self));
            if !area.intersects(r) {
                continue;
            }
            let on = m.label == self.current;
            p.rect_filled(r, 5.0, c(s.bg));
            let head = Rect::from_min_size(r.min, vec2(r.width(), HEAD * z));
            p.rect_filled(head, egui::CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 }, if on { c(s.select) } else { c(s.surface) });
            p.rect_stroke(r, 5.0, Stroke::new(if on { 1.6 } else { 1.0 }, c(if on { s.accent } else { s.border })), egui::StrokeKind::Outside);
            p.text(head.left_center() + vec2(9.0 * z, 0.0), Align2::LEFT_CENTER, &m.name, FontId::proportional(14.5 * z), c(s.text));
            p.text(head.right_center() - vec2(9.0 * z, 0.0), Align2::RIGHT_CENTER, &m.app, FontId::proportional(11.0 * z), c(s.weak));
            if z < 0.4 {
                continue;
            }
            let clip = p.with_clip_rect(r.intersect(area));
            for (i, f) in m.fields.iter().enumerate() {
                let y = r.top() + (HEAD + (i as f32 + 0.5) * LINE) * z;
                clip.text(pos2(r.left() + 9.0 * z, y), Align2::LEFT_CENTER, &f.name, FontId::proportional(12.5 * z), c(if f.pk { s.weak } else { s.text }));
                let kind = f.kind.trim_end_matches("Field");
                clip.text(pos2(r.right() - 9.0 * z, y), Align2::RIGHT_CENTER, format!("{kind}{}", if f.null { "?" } else { "" }), FontId::proportional(11.0 * z), c(if f.to.is_some() { s.accent } else { s.weak }));
            }
        }
    }

    fn query_ui(&mut self, ui: &mut Ui, s: &'static Scheme, size: f32, go: &mut Option<Go>) {
        let back = egui::Frame::new().fill(c(s.bg)).inner_margin(egui::Margin::symmetric(8, 6));
        egui::Panel::top("orm-query").frame(back).show(ui, |ui| {
            let id = Id::new("orm-code");
            // (Before the field: Ctrl+Enter isn't a new line.)
            if ui.memory(|m| m.has_focus(id)) && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter) || i.consume_key(Modifiers::NONE, Key::F9)) {
                *go = Some(Go::Run { offset: 0, write: false, explain: false });
            }
            let mut lay = |ui: &Ui, b: &dyn egui::TextBuffer, wrap: f32| {
                let job = paint(b.as_str(), Lang::Python, s, size, wrap);
                ui.fonts_mut(|f| f.layout_job(job))
            };
            egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                let r = ui.add(egui::TextEdit::multiline(&mut self.query).id(id).hint_text("Article.objects.filter(published=True)").desired_rows(3).desired_width(f32::INFINITY).layouter(&mut lay));
                if r.changed() {
                    // (Written by hand from now on.)
                    self.build = None;
                }
            });
            ui.horizontal(|ui| {
                if self.run.is_some() {
                    if ui.button(t("⏹ Остановить", "⏹ Stop")).clicked() {
                        self.run = None;
                    }
                    ui.spinner();
                } else {
                    if ui.button(t("▶ Выполнить", "▶ Run")).on_hover_text("Ctrl+Enter, F9").clicked() {
                        *go = Some(Go::Run { offset: 0, write: false, explain: false });
                    }
                    if ui.button("EXPLAIN").on_hover_text(t("Как база будет искать", "How the database will search")).clicked() {
                        *go = Some(Go::Run { offset: 0, write: false, explain: true });
                    }
                }
                let mut on = self.build.is_some();
                if ui.toggle_value(&mut on, t("Конструктор", "Builder")).on_hover_text(t("Собрать запрос из списков", "Put a query together from lists")).changed() {
                    self.build = on.then(Build::default);
                    self.built();
                }
                ui.menu_button(t("История", "History"), |ui| {
                    if self.history.is_empty() {
                        ui.weak(t("Пока пусто", "Nothing yet"));
                    }
                    for h in self.history.iter().rev().take(20) {
                        let short: String = h.replace('\n', " ").chars().take(90).collect();
                        if ui.button(RichText::new(short).monospace()).clicked() {
                            self.query = h.clone();
                            self.build = None;
                        }
                    }
                });
                if let Some(m) = self.model()
                    && let Some(a) = self.all.admin.as_ref().filter(|_| m.file.is_some())
                    && ui.button(t("Добавить в админке", "Add in the admin")).clicked()
                {
                    *go = Some(Go::Admin(format!("{a}{}/{}/add/", m.app, m.name.to_lowercase())));
                }
            });
            self.build_ui(ui);
        });
        let Some(a) = &mut self.answer else {
            egui::CentralPanel::default().frame(back.fill(c(s.field))).show(ui, |ui| {
                ui.weak(t("Выберите модель слева или напишите запрос. Доступны все модели проекта, F, Q, Count, Sum и остальное из django.db.models.", "Choose a model on the left or write a query. All the project's models are at hand, with F, Q, Count, Sum and the rest of django.db.models."));
            });
            return;
        };
        // What it did.
        egui::Panel::top("orm-said").frame(back).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if let Some(e) = &a.error {
                    let at = a.line.map(|l| format!(" ({} {l})", t("строка", "line"))).unwrap_or_default();
                    ui.colored_label(RED, format!("{e}{at}")).on_hover_text(&a.trace);
                    return;
                }
                if a.writes > 0 {
                    if a.kept {
                        ui.colored_label(GREEN, format!("{} {}", t("Записано в базу, строк:", "Written to the database, rows:"), a.changed));
                    } else {
                        ui.colored_label(ORANGE, format!("{} {}. {}", t("Запрос меняет данные, строк:", "The query changes data, rows:"), a.changed, t("Это была проба, в базе всё по-прежнему.", "That was a trial, the database is as it was.")));
                        if self.run.is_none() && ui.button(RichText::new(t("Выполнить по-настоящему", "Do it for real")).strong()).clicked() {
                            *go = Some(Go::Run { offset: 0, write: true, explain: false });
                        }
                    }
                    ui.separator();
                }
                if !a.columns.is_empty() {
                    let from = if a.rows.is_empty() { 0 } else { self.offset + 1 };
                    let all = a.total.map(|t| t.to_string()).unwrap_or("?".into());
                    if self.offset > 0 || a.more {
                        ui.label(format!("{from}–{} {} {all}", self.offset + a.rows.len(), t("из", "of")));
                        if ui.add_enabled(self.offset > 0, egui::Button::new("◀").small()).clicked() {
                            *go = Some(Go::Run { offset: self.offset.saturating_sub(PAGE), write: false, explain: false });
                        }
                        if ui.add_enabled(a.more, egui::Button::new("▶").small()).clicked() {
                            *go = Some(Go::Run { offset: self.offset + PAGE, write: false, explain: false });
                        }
                    } else {
                        ui.label(format!("{}: {}", t("Строк", "Rows"), a.rows.len()));
                    }
                    if !a.rows.is_empty() && ui.small_button("CSV").on_hover_text(t("Скопировать эти строки", "Copy these rows")).clicked() {
                        ui.ctx().copy_text(csv(a));
                    }
                }
                let ms: f64 = a.sql.iter().map(|q| q.ms).sum();
                ui.weak(format!("SQL: {}, {ms:.1} {}", a.sql.len(), t("мс", "ms")));
                if a.repeats >= 4 {
                    ui.colored_label(ORANGE, format!("{} {}: {}", t("Один и тот же запрос повторён раз:", "The same query was made, times:"), a.repeats, t("помогут select_related или prefetch_related", "select_related or prefetch_related will help")));
                }
                ui.toggle_value(&mut self.sql_hidden, t("Скрыть SQL", "Hide the SQL"));
            });
        });
        if !self.sql_hidden && !(a.sql.is_empty() && a.printed.is_empty()) {
            egui::Panel::bottom("orm-sql").resizable(true).default_size(190.0).min_size(50.0).frame(back.fill(c(s.back))).show(ui, |ui| {
                egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                    if !a.printed.trim().is_empty() {
                        ui.monospace(a.printed.trim_end());
                        ui.separator();
                    }
                    for (i, q) in a.sql.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.weak(format!("{} · {:.2} {}", i + 1, q.ms, t("мс", "ms")));
                            if q.write {
                                ui.colored_label(ORANGE, t("меняет данные", "changes data"));
                            }
                            if ui.small_button(t("Копировать", "Copy")).clicked() {
                                ui.ctx().copy_text(q.sql.clone());
                            }
                        });
                        ui.add(egui::Label::new(sql(&q.sql, s, size * 0.95)).selectable(true).extend());
                        ui.add_space(6.0);
                    }
                });
            });
        }
        let mut edit = None;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(c(s.field))).show(ui, |ui| {
            if a.columns.is_empty() {
                if let Some(x) = &a.text {
                    egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| ui.add(egui::Label::new(RichText::new(x).monospace().size(size)).selectable(true).extend()));
                }
                return;
            }
            edit = grid(ui, a, &mut self.cell, s, size);
        });
        if let Some((r, col)) = edit {
            let (Some(model), Some(Some(key))) = (a.model.clone(), a.keys.get(r)) else { return };
            let x = &a.columns[col];
            let v = a.rows[r][col].clone();
            let mut text = v.clone().unwrap_or_default();
            if x.to.is_some() {
                text = text.split(" · ").next().unwrap_or("").to_string();
            }
            let key = key.clone();
            let (field, kind) = (x.name.clone(), x.kind.clone());
            let can_null = self.find(&model).and_then(|m| m.fields.iter().find(|f| f.name == field)).is_some_and(|f| f.null);
            self.edit = Some(Edit { model, key, field, kind, text, null: v.is_none(), can_null, error: String::new(), fresh: true });
        }
    }

    fn build_ui(&mut self, ui: &mut Ui) {
        let Some(mut b) = self.build.take() else { return };
        let Some(m) = self.model().cloned() else { return };
        let paths = self.paths(&m);
        let near: Vec<String> = paths.iter().filter(|p| !self.kind(&m, p).1).cloned().collect();
        let mut now = false;
        ui.separator();
        let mut gone = None;
        for (i, x) in b.conds.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                ui.horizontal(|ui| {
                    now |= choose(ui, "path", &mut x.path, &paths, t("поле", "field"), 190.0);
                    now |= ui.toggle_value(&mut x.not, t("не", "not")).changed();
                    egui::ComboBox::from_id_salt("look").selected_text(t(LOOKUPS[x.look].1, LOOKUPS[x.look].2)).width(110.0).show_ui(ui, |ui| {
                        for (k, l) in LOOKUPS.iter().enumerate() {
                            now |= ui.selectable_value(&mut x.look, k, t(l.1, l.2)).changed();
                        }
                    });
                    let yes = self.kind(&m, &x.path).0 == "BooleanField" || LOOKUPS[x.look].0 == "isnull";
                    if yes {
                        let mut on = literal("BooleanField", if x.value.is_empty() { "1" } else { &x.value }) == "True";
                        let name = if on { t("да", "yes") } else { t("нет", "no") };
                        if ui.checkbox(&mut on, name).changed() || x.value.is_empty() {
                            x.value = if on { "1" } else { "0" }.into();
                            now = true;
                        }
                    } else {
                        let hint = if LOOKUPS[x.look].0 == "in" { t("через запятую", "by commas") } else { t("значение", "value") };
                        now |= ui.add(egui::TextEdit::singleline(&mut x.value).hint_text(hint).desired_width(200.0)).on_hover_text(t("Со знаком = в начале — код: =timezone.now(), =F(\"created\")", "With = in front, code: =timezone.now(), =F(\"created\")")).changed();
                    }
                    if ui.small_button("🗙").clicked() {
                        gone = Some(i);
                    }
                });
            });
        }
        if let Some(i) = gone {
            b.conds.remove(i);
            now = true;
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(t("+ Условие", "+ Condition")).clicked() {
                b.conds.push(Cond::default());
            }
            ui.label(t("Сортировать", "Sort by"));
            ui.add_enabled_ui(b.group.is_empty(), |ui| {
                now |= choose(ui, "sort", &mut b.sort, &near, t("как в модели", "as the model does"), 150.0);
                now |= ui.toggle_value(&mut b.desc, t("по убыванию", "descending")).changed();
            });
            ui.separator();
            ui.label(t("Сгруппировать", "Group by"));
            now |= choose(ui, "group", &mut b.group, &paths, t("нет", "no"), 150.0);
            if !b.group.is_empty() {
                egui::ComboBox::from_id_salt("sum").selected_text(SUMS[b.sum]).width(70.0).show_ui(ui, |ui| {
                    for (k, n) in SUMS.iter().enumerate() {
                        now |= ui.selectable_value(&mut b.sum, k, *n).changed();
                    }
                });
                now |= choose(ui, "of", &mut b.of, &paths, t("строк", "rows"), 150.0);
            }
        });
        self.build = Some(b);
        if now {
            self.built();
        }
    }
}

impl Model {
    fn menu(&self, ui: &mut Ui, admin: &Option<String>, go: &mut Option<Go>) {
        if ui.button(t("Данные", "Data")).clicked() {
            *go = Some(Go::Look(self.label.clone()));
        }
        if let Some(f) = &self.file {
            if ui.button(t("Код", "Code")).clicked() {
                *go = Some(Go::Open(f.clone(), self.line));
            }
            if ui.button(t("+ Поле", "+ Field")).clicked() {
                *go = Some(Go::Form(Form::new(What::Field(self.label.clone(), None), &self.app)));
            }
        }
        if let Some(a) = admin
            && ui.button(t("В админке", "In the admin")).clicked()
        {
            *go = Some(Go::Admin(format!("{a}{}/{}/", self.app, self.name.to_lowercase())));
        }
    }
}

const BOX: f32 = 230.0;
const HEAD: f32 = 28.0;
const LINE: f32 = 19.0;

fn high(m: &Model) -> f32 {
    HEAD + m.fields.len() as f32 * LINE + 6.0
}

pub(super) fn csv(a: &Answer) -> String {
    let cell = |s: &str| if s.contains([',', '"', '\n']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() };
    let mut out = a.columns.iter().map(|x| cell(&x.name)).collect::<Vec<_>>().join(",") + "\n";
    for r in &a.rows {
        out += &(r.iter().map(|v| cell(v.as_deref().unwrap_or(""))).collect::<Vec<_>>().join(",") + "\n");
    }
    out
}

/// The rows; the cell to change, on a double click.
pub(super) fn grid(ui: &mut Ui, a: &mut Answer, cell: &mut Option<(usize, usize)>, s: &Scheme, size: f32) -> Option<(usize, usize)> {
    let font = FontId::proportional(size);
    let row = ui.fonts_mut(|f| f.row_height(&font)) + 8.0;
    let line = |v: &str| -> String { v.chars().take(120).map(|ch| if ch == '\n' { '⏎' } else { ch }).collect() };
    if a.wide.len() != a.columns.len() {
        a.wide = (0..a.columns.len())
            .map(|k| {
                let mut w = ui.painter().layout_no_wrap(a.columns[k].name.clone(), font.clone(), Color32::WHITE).size().x;
                for r in a.rows.iter().take(60) {
                    w = w.max(ui.painter().layout_no_wrap(line(r[k].as_deref().unwrap_or("NULL")), font.clone(), Color32::WHITE).size().x);
                }
                (w + 20.0).clamp(46.0, 340.0)
            })
            .collect();
    }
    let total: f32 = a.wide.iter().sum();
    let mut edit = None;
    let border = Stroke::new(1.0, mix(c(s.field), c(s.text), 0.09));
    let draw = |ui: &Ui, r: Rect, text: String, col: Color32| {
        let p = ui.painter().with_clip_rect(r.shrink2(vec2(4.0, 0.0)).intersect(ui.clip_rect()));
        p.text(r.left_center() + vec2(9.0, 0.0), Align2::LEFT_CENTER, text, font.clone(), col);
        ui.painter().vline(r.right(), r.y_range(), border);
    };
    egui::ScrollArea::horizontal().auto_shrink(false).show(ui, |ui| {
        ui.set_min_width(total);
        ui.spacing_mut().item_spacing.y = 0.0;
        let (head, _) = ui.allocate_exact_size(vec2(total.max(ui.available_width()), row), Sense::hover());
        ui.painter().rect_filled(head, 0.0, c(s.bg));
        let mut x = head.left();
        for (k, w) in a.columns.iter().zip(&a.wide) {
            let r = Rect::from_min_size(pos2(x, head.top()), vec2(*w, row));
            draw(ui, r, k.name.clone(), c(s.weak));
            x += w;
        }
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, row, a.rows.len(), |ui, range| {
            for i in range {
                let (all, resp) = ui.allocate_exact_size(vec2(total.max(ui.available_width()), row), Sense::click());
                if i % 2 == 1 {
                    ui.painter().rect_filled(all, 0.0, mix(c(s.field), c(s.text), 0.025));
                }
                let mut x = all.left();
                for (k, w) in a.wide.iter().enumerate() {
                    let r = Rect::from_min_size(pos2(x, all.top()), vec2(*w, row));
                    x += w;
                    if *cell == Some((i, k)) {
                        ui.painter().rect_filled(r, 0.0, c(s.select));
                    }
                    let v = a.rows[i][k].as_deref();
                    draw(ui, r, v.map_or("NULL".into(), &line), c(if v.is_none() || !a.columns[k].edit { s.weak } else { s.text }));
                    if resp.hover_pos().is_some_and(|p| r.contains(p)) {
                        if resp.clicked() {
                            *cell = Some((i, k));
                        }
                        // (One cut short can't be put back whole.)
                        if resp.double_clicked() && a.columns[k].edit && v.is_none_or(|v| v.chars().count() <= 2000) {
                            edit = Some((i, k));
                        }
                    }
                }
            }
        });
    });
    if let Some((i, k)) = *cell
        && ui.memory(|m| m.focused().is_none())
        && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)))
    {
        ui.ctx().copy_text(a.rows[i][k].clone().unwrap_or_default());
    }
    edit
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn fields_back_and_forth() {
        // What's written in a class comes through the form as it was.
        let src = |call: &str, args: &[&str], kw: &[(&str, &str)]| Source { call: call.into(), args: args.iter().map(|a| a.to_string()).collect(), kwargs: kw.iter().map(|k| (k.0.into(), k.1.into())).collect(), line: 1 };
        for (s, want) in [
            (src("models.CharField", &["\"имя\""], &[("max_length", "100"), ("unique", "True")]), "x = models.CharField(\"имя\", max_length=100, unique=True)"),
            (src("models.SlugField", &[], &[("max_length", "60")]), "x = models.SlugField(max_length=60)"),
            (src("models.SlugField", &[], &[]), "x = models.SlugField()"),
            (src("models.CharField", &["_(\"name\")"], &[("max_length", "9"), ("choices", "KINDS"), ("default", "\"a\"")]), "x = models.CharField(_(\"name\"), max_length=9, default=\"a\", choices=KINDS)"),
            (src("models.ForeignKey", &["Category", "models.PROTECT"], &[("null", "True"), ("verbose_name", "\"раздел\""), ("db_index", "False")]), "x = models.ForeignKey(Category, on_delete=models.PROTECT, verbose_name=\"раздел\", null=True, db_index=False)"),
            (src("models.ManyToManyField", &["\"Tag\""], &[("blank", "True"), ("through", "\"T\"")]), "x = models.ManyToManyField(\"Tag\", blank=True, through=\"T\")"),
            (src("models.DateTimeField", &[], &[("auto_now_add", "True")]), "x = models.DateTimeField(auto_now_add=True)"),
            (src("MoneyField", &["\"цена\""], &[("max_digits", "14"), ("currency", "\"RUB\"")]), "x = MoneyField(\"цена\", max_digits=14, currency=\"RUB\")"),
        ] {
            let got = Row::of("x", &s).code();
            assert_eq!(got, want);
        }
        let mut f = Form::new(What::Model, "shop");
        f.name = "Product".into();
        f.title = "товар \"А\"".into();
        f.rows = vec![Row { name: "name".into(), ..Row::default() }, Row { name: "price".into(), kind: "DecimalField".into(), ..Row::default() }];
        f.order = "-price".into();
        assert_eq!(f.wrong(), None);
        assert_eq!(f.code(), "class Product(models.Model):\n    name = models.CharField(max_length=200)\n    price = models.DecimalField(max_digits=10, decimal_places=2)\n\n    class Meta:\n        verbose_name = \"товар \\\"А\\\"\"\n        ordering = [\"-price\"]\n\n    def __str__(self):\n        return self.name\n");
        f.rows[1].name = "name".into();
        assert!(f.wrong().is_some());
        for bad in ["", "имя", "a b", "a__b", "class", "1a", "a_"] {
            assert!(!fit(bad), "{bad}");
        }
    }

    #[test]
    fn queries_built() {
        let kind = |p: &str| match p {
            "n" => ("IntegerField".to_string(), false),
            "ok" => ("BooleanField".into(), false),
            "tags__name" => ("CharField".into(), true),
            _ => ("CharField".into(), false),
        };
        let cond = |path: &str, look: &str, value: &str, not| Cond { path: path.into(), look: LOOKUPS.iter().position(|l| l.0 == look).unwrap(), value: value.into(), not };
        let mut b = Build::default();
        assert_eq!(b.code("A", kind), "A.objects.all()");
        b.conds = vec![cond("n", "gt", "5", false), cond("name", "exact", "5 \"x\"", false), cond("ok", "exact", "0", true), cond("n", "in", "1, 2", true), cond("n", "gt", "=F(\"m\")", false)];
        b.sort = "name".into();
        b.desc = true;
        assert_eq!(b.code("A", kind), "A.objects.filter(n__gt=5, name=\"5 \\\"x\\\"\").filter(n__gt=F(\"m\")).exclude(ok=False).exclude(n__in=[1, 2]).order_by(\"-name\")");
        b.conds = vec![cond("tags__name", "isnull", "", false)];
        b.sort.clear();
        assert_eq!(b.code("A", kind), "A.objects.filter(tags__name__isnull=True).distinct()");
        b.conds.clear();
        b.group = "name".into();
        assert_eq!(b.code("A", kind), "A.objects.values(\"name\").annotate(n=Count(\"pk\")).order_by(\"-n\")");
        assert_eq!(literal("CharField", "007"), "\"007\"");
        assert_eq!(literal("IntegerField", "007"), "\"007\"");
    }
}
