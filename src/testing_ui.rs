//! The project's tests in the window: the panel, the signs by the text, what
//! has failed said where it failed.

use super::*;
use crate::django::testing::{self, At, Found, Kind, Outcome, St, Suite, under};
use crate::icons::Ic;
use crate::proc::Job;
use crate::view::Sign;

/// With more tests than that files are shown closed.
const FEW: usize = 80;
const ROW: f32 = 22.0;

/// The tests of a text, for one state of it.
#[derive(Default)]
pub struct Here {
    rev: u64,
    kind: Kind,
    found: Vec<Found>,
}

struct Row {
    at: At,
    name: String,
    deep: usize,
    test: bool,
    open: bool,
    /// There's something to unfold.
    full: bool,
}

#[derive(Default)]
pub struct Tests {
    pub suite: Suite,
    pub kind: Kind,
    run: Option<Job>,
    stopped: bool,
    from: Option<Instant>,
    took: Duration,
    list: Option<(Job, Suite)>,
    /// What's known is of the files as they are.
    listed: bool,
    /// They couldn't be run (or found) at all: why, in a line.
    pub wrong: Option<String>,
    last: Option<Vec<At>>,
    /// Whose words are shown below; None: the run's.
    shown: Option<At>,
    watch: bool,
    again: bool,
    /// Options for the runner.
    pub args: String,
    /// Opened and closed by hand.
    open: HashMap<At, bool>,
    only_bad: bool,
    rows: Option<Vec<Row>>,
}

impl Tests {
    pub fn running(&self) -> bool {
        self.run.is_some()
    }
    /// The words shown below, by lines.
    pub fn words(&self) -> (Option<&At>, Vec<String>) {
        let Some((a, o)) = self.shown.as_ref().and_then(|a| Some((a, self.suite.results.get(a)?))) else { return (None, Vec::new()) };
        let mut v: Vec<String> = o.text.lines().map(|l| l.replace('\t', "    ")).collect();
        if v.is_empty() && !o.said.is_empty() {
            v.push(o.said.clone());
        }
        if !o.out.trim().is_empty() {
            if !v.is_empty() {
                v.push(String::new());
            }
            v.push(t("Напечатано тестом:", "Printed by the test:").into());
            v.extend(o.out.trim_end().lines().map(crate::proc::plain));
        }
        (Some(a), v)
    }
    pub fn halt(&mut self) {
        if let Some(j) = &self.run {
            self.stopped = true;
            j.stop();
        }
    }
    pub fn show_all(&mut self) {
        self.shown = None;
    }
    #[cfg(test)]
    pub fn stale_for_test(&mut self) {
        self.rows = None;
    }
    #[cfg(test)]
    pub fn settled(&self) -> bool {
        self.run.is_none() && self.list.is_none() && self.listed && !self.again
    }
}

/// The file as the tests are named by it.
fn inside(dir: &Path, p: &Path) -> Option<String> {
    let v: Vec<_> = p.strip_prefix(dir).ok()?.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    (!v.is_empty()).then(|| v.join("/"))
}

fn time(s: f32) -> String {
    if s < 1.0 { format!("{:.0} {}", s * 1000.0, t("мс", "ms")) } else { format!("{s:.1} {}", t("с", "s")) }
}

/// The line that was `line`th and said `was`, wherever it is now.
fn settle(b: &Buffer, line: usize, was: &str) -> Option<usize> {
    let is = |l: usize| l < b.lines() && b.slice(b.line_start(l)..b.line_end(l)).trim() == was;
    (0..400).flat_map(|k| [line.checked_sub(k), Some(line + k)]).flatten().find(|l| is(*l))
}

impl App {
    /// Each frame: what has come, what to do next.
    pub(super) fn tests_news(&mut self, ctx: &egui::Context) {
        let Some(dir) = self.ide.project.manage.clone() else { return };
        let g = &mut self.tests;
        let kind = g.kind;
        if let Some(j) = &mut g.run {
            let ended = j.poll();
            if !j.lines.is_empty() {
                g.rows = None;
            }
            for l in j.lines.drain(..) {
                // (The script passed whole.)
                if !(l.starts_with("$ ") && l.contains("tests for the IDE")) {
                    g.suite.line(&dir, kind, &l);
                }
            }
            if ended {
                let ok = j.done == Some(true);
                g.suite.end();
                (g.run, g.rows) = (None, None);
                g.took = g.from.map(|f| f.elapsed()).unwrap_or_default();
                if !ok && !g.stopped && g.suite.count().2 == 0 {
                    g.wrong = Some(last_words(&g.suite.log));
                }
            }
        }
        if let Some((j, s)) = &mut g.list {
            let ended = j.poll();
            for l in j.lines.drain(..) {
                s.line(&dir, kind, &l);
            }
            if ended {
                let (_, mut s) = g.list.take().unwrap();
                g.rows = None;
                if s.planned.is_some() {
                    g.suite.known = std::mem::take(&mut s.known);
                    // Of the tests that are gone nothing is kept; a file that
                    // can't be imported is known by now.
                    let known: HashSet<&At> = g.suite.known.iter().map(|k| &k.at).collect();
                    g.suite.results.retain(|a, _| known.contains(a));
                    g.suite.results.extend(s.results.into_iter().filter(|(_, o)| o.st.bad()));
                    g.wrong = None;
                } else {
                    g.wrong = Some(last_words(&s.log));
                    g.suite.log = s.log;
                    g.shown = None;
                }
            }
        }
        let idle = g.run.is_none() && g.list.is_none();
        if idle && std::mem::take(&mut g.again) {
            let last = g.last.clone().unwrap_or_default();
            self.test_run(last, ctx);
        } else if idle && !g.listed && self.side == Some(Side::Tests) {
            g.listed = true;
            if let Some(py) = self.ide.project.python.clone() {
                g.kind = testing::kind(&dir, &py);
                let steps = vec![testing::step(g.kind, true, &dir, &py, &[])];
                let mut s = Suite::default();
                s.begin(Vec::new());
                g.list = Some((Job::start("tests", steps, ctx), s));
            }
        }
        self.tests_here(&dir);
    }

    /// The tests of the open text, looked for again when it's changed.
    fn tests_here(&mut self, dir: &Path) {
        let kind = self.tests.kind;
        let Some(d) = self.docs.get_mut(self.active).filter(|d| d.nb.is_none() && d.cmp.is_none()) else { return };
        if !d.path.as_ref().is_some_and(|p| testing::is_file(p) && p.starts_with(dir)) {
            d.tests = Here::default();
        } else if d.tests.rev != d.b.rev || d.tests.kind != kind {
            let text = d.b.rope.to_string();
            d.tests = Here { rev: d.b.rev, kind, found: d.s.root().map(|r| testing::find(&text, r, kind)).unwrap_or_default() };
        }
    }

    /// The open file of tests: its name for them.
    fn tests_file(&self) -> Option<String> {
        let p = self.docs.get(self.active).filter(|d| d.nb.is_none() && d.cmp.is_none())?.path.as_ref()?;
        inside(self.ide.project.manage.as_ref()?, p).filter(|_| testing::is_file(p))
    }

    /// The test at the caret, or the class, or the whole file.
    pub(super) fn test_at(&self) -> Option<At> {
        let f = self.tests_file()?;
        let d = &self.docs[self.active];
        let mut l = d.b.line_of(d.b.caret().head);
        // (An empty line goes with what's over it.)
        while l > 0 && d.b.line_indent(l) == d.b.line_end(l) {
            l -= 1;
        }
        // (A line of decorators is its test's: what's next, when nothing else is there.)
        let v = &d.tests.found;
        let own = d.b.slice(d.b.line_start(l)..d.b.line_end(l));
        let next = v.iter().find(|x| x.lines.start > l && own.trim_start().starts_with('@') && x.lines.start - l < 12);
        let x = next.or(v.iter().filter(|x| x.lines.contains(&l) && (x.sure || x.test)).max_by_key(|x| x.at.len()));
        Some(std::iter::once(f).chain(x.into_iter().flat_map(|x| x.at.clone())).collect())
    }

    pub(super) fn test_here(&mut self, ctx: &egui::Context) {
        match self.test_at() {
            Some(a) => self.test_run(vec![a], ctx),
            // (Not in a test: the last ones, it's what's being worked on.)
            None => self.test_run(self.tests.last.clone().unwrap_or_default(), ctx),
        }
    }

    pub(super) fn test_failed(&mut self, ctx: &egui::Context) {
        let v = self.tests.suite.failed();
        if v.is_empty() {
            self.say(t("Упавших тестов нет", "No tests have failed"));
        } else {
            self.test_run(v, ctx);
        }
    }

    pub(super) fn test_again(&mut self, ctx: &egui::Context) {
        self.test_run(self.tests.last.clone().unwrap_or_default(), ctx);
    }

    /// Runs what's in the scope; everything when it's empty.
    pub(super) fn test_run(&mut self, scope: Vec<At>, ctx: &egui::Context) {
        self.test_run_as(scope, false, ctx);
    }

    pub(super) fn test_run_as(&mut self, scope: Vec<At>, debug: bool, ctx: &egui::Context) {
        let (Some(py), Some(dir)) = (self.ide.project.python.clone(), self.ide.project.manage.clone()) else {
            self.say(t("В папке нет manage.py или окружения .venv", "The folder has no manage.py or no .venv"));
            return;
        };
        if self.tests.running() {
            self.say(t("Тесты уже выполняются", "The tests are running already"));
            return;
        }
        // (Python sees only the disk.)
        if self.git_saved(&dir, ctx).is_none() {
            return;
        }
        let mut steps = self.db_first();
        let keep = self.settings.keep_test_db;
        let g = &mut self.tests;
        let kind = testing::kind(&dir, &py);
        if kind != g.kind {
            g.suite = Suite::default();
            g.kind = kind;
        }
        let mut args: Vec<String> = g.args.split_whitespace().map(String::from).collect();
        if keep {
            args.push(if kind == Kind::Pytest { "--reuse-db" } else { "--keepdb" }.into());
        }
        args.extend(g.suite.labels(kind, &scope));
        if debug {
            args = testing::one_by_one(args);
        }
        let run = testing::step(kind, false, &dir, &py, &args);
        steps.extend(if debug { self.debugged_step(run, &py, crate::dap::Run::Tests, ctx) } else { vec![run] });
        if debug {
            self.ide.tab = Some(ide::Tab::Debug);
        }
        let g = &mut self.tests;
        g.suite.begin(scope.clone());
        g.suite.log.push(format!("$ {}", testing::by_hand(kind, &args)));
        let mut job = Job::start("tests", steps, ctx);
        job.hard = debug;
        (g.last, g.run, g.stopped, g.from) = (Some(scope), Some(job), false, Some(Instant::now()));
        (g.wrong, g.rows, g.again, g.list) = (None, None, false, None);
    }

    /// A file was saved: what's known may be so no longer.
    pub(super) fn tests_saved(&mut self, p: &Path) {
        if self.ide.project.manage.as_ref().is_some_and(|d| p.starts_with(d)) {
            if testing::is_file(p) {
                self.tests.listed = false;
            }
            self.tests.again |= self.tests.watch;
        }
    }

    /// The signs by the open text, and what's said after its lines.
    #[allow(clippy::type_complexity)]
    pub(super) fn test_signs(&self) -> (Option<Vec<Sign>>, Vec<(usize, String)>) {
        let Some(d) = self.docs.get(self.active).filter(|d| d.nb.is_none()) else { return (None, Vec::new()) };
        let Some(rel) = self.ide.project.manage.as_ref().and_then(|m| inside(m, d.path.as_ref()?)) else { return (None, Vec::new()) };
        let g = &self.tests;
        let mut notes: Vec<(usize, String)> = Vec::new();
        for (a, o) in g.suite.results.iter().filter(|(_, o)| o.st.bad()) {
            // Where the test itself was, and the project's deepest place.
            let own = o.places.iter().rposition(|p| p.0 == a[0]);
            for i in [own, o.places.len().checked_sub(1).filter(|i| Some(*i) != own)].into_iter().flatten() {
                let (f, l, was) = &o.places[i];
                if *f != rel {
                    continue;
                }
                let Some(l) = settle(&d.b, l.saturating_sub(1), was) else { continue };
                match notes.iter_mut().find(|n| n.0 == l) {
                    Some(n) if n.1 == o.said => {}
                    Some(n) => n.1 += &format!("; {}", o.said),
                    None => notes.push((l, o.said.clone())),
                }
            }
        }
        let signs = testing::is_file(Path::new(&rel)).then(|| {
            let one = |x: &Found| {
                let at: At = std::iter::once(rel.clone()).chain(x.at.iter().cloned()).collect();
                if !x.sure && !g.suite.known.iter().any(|k| under(&k.at, &at)) {
                    return None;
                }
                let name = format!("{} {}", t("Запустить", "Run"), x.at.last()?);
                let said = g.suite.results.get(&at).map(|o| o.said.as_str()).filter(|s| !s.is_empty());
                Some(Sign { line: x.lines.start, st: g.suite.state(&at), tip: said.map_or(name.clone(), |s| format!("{name}\n{s}")) })
            };
            d.tests.found.iter().filter_map(one).collect()
        });
        (signs, notes)
    }

    /// The sign at this line was clicked.
    pub(super) fn test_sign(&mut self, line: usize, ctx: &egui::Context) {
        let Some(f) = self.tests_file() else { return };
        if let Some(x) = self.docs[self.active].tests.found.iter().find(|x| x.lines.start == line) {
            let at = std::iter::once(f).chain(x.at.iter().cloned()).collect();
            self.test_run(vec![at], ctx);
        }
    }

    /// To the test in its file: where it failed, or where it begins.
    fn test_open(&mut self, at: &At) {
        let Some(dir) = self.ide.project.manage.clone() else { return };
        let p = dir.join(&at[0]);
        let k = self.tests.suite.known.iter().find(|k| under(&k.at, at)).map_or(0, |k| k.line.saturating_sub(1));
        let bad = self.tests.suite.results.get(at).and_then(|o| o.places.iter().rfind(|x| x.0 == at[0]).cloned());
        self.open_at(&p, k, 0, 0);
        if self.docs.get(self.active).is_none_or(|d| d.path.as_ref() != Some(&p)) {
            return;
        }
        self.tests_here(&dir);
        let d = &mut self.docs[self.active];
        let name = |s: &String| s.split('[').next().unwrap_or(s).to_string();
        let start = d.tests.found.iter().find(|x| x.at.iter().map(name).eq(at[1..].iter().map(name))).map(|x| x.lines.start);
        let to = bad.and_then(|(_, l, was)| settle(&d.b, l.saturating_sub(1), &was)).or(start);
        if let Some(l) = to {
            d.with_text(true, |e| e.b.set_caret(Caret::at(e.b.line_indent(l))));
        }
    }

    /// In the status line: how the tests are.
    pub(super) fn tests_light(&mut self, ui: &mut Ui) {
        let (ok, skip, bad, left) = self.tests.suite.count();
        let run = self.tests.running();
        if ok + skip + bad + left == 0 && !run {
            return;
        }
        let weak = c(self.scheme().weak);
        let (r, resp) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::click());
        let st = if run { St::Run } else if bad > 0 { St::Fail } else { St::Ok };
        look::state(ui.painter(), r.center(), 12.0, Some(st), weak, ui.input(|i| i.time));
        ui.add_space(-4.0);
        let text = match () {
            _ if run => format!("{} {} / {}", t("Тесты", "Tests"), ok + skip + bad, ok + skip + bad + left),
            _ if bad > 0 => format!("{} {bad}", t("Тестов упало:", "Tests failed:")),
            _ => format!("{} {ok}", t("Тесты прошли:", "Tests passed:")),
        };
        let l = ui.add(egui::Label::new(RichText::new(text).color(if bad > 0 { look::RED } else { weak })).selectable(false).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t("Показать тесты", "Show the tests"));
        if resp.union(l).clicked() {
            self.side = Some(Side::Tests);
        }
        ui.separator();
    }

    pub(super) fn tests_ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let Some(dir) = self.ide.project.manage.clone().filter(|_| self.ide.project.python.is_some()) else {
            ui.label(t("Для тестов нужны manage.py и окружение .venv.", "The tests need a manage.py and a .venv."));
            return;
        };
        let (ok, skip, bad, left) = self.tests.suite.count();
        let run = self.tests.running();
        let (mut go, mut debug): (Option<Vec<At>>, Option<Vec<At>>) = (None, None);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            if run {
                if ui.add(look::tinted(Ic::Stop, Some(t("Остановить", "Stop")), look::RED)).clicked() {
                    self.tests.halt();
                }
            } else {
                if ui.add(look::tinted(Ic::RunAll, Some(t("Все тесты", "All tests")), look::GREEN)).clicked() {
                    go = Some(Vec::new());
                }
                if bad > 0 && ui.add(look::tinted(Ic::Restart, Some(t("Упавшие", "Failed")), look::RED)).on_hover_text(t("Запустить только упавшие", "Run only those that failed")).clicked() {
                    go = Some(self.tests.suite.failed());
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 1.0;
                let r = look::icon(ui, Ic::More, false, t("Ещё", "More"));
                egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                    ui.set_min_width(250.0);
                    let keep = ui.checkbox(&mut self.settings.keep_test_db, t("Не пересоздавать тестовую базу", "Keep the test database")).on_hover_text(match self.tests.kind {
                        Kind::Django => t("--keepdb: быстрее со второго раза", "--keepdb: faster from the second time on"),
                        Kind::Pytest => t("--reuse-db: быстрее со второго раза. После новых миграций один раз снимите отметку.", "--reuse-db: faster from the second time on. After new migrations untick it once."),
                    });
                    if keep.changed() {
                        save("settings.json", &self.settings);
                    }
                    ui.label(format!("{} {}", t("Параметры для", "Options for"), testing::by_hand(self.tests.kind, &[])));
                    ui.add(egui::TextEdit::singleline(&mut self.tests.args).hint_text(if self.tests.kind == Kind::Django { "--parallel --tag fast" } else { "-x -k name" }).desired_width(f32::INFINITY));
                    ui.separator();
                    if ui.button(t("Найти тесты заново", "Look for the tests again")).clicked() {
                        self.tests.listed = false;
                        ui.close();
                    }
                    if ui.button(t("Весь вывод", "The whole output")).clicked() {
                        self.tests.shown = None;
                        self.ide.tab = Some(ide::Tab::Tests);
                        ui.close();
                    }
                });
                if look::icon(ui, Ic::Eye, self.tests.watch, t("Запускать последние тесты при каждом сохранении", "Run the last tests on every save")).clicked() {
                    self.tests.watch = !self.tests.watch;
                    let s = if self.tests.watch { t("Последние тесты будут запускаться при каждом сохранении", "The last tests will be run on every save") } else { t("Тесты запускаются только вручную", "The tests are run only by hand") };
                    self.say(s);
                }
            });
        });
        ui.add_space(4.0);
        self.tests_sum(ui, ok, skip, bad, left);
        if let Some(w) = self.tests.wrong.clone() {
            self.boxed(ui, look::RED, |ui| {
                ui.label(t("Тесты не удалось запустить.", "The tests couldn't be run."));
                ui.add(egui::Label::new(RichText::new(&w).monospace().size(11.5)).wrap());
            });
            if ui.button(t("Весь вывод", "The whole output")).clicked() {
                self.tests.shown = None;
                self.ide.tab = Some(ide::Tab::Tests);
            }
        }
        if self.tests.rows.is_none() {
            self.tests.rows = Some(self.tests.make_rows());
        }
        let rows = self.tests.rows.take().unwrap_or_default();
        if rows.is_empty() {
            self.tests.rows = Some(rows);
            if self.tests.list.is_some() || run || !self.tests.listed {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.weak(t("Ищу тесты…", "Looking for tests…"));
                });
            } else if self.tests.wrong.is_none() {
                ui.label(t("Тестов пока нет.", "There are no tests yet."));
                ui.weak(t("Их место — файлы test*.py в приложениях: классы от TestCase с методами test_…", "They live in the apps' test*.py files: classes made of TestCase, with methods test_…"));
                ui.add_space(4.0);
                if ui.button(t("Написать первый", "Write the first one")).clicked() {
                    self.first_test(&dir);
                }
            }
        } else {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut hit = None;
            egui::ScrollArea::vertical().id_salt("tests").auto_shrink(false).show_rows(ui, ROW, rows.len(), |ui, r| {
                for i in r {
                    hit = self.test_row(ui, &rows[i], !run).map(|h| (i, h)).or(hit.take());
                }
            });
            let picked = hit.map(|(i, h)| (rows[i].at.clone(), rows[i].test, rows[i].open, h));
            self.tests.rows = Some(rows);
            if let Some((at, test, open, h)) = picked {
                let bad = self.tests.suite.results.get(&at).is_some_and(|o| o.st.bad());
                match h {
                    Hit::Run => go = Some(vec![at]),
                    Hit::Debug => debug = Some(vec![at]),
                    Hit::Open => self.test_open(&at),
                    Hit::Row => {
                        if !test {
                            self.tests.open.insert(at.clone(), !open);
                            self.tests.rows = None;
                        } else {
                            self.test_open(&at);
                        }
                        if bad {
                            self.ide.tab = Some(ide::Tab::Tests);
                        }
                        if bad || test {
                            self.tests.shown = Some(at);
                        }
                    }
                }
            }
        }
        if let Some(s) = go {
            self.test_run(s, &ctx);
        }
        if let Some(s) = debug {
            self.test_run_as(s, true, &ctx);
        }
    }

    /// How many and how, with a bar.
    fn tests_sum(&mut self, ui: &mut Ui, ok: usize, skip: usize, bad: usize, left: usize) {
        let all = ok + skip + bad + left;
        if all == 0 {
            return;
        }
        let run = self.tests.running();
        let weak = c(self.scheme().weak);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 5.0), Sense::hover());
        ui.painter().rect_filled(r, 2.5, ui.visuals().extreme_bg_color);
        let mut x = r.left();
        for (n, col) in [(bad, look::RED), (ok, look::GREEN), (skip, look::GRAY)] {
            let w = r.width() * n as f32 / all as f32;
            ui.painter().rect_filled(Rect::from_min_size(pos2(x, r.top()), vec2(w, r.height())), 2.5, col);
            x += w;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            let now = ui.input(|i| i.time);
            for (st, n) in [(St::Ok, ok), (St::Fail, bad), (St::Skip, skip), (St::Wait, left)] {
                if n == 0 {
                    continue;
                }
                let (r, _) = ui.allocate_exact_size(vec2(12.0, 14.0), Sense::hover());
                look::state(ui.painter(), r.center(), 11.0, Some(st), weak, now);
                if st == St::Fail {
                    let tip = t("Показать только упавшие", "Show only those that failed");
                    if ui.selectable_label(self.tests.only_bad, n.to_string()).on_hover_text(tip).clicked() {
                        self.tests.only_bad = !self.tests.only_bad;
                        self.tests.rows = None;
                    }
                } else {
                    ui.weak(n.to_string());
                }
                ui.add_space(4.0);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let took = if run { self.tests.from.map(|f| f.elapsed()).unwrap_or_default() } else { self.tests.took };
                if took > Duration::ZERO {
                    ui.weak(time(took.as_secs_f32()));
                }
                if self.tests.kind == Kind::Pytest {
                    ui.weak(self.tests.kind.name());
                }
            });
        });
        if run {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        ui.add_space(4.0);
    }

    fn test_row(&self, ui: &mut Ui, row: &Row, idle: bool) -> Option<Hit> {
        let s = self.scheme();
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
        let o: Option<&Outcome> = self.tests.suite.results.get(&row.at);
        let st = self.tests.suite.state(&row.at);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &row.name));
        let over = ui.rect_contains_pointer(r);
        let shown = self.tests.shown.as_ref() == Some(&row.at) && self.ide.tab == Some(ide::Tab::Tests);
        if over || shown || resp.context_menu_opened() {
            ui.painter().rect_filled(r, 4.0, mix(look::card(s), c(s.text), if shown { 0.12 } else { 0.07 }));
        }
        let mut out = None;
        let mut x = r.left() + 4.0 + row.deep as f32 * 13.0;
        if row.full {
            look::chevron(ui.painter(), pos2(x + 5.0, r.center().y), 8.0, if row.open { 1.0 } else { 0.0 }, c(s.weak));
        }
        x += 14.0;
        if st.is_some() {
            look::state(ui.painter(), pos2(x + 6.0, r.center().y), 11.0, st, c(s.weak), ui.input(|i| i.time));
        } else {
            ui.painter().circle_filled(pos2(x + 6.0, r.center().y), 2.0, c(s.weak));
        }
        x += 17.0;
        let hot = over && idle;
        let took = o.filter(|_| row.test && !hot).and_then(|o| o.time).filter(|t| *t >= 0.001).map(time);
        let mut right = r.right() - if hot { 24.0 } else { 4.0 };
        if let Some(w) = took {
            let g = ui.painter().layout_no_wrap(w, FontId::proportional(11.0), c(s.weak));
            right -= g.size().x;
            ui.painter().galley(pos2(right, r.center().y - g.size().y / 2.0), g, c(s.weak));
            right -= 6.0;
        }
        let col = if row.deep == 0 { ui.visuals().strong_text_color() } else { c(s.text) };
        let g = look::elided(ui, &row.name, FontId::proportional(13.0), col, right - x);
        let w = g.size().x;
        ui.painter().galley(pos2(x, r.center().y - g.size().y / 2.0), g, col);
        if let Some(o) = o.filter(|o| !o.said.is_empty())
            && right - x - w > 40.0
        {
            let col = if o.st.bad() { look::RED } else { c(s.weak) };
            let g = look::elided(ui, &o.said, FontId::proportional(11.5), col, right - x - w - 8.0);
            ui.painter().galley(pos2(x + w + 8.0, r.center().y - g.size().y / 2.0), g, col);
        }
        if hot {
            let q = Rect::from_center_size(pos2(r.right() - 13.0, r.center().y), vec2(20.0, 20.0));
            let b = ui.interact(q, resp.id.with("run"), Sense::click());
            b.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{}: {}", t("Запустить", "Run"), row.name)));
            if b.hovered() {
                ui.painter().rect_filled(q, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
            }
            look::state(ui.painter(), q.center(), 12.0, None, c(s.weak), 0.0);
            if b.on_hover_text(t("Запустить", "Run")).clicked() {
                return Some(Hit::Run);
            }
        }
        if resp.clicked() {
            out = Some(Hit::Row);
        }
        resp.context_menu(|ui| {
            ui.set_min_width(210.0);
            if ui.add_enabled(idle, egui::Button::new(t("Запустить", "Run"))).clicked() {
                out = Some(Hit::Run);
            }
            if ui.add_enabled(idle, egui::Button::new(t("Отладить", "Debug"))).clicked() {
                out = Some(Hit::Debug);
            }
            if ui.button(t("Открыть в редакторе", "Open in the editor")).clicked() {
                out = Some(Hit::Open);
            }
            ui.separator();
            if ui.button(t("Скопировать команду", "Copy the command")).clicked() {
                let g = &self.tests;
                ui.ctx().copy_text(testing::by_hand(g.kind, &g.suite.labels(g.kind, std::slice::from_ref(&row.at))));
            }
            if let Some(o) = o.filter(|o| !o.text.is_empty())
                && ui.button(t("Скопировать ошибку", "Copy the error")).clicked()
            {
                ui.ctx().copy_text(o.text.clone());
            }
        });
        let tip = o.map(|o| o.said.as_str()).filter(|s| !s.is_empty());
        resp.on_hover_text(tip.map_or(row.at.join(" › "), |s| format!("{}\n\n{s}", row.at.join(" › "))));
        out
    }

    /// A test to begin with, in the first app's file.
    fn first_test(&mut self, dir: &Path) {
        let app = files::list(dir).into_iter().filter(|e| e.dir).map(|e| e.path).find(|d| d.join("apps.py").is_file() || d.join("models.py").is_file()).unwrap_or(dir.into());
        let p = app.join("tests.py");
        if !p.exists() {
            self.blank();
            let d = &mut self.docs[self.active];
            (d.path, d.s) = (Some(p.clone()), Syntax::new(Lang::Python, &d.b.rope));
        } else if !self.open(&p) {
            return;
        }
        let d = &mut self.docs[self.active];
        d.unit = "    ".into();
        let now = d.b.rope.to_string();
        // (What startapp leaves there says nothing.)
        let empty = now.lines().all(|l| l.trim().is_empty() || l.starts_with('#') || l == "from django.test import TestCase");
        const CLASS: &str = "class PagesTest(TestCase):\n    def test_home(self):\n        page = self.client.get(\"/\")\n        self.assertEqual(page.status_code, 200)\n";
        let (from, text) = if empty { (0, format!("from django.test import TestCase\n\n\n{CLASS}")) } else { (d.b.len(), format!("{}\n\n{CLASS}", if now.ends_with('\n') { "" } else { "\n" })) };
        d.b.apply(vec![(from..d.b.len(), text)], crate::buffer::Kind::Other);
        d.b.carets_after(vec![Caret::at(d.b.len())]);
        d.ed().sync();
        d.view.reveal = true;
        self.refocus = true;
    }
}

enum Hit {
    Row,
    Run,
    Debug,
    Open,
}

/// The line that says what was wrong.
fn last_words(log: &[String]) -> String {
    let v: Vec<&String> = log.iter().filter(|l| !l.trim().is_empty() && !l.starts_with("Destroying")).collect();
    v.iter().rev().find(|l| l.contains("Error") || l.contains("Exception")).or(v.last()).map_or("?".into(), |s| s.chars().take(500).collect())
}

impl Tests {
    fn make_rows(&self) -> Vec<Row> {
        // The files, by name; their classes in the order they're met.
        type Classes<'a> = Vec<(&'a [String], Vec<&'a At>)>;
        let mut files: std::collections::BTreeMap<&str, Classes> = Default::default();
        for k in &self.suite.known {
            let v = files.entry(&k.at[0]).or_default();
            let class = &k.at[1..k.at.len().max(2) - 1];
            match v.iter_mut().find(|c| c.0 == class) {
                Some(c) => c.1.push(&k.at),
                None => v.push((class, vec![&k.at])),
            }
        }
        // (What failed before it had any tests.)
        for a in self.suite.results.keys().filter(|a| a.len() == 1) {
            files.entry(&a[0]).or_default();
        }
        let mut out = Vec::new();
        let few = self.suite.known.len() <= FEW;
        let all = !self.only_bad;
        for (f, classes) in files {
            let at = vec![f.to_string()];
            let st = self.suite.state(&at);
            let bad = st.is_some_and(St::bad);
            if !all && !bad {
                continue;
            }
            let open = !classes.is_empty() && *self.open.get(&at).unwrap_or(&(few || bad));
            out.push(Row { name: f.into(), deep: 0, test: false, open, full: !classes.is_empty(), at });
            if !open {
                continue;
            }
            for (class, tests) in classes {
                let deep = if class.is_empty() { 1 } else { 2 };
                if !class.is_empty() {
                    let at: At = std::iter::once(f.to_string()).chain(class.iter().cloned()).collect();
                    let bad = self.suite.state(&at).is_some_and(St::bad);
                    if !all && !bad {
                        continue;
                    }
                    let open = *self.open.get(&at).unwrap_or(&(few || bad));
                    out.push(Row { name: class.join("."), deep: 1, test: false, open, full: true, at });
                    if !open {
                        continue;
                    }
                }
                for a in tests {
                    if all || self.suite.results.get(a).is_some_and(|o| o.st.bad()) {
                        out.push(Row { name: a.last().cloned().unwrap_or_default(), deep, test: true, open: false, full: false, at: a.clone() });
                    }
                }
            }
        }
        out
    }
}
