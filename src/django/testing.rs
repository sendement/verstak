//! The project's tests: found in the text, run by the project's own Python
//! (testing.py), what became of each.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use tree_sitter::Node;

use crate::proc::Step;

const SCRIPT: &str = include_str!("testing.py");
const MARK: &str = "@@verstak@@";

/// A test, or what has them: its file (from manage.py's folder, with `/`),
/// classes, the test itself.
pub type At = Vec<String>;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Kind {
    #[default]
    Django,
    Pytest,
}

impl Kind {
    pub fn name(self) -> &'static str {
        ["Django", "pytest"][self as usize]
    }
}

/// pytest, where it's installed and set up; `manage.py test` otherwise.
pub fn kind(dir: &Path, python: &Path) -> Kind {
    let Some(venv) = python.parent().and_then(Path::parent) else { return Kind::Django };
    let mut libs = vec![venv.join("Lib")];
    libs.extend(std::fs::read_dir(venv.join("lib")).into_iter().flatten().flatten().map(|e| e.path()));
    let there = libs.iter().any(|l| l.join("site-packages/pytest").is_dir());
    let set = |f: &str, w: &str| std::fs::read_to_string(dir.join(f)).is_ok_and(|s| s.contains(w));
    if there && (dir.join("pytest.ini").is_file() || dir.join(".pytest.ini").is_file() || set("pyproject.toml", "[tool.pytest") || set("tox.ini", "[pytest]") || set("setup.cfg", "[tool:pytest]")) { Kind::Pytest } else { Kind::Django }
}

/// Whether it's a file where tests are looked for.
pub fn is_file(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".py")).is_some_and(|n| n.starts_with("test") || n.ends_with("_test"))
}

/// A class or a test in a text.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// Without the file.
    pub at: At,
    /// Its `def` or `class`, up to its last line.
    pub lines: Range<usize>,
    pub test: bool,
    /// A class with tests of its own; others may have them from a base.
    pub sure: bool,
}

/// `root`: the parsed text.
pub fn find(text: &str, root: Node, kind: Kind) -> Vec<Found> {
    let mut out = Vec::new();
    look(text, root, kind, None, &mut out);
    out
}

/// `of`: the class it's all in.
fn look(text: &str, within: Node, kind: Kind, of: Option<usize>, out: &mut Vec<Found>) {
    let mut cur = within.walk();
    for n in within.children(&mut cur) {
        let class = match n.kind() {
            "class_definition" => true,
            "function_definition" => false,
            // (Also what isn't whole yet, being typed.)
            "decorated_definition" | "block" | "if_statement" | "else_clause" | "elif_clause" | "try_statement" | "except_clause" | "with_statement" | "ERROR" => {
                look(text, n, kind, of, out);
                continue;
            }
            _ => continue,
        };
        let part = |f: &str| n.child_by_field_name(f).and_then(|x| text.get(x.byte_range())).unwrap_or("");
        let name = part("name");
        let bases = part("superclasses").trim_matches(['(', ')']).trim();
        let ok = match (kind, class) {
            (Kind::Django, true) => of.is_none() && !bases.is_empty() && bases != "object",
            (Kind::Pytest, true) => name.starts_with("Test") || bases.contains("Test"),
            (Kind::Django, false) => of.is_some() && name.starts_with("test"),
            (Kind::Pytest, false) => name.starts_with("test"),
        };
        if !ok {
            continue;
        }
        if !class && let Some(i) = of {
            out[i].sure = true;
        }
        let mut at = of.map(|i| out[i].at.clone()).unwrap_or_default();
        at.push(name.into());
        let (a, z) = (n.start_position().row, n.end_position());
        out.push(Found { at, lines: a..z.row + usize::from(z.column > 0), test: !class, sure: !class });
        if class && let Some(b) = n.child_by_field_name("body") {
            let i = out.len() - 1;
            look(text, b, kind, Some(i), out);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum St {
    Skip,
    Ok,
    Wait,
    Run,
    Fail,
    Error,
}

impl St {
    pub fn bad(self) -> bool {
        self >= St::Fail
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub st: St,
    pub time: Option<f32>,
    /// What's wrong, in a line.
    pub said: String,
    /// …and in full.
    pub text: String,
    /// What the test has printed.
    pub out: String,
    /// Where: the project's files only, the deepest last; with the line as
    /// it was then.
    pub places: Vec<(String, usize, String)>,
}

impl Outcome {
    fn new(st: St) -> Self {
        Outcome { st, time: None, said: String::new(), text: String::new(), out: String::new(), places: Vec::new() }
    }
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Known {
    pub at: At,
    /// What the runner calls it.
    pub run: String,
    pub line: usize,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct News {
    e: String,
    at: At,
    tests: Vec<Known>,
    error: bool,
    message: String,
    text: String,
    places: Vec<(String, usize)>,
    out: String,
    time: Option<f32>,
}

/// Whether `a` is `of`, or in it (`test_x[1]` is in `test_x`).
pub fn under(a: &[String], of: &[String]) -> bool {
    let Some((last, first)) = of.split_last() else { return true };
    a.len() >= of.len() && a.starts_with(first) && (a[first.len()] == *last || a[first.len()].strip_prefix(last.as_str()).is_some_and(|r| r.starts_with('[')))
}

/// All that's known of the tests.
#[derive(Default)]
pub struct Suite {
    pub known: Vec<Known>,
    pub results: BTreeMap<At, Outcome>,
    /// What the run has said besides the news.
    pub log: Vec<String>,
    /// Tests of this run; None until they're known.
    pub planned: Option<usize>,
    now: Option<At>,
    /// Text without its line's end yet.
    part: String,
    scope: Vec<At>,
}

const KEEP: usize = 20_000;

impl Suite {
    pub fn begin(&mut self, scope: Vec<At>) {
        // (What it's in is judged anew too: its file may be imported now.)
        self.results.retain(|a, _| !scope.is_empty() && !scope.iter().any(|s| under(a, s) || s.starts_with(a)));
        self.log.clear();
        (self.planned, self.now, self.part, self.scope) = (None, None, String::new(), scope);
    }

    fn say(&mut self, s: &str) {
        self.log.push(std::mem::take(&mut self.part) + s);
        if self.log.len() > KEEP {
            self.log.drain(..KEEP / 4);
        }
    }

    /// A line of the run's output; `dir`: manage.py's.
    pub fn line(&mut self, dir: &Path, kind: Kind, l: &str) {
        let (text, news) = match l.split_once(MARK) {
            Some((t, n)) => (t, serde_json::from_str::<News>(n).ok()),
            None => (l, None),
        };
        // (pytest keeps what a test prints by itself.)
        if kind == Kind::Django
            && let Some(o) = self.now.as_ref().and_then(|a| self.results.get_mut(a))
            && !(text.is_empty() && news.is_some())
        {
            o.out += text;
            if news.is_none() {
                o.out.push('\n');
            }
        }
        let Some(n) = news else {
            self.say(text);
            return;
        };
        self.part += text;
        match n.e.as_str() {
            "plan" => {
                self.known.retain(|k| !self.scope.is_empty() && !self.scope.iter().any(|s| under(&k.at, s)));
                for k in &n.tests {
                    self.results.entry(k.at.clone()).or_insert(Outcome::new(St::Wait));
                }
                self.planned = Some(self.planned.unwrap_or(0) + n.tests.len());
                self.known.extend(n.tests);
                self.known.sort_by(|a, b| (&a.at[0], a.line).cmp(&(&b.at[0], b.line)));
                self.known.dedup_by(|a, b| a.at == b.at);
            }
            "start" => {
                self.results.insert(n.at.clone(), Outcome::new(St::Run));
                self.now = Some(n.at);
            }
            "stop" => {
                if let Some(o) = self.results.get_mut(&n.at) {
                    o.time = n.time.or(o.time);
                }
                self.now = None;
                if kind == Kind::Django && !self.part.is_empty() {
                    self.say("");
                }
            }
            e @ ("ok" | "skip" | "fail") => {
                let o = self.results.entry(n.at).or_insert(Outcome::new(St::Run));
                let st = match e {
                    "ok" => St::Ok,
                    "skip" => St::Skip,
                    _ if n.error => St::Error,
                    _ => St::Fail,
                };
                o.time = n.time.or(o.time);
                if !st.bad() {
                    // (Parts of it may have failed.)
                    if !o.st.bad() {
                        (o.st, o.said) = (st, n.message);
                    }
                    return;
                }
                let first = !o.st.bad();
                o.st = if first { st } else { o.st.max(st) };
                if first {
                    o.said = n.message;
                } else {
                    o.said += &format!("; {}", n.message);
                    o.text += "\n\n";
                }
                o.text += n.text.trim_end();
                if !n.out.is_empty() {
                    o.out = n.out;
                }
                for (f, l) in n.places {
                    let was = std::fs::read_to_string(dir.join(&f)).ok().and_then(|s| Some(s.lines().nth(l.checked_sub(1)?)?.trim().to_string())).unwrap_or_default();
                    o.places.push((f, l, was));
                }
            }
            _ => {}
        }
    }

    pub fn end(&mut self) {
        if !self.part.is_empty() {
            self.say("");
        }
        self.now = None;
        self.results.retain(|_, o| !matches!(o.st, St::Wait | St::Run));
    }

    /// (gone well, skipped, bad, still to go)
    pub fn count(&self) -> (usize, usize, usize, usize) {
        self.results.values().fold((0, 0, 0, 0), |(o, s, b, w), r| match r.st {
            St::Ok => (o + 1, s, b, w),
            St::Skip => (o, s + 1, b, w),
            St::Fail | St::Error => (o, s, b + 1, w),
            St::Wait | St::Run => (o, s, b, w + 1),
        })
    }

    /// Of a test, or of all that's in a file or a class; the worst of them.
    pub fn state(&self, at: &[String]) -> Option<St> {
        self.results.range(at.to_vec()..).take_while(|(a, _)| a.starts_with(&at[..at.len() - 1]) && a[at.len() - 1].starts_with(at[at.len() - 1].as_str())).filter(|(a, _)| under(a, at)).map(|(_, o)| o.st).max()
    }

    pub fn failed(&self) -> Vec<At> {
        self.results.iter().filter(|(_, o)| o.st.bad()).map(|(a, _)| a.clone()).collect()
    }

    /// What the runner is to be told to run it.
    fn label(&self, kind: Kind, at: &[String]) -> String {
        if kind == Kind::Pytest {
            return at.join("::");
        }
        if let Some(k) = self.known.iter().find(|k| k.at.starts_with(at)) {
            let v: Vec<&str> = k.run.split('.').collect();
            return v[..v.len().saturating_sub(k.at.len() - at.len())].join(".");
        }
        let f = at[0].strip_suffix(".py").unwrap_or(&at[0]);
        let f = f.strip_suffix("/__init__").unwrap_or(f).replace('/', ".");
        std::iter::once(f.as_str()).chain(at[1..].iter().map(String::as_str)).collect::<Vec<_>>().join(".")
    }

    /// The labels of all that's to be run: whole files instead of their
    /// tests when there are too many for a command's line.
    pub fn labels(&self, kind: Kind, scope: &[At]) -> Vec<String> {
        let mut v = scope.to_vec();
        loop {
            let l: Vec<String> = v.iter().map(|a| self.label(kind, a)).collect();
            if l.iter().map(|s| s.len() + 3).sum::<usize>() < 12_000 {
                return l;
            }
            let long = v.iter().map(Vec::len).max().unwrap_or(0);
            if long < 2 {
                return Vec::new();
            }
            for a in &mut v {
                a.truncate(long - 1);
            }
            v.dedup();
        }
    }
}

/// The line that would do the same by hand.
pub fn by_hand(kind: Kind, args: &[String]) -> String {
    let what = match kind {
        Kind::Django => "python manage.py test",
        Kind::Pytest => "pytest",
    };
    std::iter::once(what).chain(args.iter().map(String::as_str)).collect::<Vec<_>>().join(" ")
}

pub fn step(kind: Kind, list: bool, dir: &Path, python: &Path, args: &[String]) -> Step {
    let mut a = vec!["-c", SCRIPT, if kind == Kind::Pytest { "pytest" } else { "django" }, if list { "list" } else { "run" }];
    a.extend(args.iter().map(String::as_str));
    Step::run("tests", dir, PathBuf::from(python), &a)
}

/// For the debugger: not in several processes at once.
pub fn one_by_one(args: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut v = args.into_iter().peekable();
    while let Some(a) = v.next() {
        if a == "--parallel" || a == "-n" || a == "--numprocesses" {
            v.next_if(|x| x == "auto" || x == "logical" || x.parse::<usize>().is_ok());
        } else if !["--parallel=", "--numprocesses=", "-n="].iter().any(|p| a.starts_with(p)) && !a.strip_prefix("-n").is_some_and(|n| n == "auto" || n.parse::<usize>().is_ok()) {
            out.push(a);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> At {
        s.split(' ').map(String::from).collect()
    }

    const TEXT: &str = "from django.test import TestCase\n\n\nclass Mixin:\n    def test_no(self):\n        pass\n\n\nclass PagesTest(Mixin, TestCase):\n    \"\"\"\n    def test_quoted(self): ...\n    \"\"\"\n\n    @tag(\n        \"slow\",\n    )\n    def test_home(self):\n        def test_inner():\n            pass\n        x = [\n    1,\n        ]\n        self.assertEqual(1, 1)\n\n    # a note\n    async def test_two(\n        self,\n    ):\n        pass\n\n    def helper(self):\n        pass\n\n\nclass Same(PagesTest):\n    pass\n\n\ndef test_alone(db):\n    assert db\n";

    fn found(kind: Kind) -> Vec<(String, usize, usize, bool)> {
        let s = crate::syntax::Syntax::new(crate::syntax::Lang::Python, &ropey::Rope::from_str(TEXT));
        find(TEXT, s.root().unwrap(), kind).into_iter().map(|f| (f.at.join(" "), f.lines.start + 1, f.lines.end, f.sure)).collect()
    }

    #[test]
    fn debugged_one_by_one() {
        let v = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert_eq!(one_by_one(v("--parallel 4 --tag x -nauto -n 2 --parallel a.B -x")), v("--tag x a.B -x"));
    }

    #[test]
    fn found_in_a_text() {
        let own = |s: &str, a, z, k| (s.to_string(), a, z, k);
        let d = found(Kind::Django);
        assert_eq!(d, [own("PagesTest", 9, 32, true), own("PagesTest test_home", 17, 23, true), own("PagesTest test_two", 26, 29, true), own("Same", 35, 36, false)]);
        let p = found(Kind::Pytest);
        assert_eq!(p.last().unwrap(), &own("test_alone", 39, 40, true));
        assert_eq!(p.len(), 5);
        assert!(is_file(Path::new("a/tests.py")) && is_file(Path::new("a_test.py")) && !is_file(Path::new("testing.txt")) && !is_file(Path::new("views.py")));
    }

    #[test]
    fn news_make_results() {
        let d = std::env::temp_dir();
        let mut s = Suite::default();
        s.begin(vec![]);
        let k = Kind::Django;
        s.line(&d, k, "Creating…");
        s.line(&d, k, &format!(r#"{MARK}{{"e":"plan","tests":[{{"at":["shop/tests.py","A","test_b"],"run":"shop.tests.A.test_b","line":9}},{{"at":["shop/tests.py","A","test_a"],"run":"shop.tests.A.test_a","line":5}},{{"at":["shop/tests.py","AB","test_c"],"run":"shop.tests.AB.test_c","line":15}}]}}"#));
        assert_eq!((s.planned, s.count()), (Some(3), (0, 0, 0, 3)));
        assert_eq!(s.known[0].at, at("shop/tests.py A test_a"));
        for l in [r#"{"e":"start","at":["shop/tests.py","A","test_a"]}"#, "printed", r#"half{"e":"ok","at":["shop/tests.py","A","test_a"]}"#, r#"{"e":"stop","at":["shop/tests.py","A","test_a"],"time":0.5}"#] {
            s.line(&d, k, &l.replacen("{\"e\"", &format!("{MARK}{{\"e\""), 1));
        }
        let o = &s.results[&at("shop/tests.py A test_a")];
        assert_eq!((o.st, o.time, o.out.as_str()), (St::Ok, Some(0.5), "printed\nhalf"));
        assert_eq!(s.log, ["Creating…", "printed", "half"]);
        // Parts that fail; a success after them changes nothing.
        for l in [r#"{"e":"start","at":["shop/tests.py","A","test_b"]}"#, r#"{"e":"fail","at":["shop/tests.py","A","test_b"],"message":"one","text":"1"}"#, r#"{"e":"fail","at":["shop/tests.py","A","test_b"],"message":"two","text":"2","error":true}"#, r#"{"e":"ok","at":["shop/tests.py","A","test_b"]}"#] {
            s.line(&d, k, &format!("{MARK}{l}"));
        }
        let o = &s.results[&at("shop/tests.py A test_b")];
        assert_eq!((o.st, o.said.as_str(), o.text.as_str()), (St::Error, "one; two", "1\n\n2"));
        assert_eq!(s.state(&at("shop/tests.py")), Some(St::Error));
        assert_eq!(s.state(&at("shop/tests.py AB")), Some(St::Wait));
        s.end();
        assert_eq!((s.count(), s.state(&at("shop/tests.py AB"))), ((1, 0, 1, 0), None));
        assert_eq!(s.failed(), [at("shop/tests.py A test_b")]);
        // Again, one of them: the others stay.
        s.begin(vec![at("shop/tests.py A test_b")]);
        assert_eq!(s.count(), (1, 0, 0, 0));
        s.line(&d, k, &format!(r#"{MARK}{{"e":"plan","tests":[{{"at":["shop/tests.py","A","test_b"],"run":"shop.tests.A.test_b","line":9}}]}}"#));
        assert_eq!(s.known.len(), 3);
    }

    #[test]
    fn labels_for_the_runner() {
        let mut s = Suite::default();
        assert_eq!(s.labels(Kind::Django, &[at("shop/tests/__init__.py"), at("shop/tests/test_a.py A test_b")]), ["shop.tests", "shop.tests.test_a.A.test_b"]);
        assert_eq!(s.labels(Kind::Pytest, &[at("shop/tests.py test_b")]), ["shop/tests.py::test_b"]);
        s.known.push(Known { at: at("src/shop/tests.py A test_b"), run: "shop.tests.A.test_b".into(), line: 1 });
        assert_eq!(s.labels(Kind::Django, &[at("src/shop/tests.py"), at("src/shop/tests.py A")]), ["shop.tests", "shop.tests.A"]);
        let many: Vec<At> = (0..2000).map(|i| at(&format!("shop/tests.py A test_{i}"))).collect();
        assert_eq!(s.labels(Kind::Django, &many), ["shop.tests.A"]);
        assert!(under(&at("f test_x[1]"), &at("f test_x")) && !under(&at("f test_xy"), &at("f test_x")) && under(&at("f A b"), &[]));
        assert!(step(Kind::Django, false, Path::new("/"), Path::new("python"), &[]).title == "tests" && SCRIPT.len() < 16_000);
    }
}
