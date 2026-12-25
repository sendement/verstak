//! What a Django project has, read from its files without running it:
//! models, page names, templates, static files, template tags. And the
//! hints made of that, for what no language server knows.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

use crate::syntax::Lang;

macro_rules! re {
    ($s:expr) => {{
        static RE: OnceLock<Regex> = OnceLock::new();
        RE.get_or_init(|| Regex::new($s).unwrap())
    }};
}

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub name: String,
    pub kind: String,
    pub line: usize,
    /// The model it leads to.
    pub to: Option<String>,
    related: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub name: String,
    pub path: PathBuf,
    pub line: usize,
    /// How it's imported: `main.models`.
    pub module: String,
    bases: Vec<String>,
    abstract_: bool,
    pub fields: Vec<Field>,
}

/// A name and where it comes from.
#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    pub name: String,
    pub detail: String,
    pub path: PathBuf,
    pub line: usize,
}

/// What another model's field makes on this one.
#[derive(Clone, Debug, PartialEq)]
pub struct Back {
    /// As an attribute: `article_set`.
    pub name: String,
    /// In a lookup: `article`.
    pub query: String,
    pub from: String,
    /// One object, not many.
    pub one: bool,
    pub path: PathBuf,
    pub line: usize,
}

#[derive(Default, Clone, Debug)]
pub struct Facts {
    pub models: Vec<Model>,
    pub urls: Vec<Named>,
    pub templates: Vec<Named>,
    pub statics: Vec<Named>,
    /// Of the project's own libraries; `detail` is the library.
    pub tags: Vec<Named>,
    pub filters: Vec<Named>,
    /// What views give to a template.
    pub given: HashMap<String, BTreeSet<String>>,
    pub back: HashMap<String, Vec<Back>>,
}

/// The text to the bracket that pairs with the one just before it.
fn inside(s: &str) -> &str {
    let (mut deep, mut quote) = (1, None);
    let mut it = s.char_indices();
    while let Some((i, c)) = it.next() {
        match (c, quote) {
            ('\\', Some(_)) => _ = it.next(),
            (c, Some(q)) if c == q => quote = None,
            (_, Some(_)) => {}
            ('"' | '\'', None) => quote = Some(c),
            ('(' | '[' | '{', None) => deep += 1,
            (')' | ']' | '}', None) => {
                deep -= 1;
                if deep == 0 {
                    return &s[..i];
                }
            }
            _ => {}
        }
    }
    s
}

fn line_of(s: &str, at: usize) -> usize {
    s[..at].matches('\n').count()
}

fn models(text: &str, path: &Path, module: &str) -> Vec<Model> {
    let mut out = Vec::new();
    for m in re!(r"(?m)^class\s+(\w+)\s*(?:\(([^)]*)\))?\s*:").captures_iter(text) {
        let end = m.get(0).unwrap().end();
        let body = &text[end..];
        let stop = re!(r"(?m)^[^\s#)\]}]").find(body).map_or(body.len(), |x| x.start());
        let body = &body[..stop];
        let bases: Vec<String> = m.get(2).map_or("", |b| b.as_str()).split(',').filter_map(|b| Some(b.trim().rsplit('.').next()?.to_string())).filter(|b| !b.is_empty()).collect();
        let mut fields = Vec::new();
        for f in re!(r"(?m)^(?:    |\t)(\w+)\s*(?::[^=\n]+)?=\s*(?:\w+\.)*(\w*(?:Field|ForeignKey|Relation|Manager|TaggableManager))\s*(?:\[[^\]]*\])?\(").captures_iter(body) {
            let (name, kind) = (f[1].to_string(), f[2].to_string());
            let args = inside(&body[f.get(0).unwrap().end()..]);
            let leads = matches!(kind.as_str(), "ForeignKey" | "OneToOneField" | "ManyToManyField" | "GenericRelation" | "ParentalKey" | "TreeForeignKey");
            let to = leads.then(|| re!(r#"^\s*(?:to\s*=\s*)?["']?([\w.]+(?:\(\))?)"#).captures(args).map(|c| c[1].rsplit('.').next().unwrap_or("").to_string())).flatten();
            let to = to.map(|t| match t.as_str() {
                "self" => m[1].to_string(),
                "AUTH_USER_MODEL" | "get_user_model()" => "User".into(),
                _ => t,
            });
            let related = re!(r#"related_name\s*=\s*["']([^"']+)["']"#).captures(args).map(|c| c[1].to_string());
            fields.push(Field { name, kind, line: line_of(text, end + f.get(1).unwrap().start()), to, related });
        }
        out.push(Model { name: m[1].into(), path: path.into(), line: line_of(text, m.get(0).unwrap().start()), module: module.into(), bases, abstract_: re!(r"(?m)^\s+abstract\s*=\s*True").is_match(body), fields });
    }
    out
}

/// Django's own user, which most projects lead to.
fn user() -> Model {
    let fields = [("username", "CharField"), ("first_name", "CharField"), ("last_name", "CharField"), ("email", "EmailField"), ("password", "CharField"), ("is_staff", "BooleanField"), ("is_active", "BooleanField"), ("is_superuser", "BooleanField"), ("last_login", "DateTimeField"), ("date_joined", "DateTimeField"), ("groups", "ManyToManyField"), ("user_permissions", "ManyToManyField")];
    let fields = fields.iter().map(|(n, k)| Field { name: n.to_string(), kind: k.to_string(), line: 0, to: None, related: None }).collect();
    Model { name: "User".into(), path: PathBuf::new(), line: 0, module: "django.contrib.auth.models".into(), bases: Vec::new(), abstract_: false, fields }
}

impl Facts {
    pub fn read(root: &Path) -> Facts {
        let files: Vec<PathBuf> = crate::files::walk(root).filter(|p| !p.strip_prefix(root).unwrap_or(p).components().any(|c| matches!(c.as_os_str().to_str(), Some(".venv" | "venv" | "env" | "migrations" | "__pycache__" | "release" | "staticfiles")))).collect();
        // (Modules are named from where manage.py is.)
        let base = files.iter().filter(|p| p.ends_with("manage.py")).min_by_key(|p| p.components().count()).and_then(|p| p.parent()).unwrap_or(root).to_path_buf();
        Self::of(&files, &base)
    }

    fn of(files: &[PathBuf], base: &Path) -> Facts {
        let mut f = Facts::default();
        for p in files {
            let parts: Vec<String> = p.strip_prefix(base).unwrap_or(p).components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            let after = |dir: &str| parts[..parts.len() - 1].iter().position(|c| c == dir).map(|i| parts[i + 1..].join("/"));
            if let Some(name) = after("templates") {
                f.templates.push(Named { detail: parts[..1].concat(), name, path: p.clone(), line: 0 });
            } else if let Some(name) = after("static") {
                f.statics.push(Named { detail: String::new(), name, path: p.clone(), line: 0 });
            }
            if p.extension().is_none_or(|e| e != "py") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(p) else { continue };
            let file = parts.last().unwrap().as_str();
            let within = |d: &str| parts.len() > 1 && parts[parts.len() - 2] == d;
            if file == "models.py" || within("models") {
                let module = parts.join(".");
                let module = module.trim_end_matches(".py").trim_end_matches(".__init__");
                f.models.extend(models(&text, p, module));
            }
            if text.contains("urlpatterns") {
                let app = re!(r#"(?m)^app_name\s*=\s*["']([\w-]+)["']"#).captures(&text).map(|c| format!("{}:", &c[1])).unwrap_or_default();
                for m in re!(r"\b(?:re_)?path\s*\(|\burl\s*\(").find_iter(&text) {
                    let args = inside(&text[m.end()..]);
                    if let Some(n) = re!(r#"\bname\s*=\s*["']([^"']+)["']"#).captures(args) {
                        let route = re!(r#"^\s*r?["']([^"']*)["']"#).captures(args).map_or(String::new(), |c| format!("/{}", &c[1]));
                        f.urls.push(Named { name: format!("{app}{}", &n[1]), detail: route, path: p.clone(), line: line_of(&text, m.start()) });
                    }
                }
            }
            if within("templatetags") {
                let lib = file.trim_end_matches(".py").to_string();
                for m in re!(r#"(?m)^@\w+\.(filter|simple_tag|inclusion_tag|simple_block_tag|tag)\b(.*)\n(?:@.*\n)*def\s+(\w+)"#).captures_iter(&text) {
                    let named = re!(r#"^\(\s*["']([\w-]+)["']\s*[,)]|name\s*=\s*["']([\w-]+)["']"#).captures(&m[2]).filter(|_| &m[1] != "inclusion_tag" || m[2].contains("name")).and_then(|c| c.get(2).or(c.get(1)).map(|x| x.as_str().to_string()));
                    let n = Named { name: named.unwrap_or(m[3].into()), detail: lib.clone(), path: p.clone(), line: line_of(&text, m.get(3).unwrap().start()) };
                    if &m[1] == "filter" { f.filters.push(n) } else { f.tags.push(n) }
                }
            }
            for m in re!(r#"\brender\s*\(\s*\w+(?:\.\w+)*\s*,\s*["']([^"']+)["']\s*,\s*\{"#).captures_iter(&text) {
                let keys = inside(&text[m.get(0).unwrap().end()..]).to_string();
                f.given.entry(m[1].into()).or_default().extend(re!(r#"["'](\w+)["']\s*:"#).captures_iter(&keys).map(|k| k[1].to_string()));
            }
            for m in re!(r"(?m)^class\s+\w+\s*\(([^)]*View[^)]*)\)\s*:").captures_iter(&text) {
                let body = &text[m.get(0).unwrap().end()..];
                let body = &body[..re!(r"(?m)^[^\s#)\]}]").find(body).map_or(body.len(), |x| x.start())];
                let Some(tpl) = re!(r#"template_name\s*=\s*["']([^"']+)["']"#).captures(body) else { continue };
                let g = f.given.entry(tpl[1].into()).or_default();
                g.insert("view".into());
                for (sign, names) in [("ListView", &["object_list", "page_obj", "paginator", "is_paginated"][..]), ("DetailView", &["object"]), ("CreateView", &["form"]), ("UpdateView", &["form", "object"]), ("FormView", &["form"]), ("DeleteView", &["object"])] {
                    if m[1].contains(sign) {
                        g.extend(names.iter().map(|n| n.to_string()));
                    }
                }
                g.extend(re!(r#"context_object_name\s*=\s*["'](\w+)["']|(?:context|ctx|data)\[["'](\w+)["']\]"#).captures_iter(body).filter_map(|c| Some(c.get(1).or(c.get(2))?.as_str().to_string())));
                if let Some(model) = re!(r"(?m)^\s+model\s*=\s*(\w+)").captures(body) {
                    let low = model[1].to_lowercase();
                    g.insert(if m[1].contains("ListView") { format!("{low}_list") } else { low });
                }
            }
        }
        f.settle();
        f
    }

    /// Fields of the parents are the model's too; relations have two ends.
    fn settle(&mut self) {
        let all: HashMap<String, Model> = self.models.iter().map(|m| (m.name.clone(), m.clone())).collect();
        for m in &mut self.models {
            let (mut todo, mut seen) = (m.bases.clone(), HashSet::from([m.name.clone()]));
            while let Some(b) = todo.pop() {
                if seen.insert(b.clone())
                    && let Some(p) = all.get(&b)
                {
                    let new: Vec<Field> = p.fields.iter().filter(|f| !m.fields.iter().any(|x| x.name == f.name)).cloned().collect();
                    m.fields.extend(new);
                    todo.extend(p.bases.clone());
                }
            }
            if m.bases.iter().any(|b| b == "AbstractUser") {
                m.fields.extend(user().fields);
            }
        }
        // (A class in models.py that isn't one: choices, managers.)
        self.models.retain(|m| !m.fields.is_empty() || m.bases.iter().any(|b| b == "Model" || all.contains_key(b)));
        self.models.retain(|m| !m.bases.iter().any(|b| b.ends_with("Manager") || b.ends_with("QuerySet") || b.ends_with("Choices") || b.ends_with("Form")));
        if !self.models.iter().any(|m| m.name == "User") {
            self.models.push(user());
        }
        for m in self.models.iter().filter(|m| !m.abstract_) {
            for f in &m.fields {
                let Some(to) = &f.to else { continue };
                let low = m.name.to_lowercase();
                let named = f.related.as_ref().map(|r| r.replace("%(class)s", &low).replace("%(model_name)s", &low));
                if named.as_ref().is_some_and(|r| r.ends_with('+')) {
                    continue;
                }
                let one = f.kind == "OneToOneField";
                let name = named.clone().unwrap_or(if one { low.clone() } else { format!("{low}_set") });
                self.back.entry(to.clone()).or_default().push(Back { name, query: named.unwrap_or(low), from: m.name.clone(), one, path: m.path.clone(), line: f.line });
            }
        }
        for v in [&mut self.urls, &mut self.templates, &mut self.statics, &mut self.tags, &mut self.filters] {
            v.sort_by(|a, b| a.name.cmp(&b.name));
        }
        self.models.sort_by(|a, b| a.name.cmp(&b.name));
    }

    pub fn model(&self, name: &str) -> Option<&Model> {
        self.models.iter().find(|m| m.name == name)
    }

    fn backs(&self) -> impl Iterator<Item = &Back> {
        self.back.values().flatten()
    }

    /// Imports of every model, for a notebook's cells.
    pub fn imports(&self) -> Vec<String> {
        let mut by: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for m in self.models.iter().filter(|m| !m.abstract_) {
            by.entry(&m.module).or_default().push(&m.name);
        }
        by.iter().map(|(m, n)| format!("from {m} import {}", n.join(", "))).collect()
    }

    /// Whether Django makes such an attribute, though the code doesn't say.
    pub fn made(&self, attr: &str, text: &str) -> bool {
        self.backs().any(|b| b.name == attr)
            || re!(r"^get_(?:next_by_|previous_by_)?\w+_(?:display|order)$|^get_(?:next|previous)_by_\w+$").is_match(attr)
            // (`annotate(total=…)`.)
            || Regex::new(&format!(r"\b{}\s*=[^=]", regex::escape(attr))).is_ok_and(|r| r.find_iter(text).any(|m| text[..m.start()].rfind("annotate").is_some_and(|a| m.start() - a < 600)))
    }

    /// The model a chain of names before a call or a dot is about:
    /// `Article.objects.filter()`, `a.author.articles`.
    fn model_of(&self, chain: &str) -> Option<&Model> {
        // (Calls' arguments out, then the names from the last.)
        let mut flat = String::new();
        let mut deep = 0;
        for c in chain.chars().rev() {
            match c {
                ')' | ']' => deep += 1,
                '(' | '[' if deep > 0 => deep -= 1,
                _ if deep > 0 => {}
                c if c.is_alphanumeric() || c == '_' || c == '.' => flat.push(c),
                c if c.is_whitespace() && (flat.ends_with('.') || flat.is_empty()) => {}
                // (A chain written over several lines.)
                '\n' => {}
                c if c.is_whitespace() => break,
                _ => break,
            }
        }
        let flat: String = flat.chars().rev().collect();
        let names: Vec<&str> = flat.split('.').filter(|n| !n.is_empty()).collect();
        for (i, n) in names.iter().enumerate().rev() {
            if let Some(b) = self.backs().find(|b| b.name == *n) {
                return self.model(&b.from);
            }
            if names.get(i + 1).is_some_and(|x| x.ends_with("objects") || x.ends_with("_manager")) || i == 0 {
                if let Some(m) = self.model(n) {
                    return Some(m);
                }
            }
            if i > 0
                && let Some(to) = self.models.iter().flat_map(|m| &m.fields).find(|f| f.name == *n).and_then(|f| f.to.as_ref())
            {
                return self.model(to);
            }
        }
        None
    }
}

/// A hint of our own.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Own {
    pub label: String,
    pub detail: String,
    /// f field, m method, v value, t tag, p file or page, k class
    pub sign: char,
    /// A snippet; empty: the label.
    pub insert: String,
    /// Signs after the caret it takes the place of.
    pub tail: usize,
    pub rank: u8,
}

pub struct Hints {
    pub list: Vec<Own>,
    /// How much before the caret is typed of it already.
    pub typed: usize,
    /// Nothing else can be here: no need to ask the servers.
    pub only: bool,
}

fn own(label: impl Into<String>, detail: impl Into<String>, sign: char) -> Own {
    Own { label: label.into(), detail: detail.into(), sign, ..Default::default() }
}

const LOOKUPS: &[&str] = &["exact", "iexact", "contains", "icontains", "in", "gt", "gte", "lt", "lte", "startswith", "istartswith", "endswith", "iendswith", "range", "isnull", "regex", "iregex", "date", "year", "month", "day", "week_day", "hour", "minute", "time"];
const MANAGER: &[&str] = &["all", "filter", "exclude", "get", "create", "get_or_create", "update_or_create", "add", "remove", "set", "clear", "count", "exists", "first", "last", "order_by", "values", "values_list", "annotate", "aggregate", "select_related", "prefetch_related", "distinct", "update", "delete", "none", "bulk_create", "in_bulk", "iterator"];
const REQUEST: &[(&str, &str)] = &[("GET", "QueryDict"), ("POST", "QueryDict"), ("FILES", "MultiValueDict"), ("COOKIES", "dict"), ("META", "dict"), ("headers", "HttpHeaders"), ("method", "str"), ("path", "str"), ("path_info", "str"), ("body", "bytes"), ("scheme", "str"), ("encoding", "str"), ("content_type", "str"), ("user", "User"), ("session", "SessionBase"), ("resolver_match", "ResolverMatch")];
const REQUEST_CALLS: &[&str] = &["build_absolute_uri", "get_full_path", "get_host", "get_port", "is_secure", "accepts", "get_signed_cookie", "read", "readline"];
/// (tag, needs an end)
const TAGS: &[(&str, bool)] = &[("if", true), ("for", true), ("block", true), ("url", false), ("static", false), ("include", false), ("extends", false), ("load", false), ("csrf_token", false), ("with", true), ("comment", true), ("autoescape", true), ("filter", true), ("spaceless", true), ("verbatim", true), ("ifchanged", true), ("blocktranslate", true), ("translate", false), ("cycle", false), ("firstof", false), ("now", false), ("regroup", false), ("querystring", false), ("resetcycle", false), ("templatetag", false), ("widthratio", false), ("lorem", false), ("debug", false), ("partialdef", true), ("partial", false), ("cache", true), ("elif", false), ("else", false), ("empty", false)];
const FILTERS: &[&str] = &["add", "addslashes", "capfirst", "center", "cut", "date", "default", "default_if_none", "dictsort", "dictsortreversed", "divisibleby", "escape", "escapejs", "filesizeformat", "first", "floatformat", "force_escape", "get_digit", "iriencode", "join", "json_script", "last", "length", "linebreaks", "linebreaksbr", "linenumbers", "ljust", "lower", "make_list", "phone2numeric", "pluralize", "pprint", "random", "rjust", "safe", "safeseq", "slice", "slugify", "stringformat", "striptags", "time", "timesince", "timeuntil", "title", "truncatechars", "truncatechars_html", "truncatewords", "truncatewords_html", "unordered_list", "upper", "urlencode", "urlize", "urlizetrunc", "wordcount", "wordwrap", "yesno"];
const LIBS: &[&str] = &["static", "i18n", "l10n", "tz", "humanize", "cache"];
const FORLOOP: &[&str] = &["counter", "counter0", "revcounter", "revcounter0", "first", "last", "parentloop"];
/// Lookups that make or change: names of fields only, no `__`.
const WRITES: &[&str] = &["create", "acreate", "update", "aupdate"];

/// What a lookup may go on with after `path__`.
fn lookups(f: &Facts, m: Option<&Model>, path: &str, writes: bool) -> Vec<Own> {
    let steps: Vec<&str> = path.split("__").collect();
    let mut at = m;
    let mut last: Option<&Field> = None;
    for s in &steps[..steps.len() - 1] {
        let Some(now) = at else {
            // (Of an unknown model: lookups at least.)
            last = f.models.iter().flat_map(|m| &m.fields).find(|x| x.name == *s);
            at = last.and_then(|x| f.model(x.to.as_ref()?));
            continue;
        };
        last = now.fields.iter().find(|x| x.name == *s);
        at = match last {
            Some(x) => x.to.as_ref().and_then(|t| f.model(t)),
            None => f.back.get(&now.name).into_iter().flatten().find(|b| b.query == *s).and_then(|b| f.model(&b.from)),
        };
    }
    let mut v = Vec::new();
    let deep = steps.len() > 1;
    let push_all = |v: &mut Vec<Own>, m: &Model| {
        for x in &m.fields {
            let d = x.to.as_ref().map_or(x.kind.clone(), |t| format!("{} → {t}", x.kind));
            v.push(Own { insert: format!("{}=", x.name), ..own(&x.name, d, 'f') });
        }
        if !writes {
            v.push(Own { insert: "pk=".into(), rank: 1, ..own("pk", m.name.clone(), 'f') });
            v.push(Own { insert: "id=".into(), rank: 1, ..own("id", m.name.clone(), 'f') });
            for b in f.back.get(&m.name).into_iter().flatten() {
                v.push(Own { insert: format!("{}=", b.query), rank: 1, ..own(&b.query, format!("← {}", b.from), 'f') });
            }
        }
    };
    match at {
        Some(m) => push_all(&mut v, m),
        None if !deep => {
            for m in &f.models {
                push_all(&mut v, m);
            }
            v.sort_by(|a, b| a.label.cmp(&b.label));
            v.dedup_by(|a, b| a.label == b.label);
            v.iter_mut().for_each(|o| o.rank += 1);
        }
        None => {}
    }
    if deep && !writes {
        let _ = last;
        v.extend(LOOKUPS.iter().enumerate().map(|(i, l)| Own { insert: format!("{l}="), rank: if at.is_some() { 3 } else { 1 + (i > 12) as u8 }, ..own(*l, "", 'm') }));
    }
    v
}

fn python(before: &str, f: &Facts) -> Option<Hints> {
    let line = before.rsplit('\n').next().unwrap_or("");
    let n = |s: &str| s.chars().count();
    let names = |v: &[Named], sign: char| v.iter().map(|x| own(&x.name, &x.detail, sign)).collect::<Vec<_>>();
    // Names within quotes.
    if let Some(m) = re!(r#"\b(?:reverse|reverse_lazy|redirect|resolve_url)\(\s*["']([^"'\s]*)$"#).captures(line) {
        return Some(Hints { list: names(&f.urls, 'p'), typed: n(&m[1]), only: true });
    }
    if let Some(m) = re!(r#"(?:\brender(?:_to_string)?\([^"'()]*|\b(?:get_template|select_template)\(|\btemplate_name\s*=\s*)["']([^"'\s]*)$"#).captures(line) {
        return Some(Hints { list: names(&f.templates, 'p'), typed: n(&m[1]), only: true });
    }
    if let Some(m) = re!(r#"\b(?:ForeignKey|OneToOneField|ManyToManyField)\(\s*["']([\w.]*)$"#).captures(line) {
        return Some(Hints { list: f.models.iter().map(|m| own(&m.name, &m.module, 'k')).collect(), typed: n(&m[1]), only: true });
    }
    let tail: String = {
        let k = before.len().saturating_sub(1500);
        before[(k..).find(|i| before.is_char_boundary(*i)).unwrap_or(before.len())..].into()
    };
    // The call the caret is in: its name, what it's called on, its text so far.
    let mut deep = 0;
    let mut open = None;
    for (i, c) in tail.char_indices().rev() {
        match c {
            ')' | ']' | '}' => deep += 1,
            '(' | '[' | '{' if deep > 0 => deep -= 1,
            '(' => {
                open = Some(i);
                break;
            }
            '[' | '{' => {}
            _ => {}
        }
    }
    let open = open?;
    let args = &tail[open + 1..];
    let call = re!(r"(\w+)\s*$").captures(&tail[..open])?;
    let (name, start) = (call.get(1)?.as_str(), call.get(1)?.start());
    let chain = tail[..start].trim_end().strip_suffix('.');
    // `order_by("…`
    if let Some(m) = re!(r#"["']-?(\w*)$"#).captures(args)
        && args.matches(['"', '\'']).count() % 2 == 1
        && (matches!(name, "order_by" | "values" | "values_list" | "only" | "defer" | "select_related" | "prefetch_related" | "distinct") || matches!(name, "F" | "Count" | "Sum" | "Avg" | "Max" | "Min" | "OuterRef"))
    {
        // (An `F` in a query is about the query's model.)
        let about = chain.and_then(|c| f.model_of(c)).or_else(|| f.model_of(re!(r"\.(?:annotate|aggregate|filter|exclude|update|values)\s*\(").find_iter(&tail[..open]).last().map_or("", |m| &tail[..m.start()])));
        let mut list = lookups(f, about, &m[1], false);
        list.retain(|o| o.sign == 'f');
        let relations = matches!(name, "select_related" | "prefetch_related");
        let one = name == "select_related";
        list.retain(|o| !relations || (o.detail.contains('→') || o.detail.contains('←')) && !(one && (o.detail.contains("ManyToMany") || o.detail.contains('←'))));
        for o in &mut list {
            o.insert.clear();
        }
        return Some(Hints { list, typed: n(m[1].rsplit("__").next().unwrap_or("")), only: true });
    }
    // `filter(ti…`
    let token = re!(r"(?:^|[,(]|\*)\s*(\w*)$").captures(args)?;
    let word = token.get(1)?.as_str();
    if args[..token.get(1)?.start()].matches(['"', '\'']).count() % 2 == 1 || word.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let typed = n(word.rsplit("__").next().unwrap_or(""));
    if matches!(name, "filter" | "exclude" | "get" | "aget" | "get_or_create" | "update_or_create" | "create" | "acreate" | "update" | "aupdate" | "get_object_or_404" | "get_list_or_404" | "Q") {
        let first = args.split(',').next().unwrap_or("");
        let about = match name {
            "get_object_or_404" | "get_list_or_404" => {
                if !args.contains(',') {
                    let list = f.models.iter().filter(|m| m.path != Path::new("")).map(|m| Own { rank: 1, ..own(&m.name, &m.module, 'k') }).collect();
                    return Some(Hints { list, typed, only: false });
                }
                f.model_of(first)
            }
            "Q" => f.model_of(re!(r"\.(?:filter|exclude|get)\s*\(").find_iter(&tail[..open]).last().map_or("", |m| &tail[..m.start()])),
            // (`request.GET.get(`, `dict.get(`: not a query.)
            "get" | "update" => Some(chain.and_then(|c| f.model_of(c))?),
            _ => chain.and_then(|c| f.model_of(c)),
        };
        if name != "Q" && !name.ends_with("_404") && chain.is_none() {
            return None;
        }
        return Some(Hints { list: lookups(f, about, word, WRITES.contains(&name)), typed, only: false });
    }
    // `Article(ti…`
    if chain.is_none()
        && let Some(m) = f.model(name)
    {
        return Some(Hints { list: lookups(f, Some(m), word, true), typed, only: false });
    }
    None
}

/// What a server didn't know after a dot, by what it did name.
pub fn members(before: &str, known: &HashSet<&str>, f: &Facts) -> Vec<Own> {
    let Some(m) = re!(r"([\w.()\[\]\x22']*?)\.\w*$").captures(before.rsplit('\n').next().unwrap_or("")) else { return Vec::new() };
    let chain = m[1].to_string();
    let last = chain.rsplit('.').next().unwrap_or("");
    // An object of a model: the most of its fields are there.
    if known.contains("DoesNotExist") || known.contains("save_base") {
        let about = f.models.iter().filter(|m| m.fields.iter().filter(|x| !x.kind.ends_with("Manager")).all(|x| known.contains(x.name.as_str()))).max_by_key(|m| m.fields.len());
        return about.and_then(|m| f.back.get(&m.name)).into_iter().flatten().map(|b| own(&b.name, if b.one { format!("← {}", b.from) } else { format!("← {} {}", b.from, crate::t("(много)", "(many)")) }, 'f')).collect();
    }
    if known.iter().any(|k| !k.starts_with("__")) {
        return Vec::new();
    }
    if last == "request" {
        return REQUEST.iter().map(|(n, d)| own(*n, *d, 'f')).chain(REQUEST_CALLS.iter().map(|n| own(*n, "", 'm'))).collect();
    }
    if last == "GET" || last == "POST" {
        return ["get", "getlist", "items", "keys", "values", "dict", "urlencode"].iter().map(|n| own(*n, "QueryDict", 'm')).collect();
    }
    match f.backs().find(|b| b.name == last) {
        Some(b) if b.one => f.model(&b.from).map(|m| m.fields.iter().map(|x| own(&x.name, &x.kind, 'f')).collect()).unwrap_or_default(),
        Some(b) => MANAGER.iter().map(|n| own(*n, b.from.clone(), 'm')).collect(),
        None => Vec::new(),
    }
}

fn template(before: &str, after: &str, f: &Facts, name: Option<&str>) -> Option<Hints> {
    let n = |s: &str| s.chars().count();
    let open = before.rfind("{%").max(before.rfind("{{"))?;
    let tag = before[open..].starts_with("{%");
    let inner = &before[open + 2..];
    if inner.contains(if tag { "%}" } else { "}}" }) || inner.contains('\n') {
        return None;
    }
    let names = |v: &[Named], sign: char| v.iter().map(|x| own(&x.name, &x.detail, sign)).collect::<Vec<_>>();
    let rest = after.split('\n').next().unwrap_or("");
    let done = |list, typed| Some(Hints { list, typed, only: true });
    if tag {
        if let Some(m) = re!(r"^-?(\s*)(\w*)$").captures(inner) {
            // The tag's own signs, and its end, are added when they aren't there.
            let shut = rest.trim_start();
            let closed = shut.starts_with("%}");
            let tail = if shut.starts_with('}') { n(rest) - n(shut) + 1 } else { 0 };
            let lead = if m[1].is_empty() && m[2].is_empty() { " " } else { "" };
            let make = |name: &str, end: bool, args: bool, detail: &str, rank: u8| {
                let insert = if closed {
                    format!("{lead}{name}")
                } else {
                    let a = if args { " $1" } else { "" };
                    let e = if end { format!("$0{{% end{name} %\\}}") } else { "$0".into() };
                    format!("{lead}{name}{a} %\\}}{e}")
                };
                Own { insert, tail, rank, ..own(name, detail, 't') }
            };
            let mut list = Vec::new();
            // The innermost one still open is offered to be closed first.
            let mut stack: Vec<&str> = Vec::new();
            for t in re!(r"\{%-?\s*(\w+)").captures_iter(&before[..open]) {
                let t = t.get(1).unwrap().as_str();
                if let Some(e) = t.strip_prefix("end") {
                    if let Some(i) = stack.iter().rposition(|s| *s == e) {
                        stack.truncate(i);
                    }
                } else if TAGS.iter().any(|x| x.0 == t && x.1) {
                    stack.push(t);
                }
            }
            if let Some(t) = stack.last() {
                list.push(make(&format!("end{t}"), false, false, "", 0));
            }
            for (name, end) in TAGS {
                let args = !matches!(*name, "csrf_token" | "comment" | "spaceless" | "verbatim" | "else" | "empty" | "debug" | "lorem" | "blocktranslate");
                let own = match *name {
                    "elif" | "else" => stack.last() == Some(&"if"),
                    "empty" => stack.last() == Some(&"for"),
                    _ => true,
                };
                if own {
                    list.push(make(name, *end, args, "", if matches!(*name, "elif" | "else" | "empty") { 0 } else { 1 }));
                }
            }
            for x in &f.tags {
                list.push(make(&x.name, false, true, &x.detail, 1));
            }
            return done(list, n(&m[2]));
        }
        let word = re!(r"^-?\s*(\w+)").captures(inner).map_or("", |c| c.get(1).unwrap().as_str());
        if inner.matches(['"', '\'']).count() % 2 == 1 {
            let typed = re!(r#"["']([^"']*)$"#).captures(inner).map_or(0, |c| n(&c[1]));
            return match word {
                "url" => done(names(&f.urls, 'p'), typed),
                "include" | "extends" => done(names(&f.templates, 'p').into_iter().filter(|o| Some(o.label.as_str()) != name).collect(), typed),
                "static" => done(names(&f.statics, 'p'), typed),
                _ => done(Vec::new(), typed),
            };
        }
        if word == "load" {
            let own_libs: BTreeSet<&str> = f.tags.iter().chain(&f.filters).map(|x| x.detail.as_str()).collect();
            let typed = re!(r"(\w*)$").captures(inner).map_or(0, |c| n(&c[1]));
            return done(own_libs.iter().map(|l| own(*l, "templatetags", 'k')).chain(LIBS.iter().map(|l| Own { rank: 1, ..own(*l, "", 'k') })).collect(), typed);
        }
        if word == "block" || word == "comment" {
            return done(Vec::new(), 0);
        }
    }
    if let Some(m) = re!(r"\|(\w*)$").captures(inner) {
        return done(f.filters.iter().map(|x| own(&x.name, &x.detail, 'm')).chain(FILTERS.iter().map(|x| Own { rank: 1, ..own(*x, "", 'm') })).collect(), n(&m[1]));
    }
    let m = re!(r"(?:^|[\s=(|:-])((?:\w+\.)*)(\w*)$").captures(inner)?;
    let (path, typed) = (m[1].trim_end_matches('.').to_string(), n(&m[2]));
    if path.is_empty() {
        let mut list: Vec<Own> = Vec::new();
        for l in re!(r"\{%-?\s*for\s+([\w,\s]+?)\s+in\s").captures_iter(&before[..open]) {
            list.extend(l[1].split(',').map(|v| own(v.trim(), "for", 'v')));
        }
        list.reverse();
        if !list.is_empty() {
            list.push(own("forloop", "", 'v'));
        }
        list.extend(name.and_then(|n| f.given.get(n)).into_iter().flatten().map(|v| own(v, "view", 'v')));
        list.extend(["request", "user", "messages", "perms"].iter().map(|v| Own { rank: 1, ..own(*v, "", 'v') }));
        let mut seen = HashSet::new();
        list.retain(|o| seen.insert(o.label.clone()));
        return done(list, typed);
    }
    let last = path.rsplit('.').next().unwrap_or("");
    let list = match last {
        "forloop" => FORLOOP.iter().map(|x| own(*x, "", 'f')).collect(),
        "request" => REQUEST.iter().map(|(a, d)| own(*a, *d, 'f')).collect(),
        "form" => ["as_div", "as_p", "errors", "non_field_errors", "media", "is_multipart"].iter().map(|x| own(*x, "Form", 'f')).collect(),
        _ => {
            // `article.`, `articles.0.`, `article.author.`: by the name.
            let low = last.to_lowercase();
            let sure = f.models.iter().find(|m| m.name.to_lowercase() == low).or_else(|| f.models.iter().flat_map(|m| &m.fields).find(|x| x.name == low).and_then(|x| f.model(x.to.as_ref()?)));
            let mut list: Vec<Own> = Vec::new();
            for m in sure.map(|m| vec![m]).unwrap_or(f.models.iter().filter(|m| m.path != Path::new("")).collect()) {
                list.extend(m.fields.iter().filter(|x| x.name != "password").map(|x| own(&x.name, format!("{}.{}", m.name, x.kind), 'f')));
                list.extend(f.back.get(&m.name).into_iter().flatten().map(|b| own(&b.name, format!("{} ← {}", m.name, b.from), 'f')));
                list.push(Own { rank: 1, ..own("pk", m.name.clone(), 'f') });
            }
            if sure.is_none_or(|m| m.name == "User") {
                list.push(Own { rank: 1, ..own("is_authenticated", "User", 'f') });
            }
            let mut seen = HashSet::new();
            list.retain(|o| seen.insert(o.label.clone()));
            list
        }
    };
    done(list, typed)
}

/// What can be told at the caret without asking anyone.
/// `name`: of the template, as views call it.
pub fn hints(lang: Lang, before: &str, after: &str, f: &Facts, name: Option<&str>) -> Option<Hints> {
    match lang {
        Lang::Python => python(before, f),
        Lang::Plain | Lang::Json => None,
        _ => template(before, after, f, name),
    }
}

/// Where the thing named at the place is.
pub fn place(lang: Lang, line: &str, col: usize, f: &Facts) -> Vec<(PathBuf, usize)> {
    let at = |v: &[Named], n: &str| v.iter().filter(|x| x.name == n).map(|x| (x.path.clone(), x.line)).collect::<Vec<_>>();
    let byte = line.char_indices().nth(col).map_or(line.len(), |x| x.0);
    if let Some(q) = re!(r#""([^"]*)"|'([^']*)'"#).captures_iter(line).find(|m| (m.get(0).unwrap().start()..=m.get(0).unwrap().end()).contains(&byte)) {
        let n = q.get(1).or(q.get(2)).unwrap().as_str();
        let lead = &line[..q.get(0).unwrap().start()];
        let v = if re!(r"(?:%\s*url\s*|\b(?:reverse|reverse_lazy|redirect|resolve_url)\(\s*)$").is_match(lead) {
            at(&f.urls, n)
        } else if re!(r"%\s*static\s*$").is_match(lead) {
            at(&f.statics, n)
        } else {
            at(&f.templates, n)
        };
        if !v.is_empty() || lang == Lang::Python {
            return v;
        }
    }
    let s = line[..byte].rfind(|c: char| !c.is_alphanumeric() && c != '_').map_or(0, |i| i + line[i..].chars().next().unwrap().len_utf8());
    let word: String = line[s..].chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    if word.is_empty() {
        return Vec::new();
    }
    let backs = f.backs().filter(|b| b.name == word).map(|b| (b.path.clone(), b.line));
    if lang == Lang::Python {
        return backs.collect();
    }
    if !line[..byte].contains("{%") && !line[..byte].contains("{{") {
        return Vec::new();
    }
    let v: Vec<_> = at(&f.tags, &word).into_iter().chain(at(&f.filters, &word)).collect();
    if !v.is_empty() {
        return v;
    }
    let fields = f.models.iter().filter(|m| m.path != Path::new("")).flat_map(|m| m.fields.iter().filter(|x| x.name == word).map(|x| (m.path.clone(), x.line)));
    backs.chain(fields).collect()
}

/// A template as plain HTML: what's Django's in it is blank, every other
/// sign stays where it was.
pub fn blank(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for m in re!(r"(?s)\{%.*?%\}|\{\{.*?\}\}|\{#.*?#\}").find_iter(text) {
        out += &text[at..m.start()];
        // (As wide in any count: two spaces for a letter of two bytes would
        // move what follows.)
        out.extend(m.as_str().chars().map(|c| if c == '\n' || !c.is_ascii() { c } else { ' ' }));
        at = m.end();
    }
    out + &text[at..]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> (PathBuf, Facts) {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!("verstak-scan-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        for (p, s) in [
            ("manage.py", ""),
            ("main/models.py", "from django.db import models\n\n\nclass Base(models.Model):\n    created = models.DateTimeField()\n\n    class Meta:\n        abstract = True\n\n\nclass Author(Base):\n    name = models.CharField(max_length=9)\n\n\nclass Kinds(models.TextChoices):\n    A = \"a\"\n\n\nclass Article(Base):\n    title = models.CharField(\n        max_length=200,\n    )\n    author = models.ForeignKey(Author, on_delete=models.CASCADE, related_name=\"articles\")\n    tags = models.ManyToManyField(\"main.Tag\", blank=True)\n    owner = models.OneToOneField(settings.AUTH_USER_MODEL, on_delete=models.CASCADE)\n\n    def __str__(self):\n        return self.title\n\n\nclass Tag(models.Model):\n    word = models.SlugField()\n"),
            ("main/urls.py", "app_name = \"main\"\nurlpatterns = [\n    path(\"\", views.home, name=\"home\"),\n    path(\"a/<int:pk>/\", views.show, name=\"show\"),\n]\n"),
            ("main/views.py", "def home(request):\n    return render(request, \"main/home.html\", {\"articles\": x(), \"n\": {\"z\": 1}})\n\n\nclass L(ListView):\n    model = Tag\n    template_name = \"main/tags.html\"\n"),
            ("main/templates/main/home.html", ""),
            ("templates/base.html", ""),
            ("static/css/site.css", ""),
            ("main/templatetags/shop.py", "@register.filter\ndef money(x):\n    pass\n\n\n@register.simple_tag(name=\"cart\")\ndef c():\n    pass\n"),
            (".venv/lib/x/models.py", "class No(models.Model):\n    a = models.CharField()\n"),
        ] {
            let p = d.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, s).unwrap();
        }
        let f = Facts::read(&d);
        (d, f)
    }

    fn labels(h: &Option<Hints>) -> Vec<&str> {
        let mut v: Vec<&Own> = h.as_ref().map(|h| h.list.iter().collect()).unwrap_or_default();
        v.sort_by_key(|o| o.rank);
        v.iter().map(|o| o.label.as_str()).collect()
    }

    #[test]
    fn reads_a_project() {
        let (d, f) = facts();
        assert_eq!(f.models.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["Article", "Author", "Base", "Tag", "User"]);
        let a = f.model("Article").unwrap();
        assert_eq!(a.fields.iter().map(|x| (x.name.as_str(), x.to.as_deref())).collect::<Vec<_>>(), [("title", None), ("author", Some("Author")), ("tags", Some("Tag")), ("owner", Some("User")), ("created", None)]);
        assert_eq!((a.module.as_str(), a.line, a.fields[1].line), ("main.models", 18, 22));
        assert_eq!((f.back["Author"][0].name.as_str(), f.back["Tag"][0].name.as_str(), f.back["User"][0].name.as_str()), ("articles", "article_set", "article"));
        assert_eq!(f.urls.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), ["main:home", "main:show"]);
        assert_eq!(f.templates.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), ["base.html", "main/home.html"]);
        assert_eq!((f.statics[0].name.as_str(), f.filters[0].name.as_str(), f.tags[0].name.as_str()), ("css/site.css", "money", "cart"));
        assert_eq!(f.given["main/home.html"].iter().cloned().collect::<Vec<_>>().join(" "), "articles n z");
        assert!(f.given["main/tags.html"].contains("tag_list"));
        assert_eq!(f.imports(), ["from django.contrib.auth.models import User", "from main.models import Article, Author, Tag"]);
        assert!(f.made("articles", "") && f.made("get_kind_display", "") && !f.made("titl", "titl = 1"));
        assert!(f.made("total", "x.annotate(total=Count('a'))"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn python_hints() {
        let (d, f) = facts();
        let h = |s: &str| hints(Lang::Python, s, "", &f, None);
        assert_eq!(labels(&h("Article.objects.filter("))[..5], ["title", "author", "tags", "owner", "created"]);
        assert_eq!(labels(&h("x = Article.objects.exclude(a=f(1)).filter(\n    title=1, author__"))[..2], ["name", "created"]);
        assert!(labels(&h("Article.objects.filter(title__ico")).contains(&"icontains"));
        assert_eq!(h("Article.objects.filter(title__ico").unwrap().typed, 3);
        assert!(labels(&h("Author.objects.filter(")).contains(&"articles"), "from the other end");
        assert_eq!(labels(&h("a.author.articles.filter("))[0], "title");
        assert!(!labels(&h("Author.objects.create(")).contains(&"pk"));
        assert_eq!(labels(&h("Tag("))[..], ["word"]);
        assert!(h("request.GET.get(").is_none() && h("print(").is_none() && h("Article.objects.filter(title=\"a").is_none());
        assert_eq!(labels(&h("Article.objects.order_by(\"-")).len(), 7);
        assert_eq!(labels(&h("Article.objects.select_related('")), ["author", "owner"]);
        assert_eq!(labels(&h("return redirect('ma")), ["main:home", "main:show"]);
        assert_eq!(labels(&h("render(request, \"")), ["base.html", "main/home.html"]);
        assert!(labels(&h("get_object_or_404(Tag, ")).contains(&"word"));
        let known = HashSet::from(["DoesNotExist", "name", "created", "pk"]);
        assert_eq!(members("print(a.author.", &known, &f)[0].label, "articles");
        assert_eq!(members("a.author.articles.", &HashSet::from(["__class__"]), &f)[0].label, "all");
        assert_eq!(members("if request.", &HashSet::from(["__class__"]), &f)[0].label, "GET");
        assert!(members("x.", &HashSet::from(["upper"]), &f).is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn template_hints() {
        let (d, f) = facts();
        let h = |a: &str, z: &str| hints(Lang::Html, a, z, &f, Some("main/home.html"));
        assert!(h("<p>", "").is_none() && h("{% if x %}", "").is_none());
        // Closed with what's missing only.
        let find = |h: Option<Hints>, l: &str| h.unwrap().list.into_iter().find(|o| o.label == l).unwrap();
        assert_eq!(crate::lsp::snippet(&find(h("{% i", "}"), "if").insert), ("if  %}{% endif %}".into(), 3..3));
        assert_eq!(find(h("{% i", "}"), "if").tail, 1);
        assert_eq!(find(h("{%", " %}"), "if").insert, " if");
        assert_eq!(labels(&h("{% for a in b %}{% if a %}{% endif %}{% ", ""))[..2], ["endfor", "empty"]);
        assert_eq!(labels(&h("{% url '", "' %}")), ["main:home", "main:show"]);
        assert_eq!(labels(&h("{% extends \"", "")), ["base.html"]);
        assert_eq!(labels(&h("{% static \"css/", "")), ["css/site.css"]);
        assert_eq!(labels(&h("{% load ", ""))[..2], ["shop", "static"]);
        assert_eq!(labels(&h("{{ a.title|", ""))[0], "money");
        assert_eq!(labels(&h("{% for a in articles %}{{ ", ""))[..3], ["a", "forloop", "articles"]);
        assert_eq!(labels(&h("{{ article.", ""))[0], "title");
        assert_eq!(labels(&h("{{ x.author.", ""))[..3], ["name", "created", "articles"]);
        assert_eq!(place(Lang::Html, "{% url 'main:show' 1 %}", 10, &f)[0].1, 3);
        assert_eq!(place(Lang::Python, "render(request, 'main/home.html')", 20, &f).len(), 1);
        assert_eq!(place(Lang::Html, "{{ article.title }}", 14, &f), [(d.join("main/models.py"), 19)]);
        assert_eq!(blank("<a {% x 'ы' %}>{{ b\n }}"), "<a       ы    >    \n   ");
        std::fs::remove_dir_all(d).unwrap();
    }
}
