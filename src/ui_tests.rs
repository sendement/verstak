//! The window drawn offscreen; pictures land in VERSTAK_SHOT_DIR.

use std::path::PathBuf;
use std::time::Instant;

use egui::{Event, Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::app::App;

static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

const PAGE: &str = "<!DOCTYPE html>\n<html lang=\"ru\">\n<head>\n  <title>Верстак</title>\n  <style>\n    .card { color: #ff7a45; background: rgb(40, 44, 52); padding: 12px }\n  </style>\n</head>\n<body>\n  <!-- Карточка -->\n  <div class=\"card\" id=\"main\">\n    <h1>Привет</h1>\n  </div>\n  <script>\n    const items = [1, 2, 3].map((x) => x * 2);\n    function show(name) {\n      return `Hi, ${name}`;\n    }\n  </script>\n</body>\n</html>\n";

/// A small Django project, for the tests of the code's hints.
const SHOP: &[(&str, &str)] = &[
    ("manage.py", ""),
    ("shop/__init__.py", ""),
    ("shop/models.py", "from django.db import models\n\n\nclass Author(models.Model):\n    name = models.CharField(max_length=100)\n\n\nclass Article(models.Model):\n    title = models.CharField(max_length=200)\n    author = models.ForeignKey(Author, on_delete=models.CASCADE, related_name=\"articles\")\n"),
    ("shop/urls.py", "from django.urls import path\n\nfrom . import views\n\nurlpatterns = [\n    path(\"\", views.home, name=\"home\"),\n]\n"),
    ("shop/views.py", "from django.shortcuts import render\n\nfrom .models import Article, Author\n\n\ndef home(request):\n    a = Article.objects.first()\n    who = Author.objects.get(pk=1)\n    return render(request, \"shop/home.html\", {\"articles\": a, \"who\": who})\n"),
    ("templates/shop/home.html", "<h1>Статьи</h1>\n\n"),
];

struct T {
    h: Harness<'static, App>,
    dir: PathBuf,
    _g: std::sync::MutexGuard<'static, ()>,
}

fn start(name: &str, open: &str) -> T {
    let g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("verstak-ui-{}-{name}", std::process::id()));
    std::fs::create_dir_all(dir.join("site/src")).unwrap();
    if name.starts_with("code") {
        for (p, s) in SHOP {
            let p = dir.join("site").join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, s).unwrap();
        }
    }
    unsafe { std::env::set_var("VERSTAK_CONFIG", dir.join("config")) };
    std::fs::write(dir.join("site/index.html"), PAGE).unwrap();
    std::fs::write(dir.join("site/style.css"), "body { color: #fff }\n").unwrap();
    std::fs::write(dir.join("site/src/app.ts"), "export const port: number = 3000;\n").unwrap();
    std::fs::write(dir.join("site/package.json"), "{\n  \"name\": \"site\"\n}\n").unwrap();
    let args = vec![dir.join("site"), dir.join("site").join(open)];
    let h = Harness::builder().with_size([1200.0, 750.0]).with_step_dt(1.0 / 60.0).wgpu().build_eframe(|cc| App::new(&cc.egui_ctx, args));
    let mut t = T { h, dir, _g: g };
    for _ in 0..5 {
        t.h.step();
    }
    t
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl T {
    fn key(&mut self, m: Modifiers, key: Key) {
        for pressed in [true, false] {
            self.h.input_mut().events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: m });
            self.h.step();
        }
    }
    fn event(&mut self, e: Event) {
        self.h.input_mut().events.push(e);
        self.h.step();
    }
    fn text(&mut self, s: &str) {
        for ch in s.chars() {
            self.event(Event::Text(ch.to_string()));
        }
    }
    fn body(&self) -> String {
        let a = self.h.state();
        a.docs[a.active].b.rope.to_string()
    }
    #[track_caller]
    fn wait(&mut self, mut ok: impl FnMut(&mut Harness<'static, App>) -> bool) {
        for _ in 0..300 {
            self.h.step();
            if ok(&mut self.h) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        self.shot("stuck");
        panic!("waited too long");
    }
    #[track_caller]
    fn wait_long(&mut self, mut ok: impl FnMut(&mut Harness<'static, App>) -> bool) {
        for _ in 0..3000 {
            self.h.step();
            if ok(&mut self.h) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        self.shot("stuck");
        panic!("waited too long\n{}", self.body());
    }
    fn shot(&mut self, name: &str) {
        self.h.step();
        if let Some(d) = std::env::var_os("VERSTAK_SHOT_DIR") {
            std::fs::create_dir_all(&d).unwrap();
            self.h.render().unwrap().save(PathBuf::from(d).join(format!("{name}.png"))).unwrap();
        }
    }
}

const C: Modifiers = Modifiers::COMMAND;
const NO: Modifiers = Modifiers::NONE;

#[test]
fn types_and_saves() {
    let mut t = start("types", "index.html");
    t.key(C, Key::End);
    t.text("ul>li.x*2");
    t.key(NO, Key::Tab);
    t.text("Раз");
    assert!(t.body().ends_with("<ul>\n  <li class=\"x\">Раз</li>\n  <li class=\"x\"></li>\n</ul>"), "{}", t.body());
    assert!(t.h.state().docs[0].b.dirty());
    t.shot("emmet");
    t.key(C, Key::S);
    assert!(!t.h.state().docs[0].b.dirty());
    assert_eq!(std::fs::read_to_string(t.dir.join("site/index.html")).unwrap(), t.body());
    for _ in 0..12 {
        t.key(C, Key::Z);
    }
    assert_eq!(t.body(), PAGE);
    t.key(C, Key::Home);
    t.shot("page");
}

#[test]
fn finds_replaces_and_multi_carets() {
    let mut t = start("find", "index.html");
    t.key(C, Key::F);
    t.text("card");
    t.h.step();
    assert_eq!(t.h.state().find.found.len(), 2);
    t.shot("find");
    t.key(NO, Key::Escape);
    t.h.step();
    assert!(!t.h.state().find.open);
    // The match is still selected; the next one joins it.
    t.key(Modifiers::ALT, Key::J);
    t.text("box");
    assert!(t.body().contains(".box {") && t.body().contains("class=\"box\""), "{}", t.body());
    t.shot("carets");
    // Ctrl+Z in a field is the field's own.
    let was = t.body();
    t.key(C, Key::F);
    t.key(C, Key::Z);
    assert_eq!(t.body(), was);
}

#[test]
fn opens_from_the_palette_and_searches() {
    let mut t = start("palette", "index.html");
    t.wait(|h| h.query_by_label("style.css").is_some());
    t.key(C, Key::P);
    t.text("apts");
    t.wait(|h| h.query_by_label("app.ts").is_some());
    t.shot("palette");
    t.key(NO, Key::Enter);
    assert_eq!(t.h.state().docs.len(), 2);
    assert!(t.body().starts_with("export"));
    t.text("x");
    assert!(t.body().starts_with("xexport"), "the text has the focus: {}", t.body());
    t.key(C, Key::P);
    t.text(">nord");
    t.key(NO, Key::Enter);
    assert_eq!(t.h.state().settings.scheme, "nord");
    t.key(C | Modifiers::SHIFT, Key::F);
    t.text("color");
    t.key(NO, Key::Enter);
    t.wait(|h| h.query_by_label_contains("style").is_some());
    for _ in 0..20 {
        t.h.step();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    t.shot("search");
    // Closing a changed tab asks first.
    t.key(C, Key::W);
    t.h.step();
    t.shot("ask");
    assert_eq!(t.h.state().docs.len(), 2);
    t.h.get_by_label(crate::t("Не сохранять", "Don't save")).click();
    t.h.step();
    t.h.step();
    assert_eq!(t.h.state().docs.len(), 1);
}

#[test]
fn mouse_and_clipboard() {
    let mut t = start("mouse", "style.css");
    // On "color" of the first line: past the side panel and the numbers.
    let at = egui::pos2(324.0 + 8.5 * 8.4, 91.0);
    let click = |t: &mut T, at, m| {
        t.event(Event::PointerMoved(at));
        for pressed in [true, false] {
            t.event(Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: m });
        }
    };
    click(&mut t, at, NO);
    click(&mut t, at, NO);
    let b = &t.h.state().docs[0].b;
    assert_eq!(b.slice(b.caret().range()), "color", "{:?}", b.carets);
    t.event(Event::Paste("fill".into()));
    assert_eq!(t.body(), "body { fill: #fff }\n");
    // A drag selects.
    t.event(Event::PointerMoved(at));
    t.event(Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: NO });
    for i in 1..8 {
        t.event(Event::PointerMoved(at + egui::vec2(8.0 * i as f32, 0.0)));
    }
    assert!(t.h.state().docs[0].b.caret().range().len() > 3);
}

#[test]
fn changed_on_disk() {
    let mut t = start("disk", "style.css");
    let f = t.dir.join("site/style.css");
    let set = |s: &str, secs| {
        std::fs::write(&f, s).unwrap();
        std::fs::File::options().write(true).open(&f).unwrap().set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(secs)).unwrap();
    };
    set("a {}\n", 5);
    t.h.state_mut().check_disk();
    assert_eq!(t.body(), "a {}\n");
    t.text("b");
    set("theirs\n", 10);
    t.h.state_mut().check_disk();
    assert_eq!(t.body(), "ba {}\n", "unsaved changes stay");
    t.key(C, Key::S);
    t.shot("conflict");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "theirs\n", "not written over unasked");
    t.h.get_by_label(crate::t("Записать моё", "Write mine")).click();
    t.h.step();
    t.h.step();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "ba {}\n");
}

/// How long typing takes in big files: `cargo test --release big -- --nocapture`.
#[test]
fn big_files_stay_quick() {
    let mut t = start("big", "style.css");
    let ts = "export function area(w: number, h: number): number {\n  const text = `size ${w} x ${h}`; // note\n  return text.length > 0 ? w * h : 0;\n}\n".repeat(12_500);
    let long = format!("var a=[{}];", "{\"k\":1,\"s\":\"text\"},".repeat(40_000));
    for (name, text, limit) in [("big.ts", ts, 60), ("min.js", long, 60)] {
        let f = t.dir.join("site").join(name);
        std::fs::write(&f, &text).unwrap();
        let a = Instant::now();
        assert!(t.h.state_mut().open(&f));
        let opened = a.elapsed();
        t.h.step();
        t.key(C, Key::End);
        let mut worst = std::time::Duration::ZERO;
        let mut all = std::time::Duration::ZERO;
        for i in 0..40 {
            if i == 20 {
                t.key(C, Key::Home);
            }
            let a = Instant::now();
            t.event(Event::Text("x".into()));
            worst = worst.max(a.elapsed());
            all += a.elapsed();
        }
        println!("{name}: {} KB, {} lines, open {opened:?}, a letter {:?}, worst {worst:?}", text.len() / 1024, text.lines().count(), all / 40);
        t.shot(name);
        if !cfg!(debug_assertions) {
            assert!((all / 40).as_millis() < limit, "{name}");
        }
    }
}

/// The questions of a release: the address is always asked for.
/// Coloured tabs over the sheet, each with files of its own; they come back.
#[test]
fn workspaces() {
    let mut t = start("spaces", "index.html");
    let dir = t.dir.clone();
    t.shot("space-one");
    t.h.get_by_label(crate::t("Новое пространство", "New workspace")).click();
    t.h.run_steps(4);
    t.text("Стили");
    t.key(NO, Key::Enter);
    t.h.run_steps(3);
    {
        let a = t.h.state();
        assert_eq!((a.spaces.len(), a.space, a.active), (2, 1, crate::app::tabs::NONE));
        assert_eq!(a.spaces[1].name, "Стили");
    }
    t.shot("space-empty");
    t.h.state_mut().open(&dir.join("site/style.css"));
    t.h.state_mut().open(&dir.join("site/src/app.ts"));
    t.h.run_steps(3);
    t.shot("space-two");
    assert_eq!(t.h.state().docs.len(), 3);
    // (A file open elsewhere is shown where it is.)
    t.h.state_mut().open(&dir.join("site/index.html"));
    t.h.run_steps(2);
    assert_eq!((t.h.state().space, t.body()), (0, PAGE.to_string()));
    t.key(Modifiers::COMMAND | Modifiers::ALT, Key::PageDown);
    assert_eq!(t.body(), "export const port: number = 3000;\n");
    t.key(C, Key::W);
    assert_eq!(t.body(), "body { color: #fff }\n");
    // Left and opened again: as it was.
    let ctx = egui::Context::default();
    t.h.state_mut().leave();
    let b = App::new(&ctx, vec![]);
    assert_eq!((b.spaces.len(), b.space, b.docs.len()), (2, 1, 2));
    assert_eq!((b.spaces[1].name.as_str(), b.docs[b.active].path.as_ref().unwrap().ends_with("style.css")), ("Стили", true));
    t.key(C, Key::B);
    t.shot("space-no-side");
    // Narrow, with more than fits.
    for _ in 0..12 {
        t.h.state_mut().open_space_for_test();
    }
    t.h.set_size(egui::vec2(640.0, 480.0));
    t.h.run_steps(3);
    t.shot("space-many");
}

/// What sessions were before there were workspaces.
#[test]
fn an_old_session_opens() {
    let t = start("old", "index.html");
    let f = t.dir.join("site/style.css");
    std::fs::create_dir_all(t.dir.join("config")).unwrap();
    std::fs::write(t.dir.join("config/session.json"), serde_json::json!({"folder": t.dir.join("site"), "open": [[t.dir.join("site/index.html"), 5], [f, 3]], "active": 1, "expanded": [], "side_hidden": false}).to_string()).unwrap();
    let a = App::new(&egui::Context::default(), vec![]);
    assert_eq!((a.spaces.len(), a.docs.len(), a.active, a.docs[1].b.caret().head), (1, 2, 1, 3));
    // The side panel put away stays so.
    assert!(a.side_shown());
    std::fs::write(t.dir.join("config/session.json"), serde_json::json!({"folder": t.dir.join("site"), "open": [], "active": 0, "expanded": [], "side_hidden": true}).to_string()).unwrap();
    assert!(!App::new(&egui::Context::default(), vec![]).side_shown());
}

/// A notebook run by the system's Python.
#[test]
fn notebook() {
    let mut t = start("nb", "index.html");
    let file = t.dir.join("site/work.ipynb");
    t.h.state_mut().run_for_test(crate::keys::Cmd::NewNotebook);
    t.h.run_steps(3);
    t.text("x = 20");
    t.key(NO, Key::Enter);
    t.text("print('привет')");
    t.key(NO, Key::Enter);
    t.text("x + 1");
    t.key(Modifiers::SHIFT, Key::Enter);
    let done = |h: &mut Harness<'static, App>, n: usize| {
        let nb = h.state().docs[h.state().active].nb.as_ref().unwrap();
        !nb.busy() && nb.cells.iter().filter(|c| matches!(c.state, crate::notebook::State::Done { .. })).count() == n
    };
    t.wait_long(|h| done(h, 1));
    // (The caret has gone on to a new cell.)
    t.text("import time");
    t.key(NO, Key::Enter);
    t.text("1/0");
    t.key(C, Key::Enter);
    t.wait_long(|h| done(h, 2));
    t.key(Modifiers::SHIFT, Key::Enter);
    t.text("time.sleep(60)");
    t.key(C, Key::Enter);
    t.wait_long(|h| matches!(h.state().docs[h.state().active].nb.as_ref().unwrap().cells[2].state, crate::notebook::State::Runs(_)));
    std::thread::sleep(std::time::Duration::from_millis(300));
    t.shot("nb-running");
    t.h.get_by_label(crate::t("Стоп", "Stop")).click();
    t.wait_long(|h| done(h, 3));
    {
        let a = t.h.state_mut();
        let (i, nb) = (a.active, a.docs[a.active].nb.as_mut().unwrap());
        assert!(matches!(nb.cells[2].state, crate::notebook::State::Done { ok: false, ms } if ms < 20000.0));
        // The variables have outlived all that.
        let mut next = 5000;
        nb.insert(3, crate::notebook::Kind::Code, &mut next);
        nb.cells[3].b = crate::buffer::Buffer::new("x * 2");
        nb.insert(0, crate::notebook::Kind::Text, &mut next);
        nb.cells[0].b = crate::buffer::Buffer::new("# Проба\n\nТекст с **жирным**, *курсивом* и `кодом`:\n\n- раз\n- два\n\n| a | b |\n|---|---|\n| 1 | 2 |");
        nb.cells[0].md_edit = false;
        nb.run([4]);
        a.docs[i].path = Some(file.clone());
    }
    t.wait_long(|h| done(h, 4));
    t.h.run_steps(3);
    t.shot("nb");
    t.key(C, Key::S);
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(v["cells"][1]["outputs"][0]["text"][0], "привет\n");
    assert_eq!(v["cells"][1]["outputs"][1]["data"]["text/plain"][0], "21");
    assert_eq!(v["cells"][2]["outputs"][0]["ename"], "ZeroDivisionError");
    assert_eq!(v["cells"][3]["outputs"][0]["ename"], "KeyboardInterrupt");
    assert_eq!(v["cells"][4]["outputs"][0]["data"]["text/plain"][0], "40");
    assert!(!t.h.state().docs[t.h.state().active].dirty());
    // Closed and opened: the outputs are there without Python.
    t.key(C, Key::W);
    t.h.state_mut().open(&file);
    t.h.run_steps(4);
    let a = t.h.state();
    let nb = a.docs[a.active].nb.as_ref().unwrap();
    assert!(nb.kernel.is_none() && nb.cells.len() == 5 && nb.cells[1].has_outputs());
    // Found through the cells.
    t.key(C, Key::F);
    t.text("time");
    t.h.run_steps(3);
    t.shot("nb-find");
    let a = t.h.state();
    assert_eq!(a.docs[a.active].nb.as_ref().unwrap().focus, 2);
}

#[test]
fn release_asks_for_the_host() {
    let mut t = start("release", "index.html");
    let d = t.dir.join("site");
    std::fs::create_dir_all(d.join(".venv/bin")).unwrap();
    std::fs::write(d.join(".venv/bin/python"), "").unwrap();
    std::fs::write(d.join("manage.py"), "").unwrap();
    t.h.state_mut().open_for_test(&d);
    t.key(C | Modifiers::SHIFT, Key::R);
    t.h.step();
    let build = crate::t("Собрать", "Build");
    t.h.get_by_label(build).click();
    t.h.step();
    t.h.step();
    assert!(t.h.state().ide.release.as_ref().unwrap().job.is_none(), "not without an address");
    t.text("Shop.example.com");
    t.h.step();
    let r = &t.h.state().ide.release.as_ref().unwrap().r;
    assert_eq!((r.hosts.as_str(), r.wrong()), ("Shop.example.com", None));
    for _ in 0..5 {
        t.h.step();
    }
    t.shot("release");
}

/// Models looked at, asked, changed; migrations made. Needs the network.
#[test]
#[ignore]
fn real_orm() {
    use crate::app::orm::{Build, Cond, What};
    let mut t = start("orm", "index.html");
    let p = crate::django::Plan { parent: t.dir.clone(), name: "shop".into(), python: "3.13".into(), admin_password: "x".into(), ..Default::default() };
    let mut j = crate::proc::Job::start("new", p.steps(), &Default::default());
    while !j.poll() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(j.done, Some(true), "{:?}", j.lines);
    let ctx = t.h.ctx.clone();
    let dir = p.dir();
    // The window's own way of opening a folder.
    drop(ctx);
    t.h.state_mut().open_for_test(&dir);
    t.h.step();
    t.key(C | Modifiers::SHIFT, Key::M);
    t.wait_long(|h| !h.state().ide.orm.models().is_empty());
    let settle = |t: &mut T| {
        t.wait_long(|h| !h.state().ide.orm.busy());
        for _ in 0..4 {
            t.h.step();
        }
    };
    settle(&mut t);
    let own: Vec<_> = t.h.state().ide.orm.models().iter().map(|m| m.label.clone()).take(2).collect();
    assert_eq!(own, ["main.Category", "main.Article"]);
    t.h.state_mut().ide.orm.current = "main.Article".into();
    t.shot("orm-diagram");
    // The rows of a model.
    t.h.get_by_label(crate::t("Данные", "Data")).click();
    t.h.step();
    settle(&mut t);
    let a = t.h.state().ide.orm.answer.as_ref().unwrap();
    assert!(a.error.is_none() && a.rows.len() == 3, "{:?}", a.error);
    // A query put together.
    {
        let o = &mut t.h.state_mut().ide.orm;
        o.build = Some(Build { conds: vec![Cond { path: "category__name".into(), look: 1, value: "мет".into(), not: false }, Cond { path: "published".into(), look: 0, value: "1".into(), not: false }], ..Default::default() });
        o.query = "Article.objects.filter(category__name__icontains=\"мет\", published=True)".into();
    }
    t.h.step();
    t.h.get_by_label(crate::t("▶ Выполнить", "▶ Run")).click();
    t.h.step();
    settle(&mut t);
    assert_eq!(t.h.state().ide.orm.answer.as_ref().unwrap().rows.len(), 1);
    t.shot("orm-query");
    // One that changes data: a trial first.
    let ask = |t: &mut T, q: &str| {
        t.h.state_mut().ide.orm.query = q.into();
        t.h.step();
        t.h.get_by_label(crate::t("▶ Выполнить", "▶ Run")).click();
        t.h.step();
        settle(t);
        t.h.state().ide.orm.answer.clone().unwrap()
    };
    let a = ask(&mut t, "Article.objects.update(published=True)");
    assert!(a.changed == 3 && !a.kept);
    t.shot("orm-trial");
    assert_eq!(ask(&mut t, "Article.objects.filter(published=True).count()").text.unwrap(), "2");
    ask(&mut t, "Article.objects.update(published=True)");
    t.h.get_by_label(crate::t("Выполнить по-настоящему", "Do it for real")).click();
    t.h.step();
    settle(&mut t);
    assert!(t.h.state().ide.orm.answer.as_ref().unwrap().kept);
    assert_eq!(ask(&mut t, "Article.objects.filter(published=True).count()").text.unwrap(), "3");
    let a = ask(&mut t, "Article.objects.filter(nme=1)");
    assert!(a.error.unwrap().contains("Choices are"));
    // A new model by the form, then its migration.
    t.h.get_by_label(crate::t("+ Модель", "+ Model")).click();
    t.h.step();
    {
        let f = t.h.state_mut().ide.orm.form.as_mut().unwrap();
        assert_eq!((&f.what, f.app.as_str()), (&What::Model, "main"));
        f.name = "Tag".into();
        f.rows[0].name = "name".into();
    }
    t.h.step();
    t.shot("orm-form");
    t.h.get_by_label(crate::t("Записать", "Write")).click();
    t.h.step();
    settle(&mut t);
    assert!(t.h.state().ide.orm.form.is_none());
    let code = std::fs::read_to_string(dir.join("main/models.py")).unwrap();
    assert!(code.contains("class Tag(models.Model):"), "{code}");
    // (And a required field, for the question.)
    std::fs::write(dir.join("main/models.py"), code.replace("    text = ", "    views = models.IntegerField()\n    text = ")).unwrap();
    t.wait_long(|h| h.state().ide.orm.models().iter().any(|m| m.fields.iter().any(|f| f.name == "views")));
    settle(&mut t);
    let mig = |t: &mut T| {
        t.h.step();
        t.wait_long(|h| h.state().ide.orm.migration.as_ref().is_some_and(|m| m.ready));
        // (The dialog finds its place in a few frames.)
        for _ in 0..40 {
            t.h.step();
        }
    };
    t.h.get_by_label(crate::t("Миграции", "Migrations")).click();
    t.h.step();
    mig(&mut t);
    assert!(t.h.state().ide.orm.migration.as_ref().unwrap().question.is_some());
    t.shot("orm-question");
    t.h.get_by_role(egui::accesskit::Role::TextInput).focus();
    t.h.step();
    t.text("0");
    t.key(NO, Key::Enter);
    mig(&mut t);
    assert!(t.h.state().ide.orm.migration.as_ref().unwrap().new.as_ref().unwrap().contains("Create model Tag"));
    t.shot("orm-migration");
    t.h.get_by_label(crate::t("Записать и посмотреть SQL", "Write it and see the SQL")).click();
    t.wait_long(|h| h.state().ide.orm.migration.as_ref().unwrap().new.is_none());
    mig(&mut t);
    t.shot("orm-sql");
    t.h.get_by_label(crate::t("Применить к базе", "Apply to the database")).click();
    t.h.step();
    t.wait_long(|h| h.state().ide.task.as_ref().is_some_and(|j| j.done.is_some()));
    assert_eq!(t.h.state().ide.task.as_ref().unwrap().done, Some(true));
    let a = ask(&mut t, "Tag.objects.count(), Article.objects.filter(views=0).count()");
    assert_eq!(a.rows.len(), 2, "{:?}", a.error);
    // And its release.
    t.key(C | Modifiers::SHIFT, Key::R);
    t.h.step();
    t.h.step();
    t.text("shop.example.com");
    for _ in 0..5 {
        t.h.step();
    }
    t.h.get_by_label(crate::t("Собрать", "Build")).click();
    t.wait_long(|h| h.state().ide.release.as_ref().unwrap().job.as_ref().is_some_and(|j| j.done.is_some()));
    let j = t.h.state().ide.release.as_ref().unwrap().job.as_ref().unwrap();
    assert_eq!(j.done, Some(true), "{}", j.lines.join("\n"));
    for _ in 0..5 {
        t.h.step();
    }
    t.shot("release-done");
    assert!(dir.join("release/shop.tar.gz").is_file());
}

/// A notebook with the project's models, pandas and pictures. Needs the
/// network.
#[test]
#[ignore]
fn real_notebook() {
    use crate::notebook::{Kind, Shown, State};
    let mut t = start("nbdj", "index.html");
    let p = crate::django::Plan { parent: t.dir.clone(), name: "shop".into(), python: "3.13".into(), admin_password: "x".into(), ..Default::default() };
    let mut steps = p.steps();
    steps.push(crate::proc::Step::run("pip", &p.dir(), crate::proc::find("uv").unwrap(), &["pip", "install", "--python", &crate::django::python_in(&p.dir().join(".venv")).to_string_lossy(), "pandas", "matplotlib"]));
    let mut j = crate::proc::Job::start("new", steps, &Default::default());
    while !j.poll() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(j.done, Some(true), "{:?}", j.lines);
    t.h.state_mut().open_for_test(&p.dir());
    t.h.step();
    let cells = [
        "for i in range(3):\n    Article.objects.create(title=f'Статья {i}', slug=f's{i}', category=Category.objects.get_or_create(name='Новости')[0])\nArticle.objects.all()",
        "Article.objects.values('category__name').annotate(n=Count('id'))",
        "a = Article.objects.first()\na",
        "import pandas as pd\ndf = pd.DataFrame(Article.objects.values('id', 'title'))\ndf",
        "import matplotlib.pyplot as plt\nplt.plot([1, 3, 2])\nplt.show()",
        "[x.title for x in Article.objects.all()]",
        "Article.objects.get(pk=100500)",
    ];
    {
        let a = t.h.state_mut();
        a.run_for_test(crate::keys::Cmd::NewNotebook);
        let nb = a.docs[a.active].nb.as_mut().unwrap();
        let mut next = 9000;
        for (i, c) in cells.iter().enumerate() {
            nb.insert(i, Kind::Code, &mut next);
            nb.cells[i].b = crate::buffer::Buffer::new(c);
            nb.cells[i].s = crate::syntax::Syntax::new(crate::syntax::Lang::Python, &nb.cells[i].b.rope);
        }
        nb.focus = 0;
    }
    t.h.run_steps(3);
    t.h.get_by_label(crate::t("Все", "All")).click();
    let nb = |h: &Harness<'static, App>, f: &dyn Fn(&crate::notebook::Notebook) -> bool| f(h.state().docs[h.state().active].nb.as_ref().unwrap());
    t.wait_long(|h| nb(h, &|n| !n.busy() && matches!(n.cells[6].state, State::Done { .. })));
    t.h.run_steps(5);
    t.shot("nb-django");
    for i in 0..7 {
        let a = t.h.state_mut();
        let ctx = egui::Context::default();
        let active = a.active;
        let c = &mut a.docs[active].nb.as_mut().unwrap().cells[i];
        let mut next = 20000 + i as u64 * 10;
        c.show_outputs(&ctx, &mut next);
        let text = |s: &Shown| if let Shown::Text { lines, .. } = s { lines.join("\n") } else { String::new() };
        let shown = c.shown.as_ref().unwrap();
        assert_eq!(shown.len(), 1, "{i}: {}", shown.iter().map(|s| text(&s.1)).collect::<String>());
        match (i, &shown[0].1) {
            (0, Shown::Table(x)) => assert!(x.rows.len() >= 3 && x.columns.contains(&"title".to_string()) && c.queried > 6),
            (1, Shown::Table(x)) => assert_eq!(x.columns, ["category__name", "n"]),
            (2, Shown::Table(x)) => assert!(x.rows.iter().any(|r| r[0].as_deref() == Some("title"))),
            (3, Shown::Table(x)) => assert_eq!(x.columns, ["", "id", "title"]),
            (4, Shown::Picture { bytes, .. }) => assert!(bytes.starts_with(b"\x89PNG")),
            (5, s) => assert!(text(s).contains("'Статья 2'"), "{}", text(s)),
            (6, s) => assert!(text(s).contains("DoesNotExist"), "{}", text(s)),
            _ => panic!("{i}: another kind of output"),
        }
    }
    for (i, name) in [(3, "nb-pandas"), (4, "nb-picture")] {
        let a = t.h.state_mut();
        let active = a.active;
        let nb = a.docs[active].nb.as_mut().unwrap();
        (nb.focus, nb.reveal, nb.cells[i].view.reveal) = (i, true, true);
        nb.cells[i].sql_open = true;
        t.h.run_steps(12);
        t.shot(name);
    }
    // A project that doesn't load: said so, and Python is there all the same.
    std::fs::write(p.dir().join("main/models.py"), "import nothing_like_this\n").unwrap();
    t.h.get_by_label(crate::t("Заново", "Restart")).click();
    t.h.step();
    t.wait_long(|h| nb(h, &|n| n.kernel.as_ref().is_some_and(|k| k.about.is_some())));
    t.h.run_steps(4);
    t.shot("nb-broken");
    assert!(nb(&t.h, &|n| n.kernel.as_ref().unwrap().about.as_ref().unwrap().error.as_ref().unwrap().contains("nothing_like_this")));
    // Closed, nothing of it is left running.
    let a = t.h.state_mut();
    let active = a.active;
    a.docs[active].nb.as_mut().unwrap().restart();
    std::thread::sleep(std::time::Duration::from_millis(400));
    let left = std::process::Command::new("pgrep").args(["-f", &format!("{}/shop/.venv", t.dir.display())]).output().unwrap();
    assert!(left.stdout.is_empty(), "{}", String::from_utf8_lossy(&left.stdout));
}

/// A whole project from the window, run and looked at. Needs the network.
#[test]
fn asks_of_docker() {
    use crate::django::{Db, docker::State};
    let mut t = start("asks-docker", "index.html");
    t.key(C | Modifiers::SHIFT, Key::N);
    t.wait_long(|h| h.state().ide.new.as_ref().is_some_and(|n| n.docker.is_some()));
    let server = crate::t("Сервер", "Server");
    let n = t.h.state_mut().ide.new.as_mut().unwrap();
    (n.docker, n.plan.engine) = (Some(State::Missing), None);
    n.plan.db = Db::Postgres;
    t.h.step();
    assert!(t.h.query_by_label("Dockerfile").is_none());
    t.h.get_by_label_contains("compose.yaml").click();
    t.h.step();
    t.h.step();
    t.shot("docker-missing");
    assert!(t.h.state().ide.new.as_ref().unwrap().plan.docker);
    assert!(t.h.query_by_label(State::Missing.words().0.as_str()).is_some());
    // Nothing to run a database in: its server is asked for.
    assert!(t.h.query_by_label(server).is_some());
}

/// VERSTAK_COMPOSE="uvx -q podman-compose", where there's no Docker;
/// VERSTAK_TEST_DB=sqlite|mysql, else PostgreSQL.
#[test]
#[ignore]
fn real_docker() {
    if std::env::var_os("VERSTAK_COMPOSE").is_none() {
        return;
    }
    use crate::django::Db;
    let (db, port) = match std::env::var("VERSTAK_TEST_DB").as_deref() {
        Ok("sqlite") => (Db::Sqlite, 8100),
        Ok("mysql") => (Db::Mysql, 8200),
        _ => (Db::Postgres, 8300),
    };
    let mut t = start(&format!("docker-{port}"), "index.html");
    t.key(C | Modifiers::SHIFT, Key::N);
    t.wait_long(|h| h.state().ide.new.as_ref().is_some_and(|n| !n.plan.python.is_empty() && n.docker.is_some()));
    {
        let p = &mut t.h.state_mut().ide.new.as_mut().unwrap().plan;
        p.name = "shop".into();
        p.admin_password = "secret-1".into();
        p.python = "3.14".into();
        (p.docker, p.db) = (true, db);
    }
    t.h.step();
    t.h.step();
    t.shot("docker-new");
    t.h.get_by_label(crate::t("Создать проект", "Create the project")).click();
    t.h.step();
    t.wait_long(|h| h.state().ide.new.as_ref().unwrap().job.as_ref().is_some_and(|j| j.done.is_some()));
    t.shot("docker-made");
    {
        let j = t.h.state().ide.new.as_ref().unwrap().job.as_ref().unwrap();
        assert_eq!(j.done, Some(true), "{}", j.lines.join("\n"));
    }
    t.h.get_by_label(crate::t("Открыть проект", "Open the project")).click();
    t.h.step();
    t.h.step();
    t.h.state_mut().ide.no_window();
    t.h.state_mut().ide.port = port.to_string();
    let get = |u: &str| ureq::get(u).call().map(|mut r| r.body_mut().read_to_string().unwrap());
    for docker in [true, true, false] {
        t.h.state_mut().ide.in_docker = docker;
        t.key(NO, Key::F5);
        t.h.step();
        // (The second time over a running one: a restart.)
        t.wait_long(|h| h.state().ide.url.is_some() || h.state().ide.server.as_ref().is_some_and(|s| s.done.is_some()));
        let lines = t.h.state().ide.server.as_ref().unwrap().lines.join("\n");
        let url = t.h.state().ide.url.clone().unwrap_or_else(|| panic!("{lines}"));
        assert_eq!(lines.contains("web"), docker, "{lines}");
        // (The same database either way.)
        assert!(get(&url).unwrap().contains("Проект работает"), "{lines}");
        t.shot(if docker { "docker-site" } else { "docker-local" });
    }
    t.key(Modifiers::SHIFT, Key::F5);
    t.wait_long(|h| !h.state().ide.running());
    t.h.state_mut().ide.in_docker = true;
    t.key(NO, Key::F5);
    t.wait_long(|h| h.state().ide.url.is_some());
    let url = t.h.state().ide.url.clone().unwrap();
    t.key(Modifiers::SHIFT, Key::F5);
    t.wait_long(|h| !h.state().ide.running());
    assert!(get(&url).is_err(), "the container has stopped");
    let v = std::env::var("VERSTAK_COMPOSE").unwrap();
    let dir = t.dir.join("shop");
    let sh = |line: &str, dir: &std::path::Path| std::process::Command::new("sh").args(["-c", line]).current_dir(dir).env("COMPOSE", &v).env("SITE_PORT", (port + 50).to_string()).status().unwrap().success();
    assert!(sh(&format!("{v} down -v"), &dir));
    // Another user: a clone, one command, no venv.
    let to = t.dir.join("clone");
    std::fs::create_dir_all(&to).unwrap();
    assert!(sh("tar c --exclude=.venv --exclude=.env --exclude=db.sqlite3 . | tar x -C ../clone", &dir));
    assert!(sh("python3 bootstrap.py --docker > log 2>&1 & echo", &to));
    let url = format!("http://127.0.0.1:{}/admin/login/", port + 50);
    let up = (0..180).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(500));
        get(&url).is_ok()
    });
    let log = std::fs::read_to_string(to.join("log")).unwrap();
    assert!(sh(&format!("{v} down -v"), &to));
    assert!(up && !to.join(".venv").exists(), "{log}");
    // What the containers made is the user's own.
    std::fs::remove_dir_all(&t.dir).unwrap();
}

#[test]
#[ignore]
fn real_new_project() {
    let mut t = start("django", "index.html");
    t.key(C | Modifiers::SHIFT, Key::N);
    t.wait_long(|h| h.state().ide.new.as_ref().is_some_and(|n| !n.plan.python.is_empty()));
    t.shot("new");
    let parent = t.dir.clone();
    {
        let p = &mut t.h.state_mut().ide.new.as_mut().unwrap().plan;
        assert_eq!(p.parent, parent);
        p.name = "shop".into();
        p.admin_password = "secret-1".into();
        p.extras = p.extras.iter().enumerate().map(|(i, _)| i == 3).collect();
    }
    t.h.step();
    t.h.get_by_label(crate::t("Создать проект", "Create the project")).click();
    t.h.step();
    t.wait_long(|h| h.state().ide.new.as_ref().unwrap().job.as_ref().is_some_and(|j| j.at >= 2));
    t.shot("making");
    t.wait_long(|h| h.state().ide.new.as_ref().unwrap().job.as_ref().unwrap().done.is_some());
    t.shot("made");
    t.h.get_by_label(crate::t("Открыть проект", "Open the project")).click();
    t.h.step();
    t.h.step();
    assert!(t.body().contains("class Article"));
    // (The files are shown first; running and packages are a panel away.)
    t.h.get_by_label("manage.py");
    t.key(C | Modifiers::SHIFT, Key::D);
    t.wait_long(|h| !h.state().ide.packages.is_empty());
    // The site answers.
    t.h.state_mut().ide.no_window();
    t.key(NO, Key::F5);
    t.wait_long(|h| h.state().ide.url.is_some());
    let url = t.h.state().ide.url.clone().unwrap();
    let get = |u: &str| ureq::get(u).call().map(|mut r| r.body_mut().read_to_string().unwrap());
    assert!(get(&url).unwrap().contains("Проект работает"));
    assert!(get(&format!("{url}static/site.css")).unwrap().contains("header"));
    t.wait_long(|h| h.state().ide.server.as_ref().unwrap().lines.iter().any(|l| l.contains("GET / ")));
    t.shot("site");
    // The shell in the terminal is the project's Python.
    t.key(C, Key::Backtick);
    t.text("python -c 'import django, sys; print(\"dj\", django.VERSION[0], sys.prefix)'");
    t.key(NO, Key::Enter);
    t.wait_long(|h| h.state().ide.term.as_ref().unwrap().text().lines().any(|l| l.starts_with("dj ")));
    let text = t.h.state().ide.term.as_ref().unwrap().text();
    assert!(text.contains("shop/.venv"), "{text}");
    t.shot("terminal");
    t.key(Modifiers::SHIFT, Key::F5);
    t.wait_long(|h| !h.state().ide.running());
    assert!(get(&url).is_err(), "nothing is left on the port");
    // Nor after the window is closed with the site running.
    t.key(NO, Key::F5);
    t.wait_long(|h| h.state().ide.url.is_some());
    let url = t.h.state().ide.url.clone().unwrap();
    assert!(get(&url).is_ok());
    eframe::App::on_exit(t.h.state_mut(), None);
    std::thread::sleep(std::time::Duration::from_millis(700));
    assert!(get(&url).is_err(), "the site ends with the window");
}

#[test]
fn code_from_the_project() {
    let mut t = start("code", "templates/shop/home.html");
    t.wait(|h| h.state().assist.facts.models.len() > 2);
    let hints = |t: &T| t.h.state().assist.labels();
    t.key(C, Key::End);
    t.text("{% fo");
    assert_eq!(hints(&t)[0], "for");
    t.shot("code-tag");
    t.key(NO, Key::Enter);
    assert!(t.body().ends_with("{% for  %}{% endfor %}"), "{}", t.body());
    t.text("a in art");
    assert_eq!(hints(&t), ["articles"]);
    t.key(NO, Key::Tab);
    assert!(t.body().ends_with("{% for a in articles %}{% endfor %}"), "{}", t.body());
    for _ in 0.." %}".len() {
        t.key(NO, Key::ArrowRight);
    }
    t.text("{{ a.");
    assert!(hints(&t).contains(&"title".to_string()), "{:?}", hints(&t));
    // Esc puts the list away, the text and its caret stay.
    t.key(NO, Key::Escape);
    assert!(hints(&t).is_empty());
    t.text("tit");
    t.key(NO, Key::ArrowDown);
    t.key(NO, Key::Enter);
    assert!(t.body().contains("{{ a.title{%"), "{}", t.body());
    // Emmet still has its Tab.
    t.key(C, Key::End);
    t.text("\n");
    t.text("ul>li");
    t.key(NO, Key::Tab);
    assert!(t.body().contains("<ul>\n  <li></li>\n</ul>"), "{}", t.body());
    // Python: lookups, page names; F12 on a template's name opens it.
    let site = t.dir.join("site");
    t.h.state_mut().open(&site.join("shop/views.py"));
    t.h.step();
    t.key(C, Key::End);
    t.text("x = Article.objects.filter(author__na");
    assert_eq!(hints(&t)[0], "name");
    t.shot("code-lookup");
    t.key(NO, Key::Enter);
    assert!(t.body().contains("filter(author__name=)"), "{}", t.body());
    let byte = t.body().find("shop/home").unwrap();
    t.h.state_mut().docs[1].b.set_caret(crate::buffer::Caret::at(byte + 2));
    t.key(NO, Key::F12);
    t.h.step();
    let name = |t: &T| t.h.state().docs[t.h.state().active].path.clone().unwrap();
    assert!(name(&t).ends_with("shop/home.html"));
    t.key(Modifiers::COMMAND | Modifiers::ALT, Key::ArrowLeft);
    assert!(name(&t).ends_with("views.py"));
}

/// The servers installed as the button does it, on a real project.
#[test]
#[ignore = "network"]
fn real_code() {
    use crate::lsp::Kind;
    let mut t = start("code-real", "shop/views.py");
    let site = t.dir.join("site");
    let sh = |a: &[&str]| assert!(std::process::Command::new("uv").args(a).current_dir(&site).status().unwrap().success());
    sh(&["venv", "-q", "--clear", ".venv"]);
    sh(&["pip", "install", "-q", "--python", crate::django::python_in(&site.join(".venv")).to_str().unwrap(), "django"]);
    let tools = std::env::var_os("VERSTAK_TEST_TOOLS").map(PathBuf::from).unwrap_or(t.dir.join("tools"));
    unsafe { std::env::set_var("VERSTAK_TOOLS", &tools) };
    t.wait_long(|h| h.state().ide.project.python.is_some());
    if !tools.join("installed.txt").is_file() {
        for _ in 0..3 {
            t.h.step();
        }
        t.shot("code-offer");
        t.h.get_by_label("Установить").click();
        t.wait_long(|h| h.state().ide.task.as_ref().is_some_and(|x| x.done.is_some()));
        assert_eq!(t.h.state().ide.task.as_ref().unwrap().done, Some(true), "{:?}", t.h.state().ide.task.as_ref().unwrap().lines);
    }
    t.h.state_mut().ide.tab = None;
    t.wait_long(|h| h.state().assist.ready(Kind::Ty) && h.state().assist.ready(Kind::Ruff));
    let hints = |t: &T| t.h.state().assist.labels();
    let wrong = |h: &Harness<'static, App>| {
        let mut v: Vec<String> = h.state().assist.wrong.values().flat_map(|w| w.values().flatten()).map(|w| w.code.clone()).collect();
        v.sort();
        v
    };
    let put = |t: &mut T, before: &str| {
        let s = t.body();
        let at = s[..s.find(before).unwrap()].chars().count();
        let a = t.h.state_mut();
        let i = a.active;
        a.docs[i].b.set_caret(crate::buffer::Caret::at(at));
        t.h.step();
    };
    // Hints: a model's fields first, and what leads to it from others.
    put(&mut t, "    return");
    t.text("\n");
    t.key(NO, Key::ArrowUp);
    t.text("    who.");
    t.wait(|h| h.state().assist.labels().contains(&"articles".to_string()));
    assert_eq!(hints(&t)[..4].iter().map(String::as_str).collect::<Vec<_>>(), ["name", "articles", "id", "pk"], "{:?}", hints(&t));
    t.key(NO, Key::ArrowDown);
    t.shot("code-members");
    t.key(NO, Key::ArrowUp);
    t.text("artic");
    // (By hand in the middle of the word: the same.)
    t.key(NO, Key::Escape);
    assert!(hints(&t).is_empty());
    t.key(C, Key::Space);
    t.wait(|h| h.state().assist.labels().first().is_some_and(|l| l == "articles"));
    for _ in 0..30 {
        t.h.step();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(hints(&t)[0], "articles");
    t.key(NO, Key::Enter);
    t.text(".fil");
    t.wait(|h| h.state().assist.labels().first().is_some_and(|l| l == "filter"));
    t.key(NO, Key::Enter);
    t.text("(tit");
    t.wait(|h| h.state().assist.labels().first().is_some_and(|l| l == "title"));
    t.key(NO, Key::Enter);
    t.text("\"x\")");
    t.key(NO, Key::Enter);
    assert!(t.body().contains("who.articles.filter(title=\"x\")\n"), "{}", t.body());
    // Wrong: a mistyped name; not wrong: what Django makes.
    t.text("who.nam");
    t.key(NO, Key::Escape);
    t.wait_long(|h| wrong(h).iter().any(|c| c == "missing-attribute"));
    assert_eq!(wrong(&t.h), ["missing-attribute"], "`who.articles` isn't one of them");
    t.text("e");
    let clean = t.body();
    t.text("\n    import os");
    t.key(NO, Key::Escape);
    t.wait_long(|h| wrong(h) == ["F401"]);
    t.key(NO, Key::F8);
    for _ in 0..5 {
        t.h.step();
    }
    t.shot("code-wrong");
    // Fixed by the first of the fixes.
    t.key(Modifiers::ALT, Key::Enter);
    t.wait(|h| h.query_by_label_contains("Remove unused import").is_some());
    t.shot("code-fixes");
    t.key(NO, Key::Enter);
    t.wait_long(|h| wrong(h).is_empty());
    assert_eq!(t.body(), clean, "the line is gone, the rest is as it was");
    // Formatted on saving, then saved.
    t.h.state_mut().settings.format_on_save = true;
    t.key(C, Key::End);
    t.text("x = {  'a':1 }");
    t.key(NO, Key::Escape);
    t.key(C, Key::S);
    let f = site.join("shop/views.py");
    t.wait(|_| std::fs::read_to_string(&f).unwrap().contains("x = {\"a\": 1}"));
    assert!(!t.h.state().docs[t.h.state().active].dirty());
    // The definition, back, uses, a new name everywhere.
    put(&mut t, "rticle.objects");
    t.key(NO, Key::F12);
    let name = |h: &Harness<'static, App>| h.state().docs[h.state().active].path.clone().unwrap();
    t.wait(|h| name(h).ends_with("models.py"));
    assert_eq!(t.h.state().docs[t.h.state().active].b.place().0, 7);
    t.key(Modifiers::SHIFT, Key::F12);
    t.wait(|h| h.query_by_label_contains("import Article").is_some());
    t.shot("code-uses");
    t.key(NO, Key::F2);
    t.h.step();
    t.text("Post");
    t.key(NO, Key::Enter);
    t.wait(|h| h.state().docs.iter().any(|d| d.b.rope.to_string().contains("class Post(")));
    let views = t.h.state().docs.iter().find(|d| d.path.as_ref().unwrap().ends_with("views.py")).unwrap().b.rope.to_string();
    assert!(views.contains("import Post, Author") && views.contains("Post.objects.first") && !views.contains("Article"), "{views}");
    // What a thing is, under the pointer; a call's arguments.
    t.h.state_mut().open(&f);
    put(&mut t, "    return");
    t.text("\n");
    t.key(NO, Key::ArrowUp);
    t.text("    render(");
    t.wait(|h| h.state().assist.told().1.is_some_and(|s| s.contains("template_name")));
    t.shot("code-call");
    // CSS and JavaScript.
    t.h.state_mut().open(&site.join("style.css"));
    t.wait_long(|h| h.state().assist.ready(Kind::Css));
    put(&mut t, " }");
    t.text("; align-it");
    t.wait(|h| h.state().assist.labels().first().is_some_and(|l| l == "align-items"));
    t.shot("code-css");
    t.key(NO, Key::Enter);
    assert!(t.body().contains("; align-items: "), "{}", t.body());
    t.h.state_mut().open(&site.join("src/app.ts"));
    t.wait_long(|h| h.state().assist.ready(Kind::Ts));
    t.key(C, Key::End);
    t.text("document.querySel");
    t.wait_long(|h| h.state().assist.labels().first().is_some_and(|l| l == "querySelector"));
    t.key(NO, Key::Enter);
    t.text("(1)");
    t.wait_long(|h| wrong(h).iter().any(|c| c == "2769" || c == "2345"));
    t.shot("code-ts");
    // HTML.
    t.h.state_mut().open(&site.join("index.html"));
    t.wait_long(|h| h.state().assist.ready(Kind::Html));
    put(&mut t, " id=\"main\"");
    t.text(" onmouseo");
    t.wait(|h| h.state().assist.labels().first().is_some_and(|l| l.starts_with("onmouseo")));
    // A notebook: the models are known in its cells.
    t.key(Modifiers::COMMAND | Modifiers::ALT, Key::N);
    t.h.step();
    t.text("Author.objects.ge");
    t.wait(|h| h.state().assist.labels().first().is_some_and(|l| l == "get"));
    t.shot("code-cell");
    // Nothing is left running.
    let end = t.dir.clone();
    drop(t);
    std::thread::sleep(std::time::Duration::from_millis(300));
    let left = std::process::Command::new("pgrep").args(["-P", &std::process::id().to_string(), "-l"]).output().unwrap();
    assert!(left.stdout.is_empty(), "{} {}", end.display(), String::from_utf8_lossy(&left.stdout));
}

/// A computer without uv: said in the wizard, with a button for it.
#[test]
fn offers_uv() {
    let mut t = start("uv", "index.html");
    t.key(C | Modifiers::SHIFT, Key::N);
    let n = t.h.state_mut().ide.new.as_mut().unwrap();
    n.without_uv();
    t.h.step();
    t.h.step();
    t.shot("no-uv");
    t.h.get_by_label(crate::t("Скачать установщик Python (uv, 20 МБ)", "Download the Python installer (uv, 20 MB)"));
}

/// The tree opens down to the file shown; what the user folds stays folded.
#[test]
fn tree_follows_the_file() {
    let mut t = start("tree", "index.html");
    let name = "app.ts";
    let rows = |t: &T| t.h.query_all_by_label(name).count();
    let was = rows(&t);
    let f = t.dir.join("site/src/app.ts").canonicalize().unwrap();
    t.h.state_mut().open_file_for_test(&f);
    t.h.step();
    t.h.step();
    t.shot("tree");
    // (In the tree and on its tab.)
    assert!(rows(&t) >= was + 2, "{} {was}", rows(&t));
    let open = rows(&t);
    t.h.get_by_label("src").click();
    t.h.step();
    t.h.step();
    t.h.step();
    assert_eq!(rows(&t), open - 1);
}

/// With nothing open: files are chosen in the system's own window, not in
/// the list of names.
#[test]
fn welcome_opens_files_by_the_system() {
    let mut t = start("welcome", "index.html");
    t.key(C, Key::W);
    t.h.step();
    t.h.step();
    t.shot("welcome");
    assert!(t.h.state().docs.is_empty());
    t.h.get_by_label_contains(crate::t("Открыть файл…", "Open a file…"));
    assert!(t.h.query_by_label_contains(crate::t("Найти файл проекта по имени", "Find a project's file by name")).is_none());
}

const LONG_PY: &str = "class Shop:\n    def first(self):\n        return 1\n\n    def second(self, value):\n";

fn long_py(t: &mut T) -> PathBuf {
    let f = t.dir.join("site/long.py");
    let body: String = (0..200).map(|i| format!("        value = value + {i}\n")).collect();
    std::fs::write(&f, format!("{LONG_PY}{body}\n\nafter = 1\n")).unwrap();
    t.h.state_mut().open_file_for_test(&f.canonicalize().unwrap());
    for _ in 0..4 {
        t.h.step();
    }
    f
}

impl T {
    fn button(&mut self, pos: egui::Pos2, button: egui::PointerButton, pressed: bool, modifiers: Modifiers) {
        self.h.input_mut().events.push(Event::ModifiersChanged(modifiers));
        self.event(Event::PointerMoved(pos));
        self.event(Event::PointerButton { pos, button, pressed, modifiers });
    }
    fn wheel(&mut self, y: f32, modifiers: Modifiers) {
        self.h.input_mut().events.push(Event::ModifiersChanged(modifiers));
        self.event(Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: egui::vec2(0.0, y), phase: egui::TouchPhase::Move, modifiers });
        for _ in 0..30 {
            self.h.step();
        }
    }
    fn picked(&self) -> String {
        let b = &self.h.state().docs[self.h.state().active].b;
        b.slice(b.caret().range())
    }
    fn caret_at(&mut self, at: usize) {
        let a = self.h.state_mut();
        let k = a.active;
        a.docs[k].b.set_caret(crate::buffer::Caret::at(at));
        a.docs[k].view.reveal = true;
        for _ in 0..3 {
            self.h.step();
        }
    }
    /// Where a place of the text is on the screen (by putting the caret there).
    fn at(&mut self, at: usize) -> egui::Pos2 {
        self.caret_at(at);
        let a = self.h.state();
        a.docs[a.active].view.caret_at.unwrap().center()
    }
}

const LEFT: egui::PointerButton = egui::PointerButton::Primary;

#[test]
fn wheel_while_picking_and_lines_on_top() {
    let mut t = start("wheel", "index.html");
    long_py(&mut t);
    let from = t.at(0);
    t.button(from, LEFT, true, NO);
    t.event(Event::PointerMoved(from + egui::vec2(60.0, 200.0)));
    t.h.step();
    let n = t.picked().lines().count();
    assert!((5..40).contains(&n), "{n}");
    // The button's held: the wheel goes on, and so does the pick.
    t.wheel(-10.0, NO);
    let more = t.picked().lines().count();
    assert!(more > n + 8, "{n} {more}");
    let end = from + egui::vec2(60.0, 200.0);
    t.button(end, LEFT, false, NO);
    t.shot("picked-by-wheel");
    // What the top line is in stays: the class and its method.
    assert_eq!(t.h.state().docs[1].view.kept(), [0, 4]);
    // Held past the lower edge: it comes by itself.
    t.button(end, LEFT, true, NO);
    t.event(Event::PointerMoved(egui::pos2(end.x, 749.0)));
    for _ in 0..40 {
        t.h.step();
    }
    let by_edge = t.picked().lines().count();
    assert!(by_edge > 28, "{by_edge}");
    t.button(egui::pos2(end.x, 749.0), LEFT, false, NO);
    // A click on a line on top goes to it.
    let r = t.h.state().docs[1].view.kept_at(1);
    t.button(r, LEFT, true, NO);
    t.button(r, LEFT, false, NO);
    let b = &t.h.state().docs[1].b;
    assert_eq!(b.line_of(b.caret().head), 4);
    // Ctrl and the wheel: the font.
    let was = t.h.state().settings.font;
    t.event(Event::PointerMoved(end));
    t.wheel(3.0, C);
    assert!(t.h.state().settings.font > was);
}

#[test]
fn picks_columns_carries_and_numbers() {
    let mut t = start("picks", "index.html");
    let f = t.dir.join("site/a.txt");
    std::fs::write(&f, "one two\nsix ten\nab\nred sky\n").unwrap();
    t.h.state_mut().open_file_for_test(&f.canonicalize().unwrap());
    t.h.step();
    // Alt: columns, the short line left out.
    let (a, z) = (t.at(4), t.at(19 + 7));
    t.button(a, LEFT, true, Modifiers::ALT);
    t.event(Event::PointerMoved(a + (z - a) / 2.0));
    t.event(Event::PointerMoved(z));
    t.h.step();
    t.button(z, LEFT, false, Modifiers::ALT);
    t.event(Event::ModifiersChanged(NO));
    t.shot("columns");
    let b = &t.h.state().docs[1].b;
    let v: Vec<String> = b.carets.iter().map(|c| b.slice(c.range())).collect();
    assert_eq!(v, ["two", "ten", "sky"]);
    t.text("X");
    assert_eq!(t.body(), "one X\nsix X\nab\nred X\n");
    t.key(C, Key::Z);
    assert_eq!(t.body(), "one two\nsix ten\nab\nred sky\n");
    // A word carried to another line; a click on it is only a caret.
    let (word, to) = (t.at(1), t.at(16));
    for pressed in [true, false, true, false] {
        t.button(word, LEFT, pressed, NO);
    }
    assert_eq!(t.picked(), "one");
    std::thread::sleep(std::time::Duration::from_millis(20));
    for _ in 0..40 {
        t.h.step();
    }
    t.button(word, LEFT, true, NO);
    t.event(Event::PointerMoved(word + (to - word) / 2.0));
    t.event(Event::PointerMoved(to));
    t.h.step();
    t.shot("carried");
    t.button(to, LEFT, false, NO);
    t.h.step();
    assert_eq!(t.body(), " two\nsix ten\noneab\nred sky\n");
    assert_eq!(t.picked(), "one");
    // The numbers pick lines.
    let y = t.at(1);
    let x = t.h.state().docs[1].view.numbers_x();
    t.button(egui::pos2(x, y.y), LEFT, true, NO);
    assert_eq!(t.picked(), " two\n");
    let y = y.y + 25.0;
    t.event(Event::PointerMoved(egui::pos2(x, y)));
    t.h.step();
    t.button(egui::pos2(x, y), LEFT, false, NO);
    assert_eq!(t.picked(), " two\nsix ten\n");
}

#[test]
fn text_menu() {
    let mut t = start("menu", "index.html");
    let f = long_py(&mut t);
    // On a word: the caret comes; its other places are lit.
    let at = t.at(LONG_PY.find("value").unwrap() + 2);
    t.button(at, egui::PointerButton::Secondary, true, NO);
    t.button(at, egui::PointerButton::Secondary, false, NO);
    t.h.step();
    t.h.step();
    t.shot("text-menu");
    t.h.get_by_label_contains(crate::t("Перейти к определению", "Go to the definition"));
    t.h.get_by_label_contains(crate::t("Выделить всё", "Select all")).click();
    t.h.step();
    t.h.step();
    assert_eq!(t.picked(), t.body());
    assert!(t.body().len() > 1000 && f.is_file());
    // Cut, inside what's picked: it stays picked.
    t.caret_at(6);
    let at = t.at(6);
    for pressed in [true, false, true, false] {
        t.button(at, LEFT, pressed, NO);
    }
    assert_eq!(t.picked(), "Shop");
    let within = at + egui::vec2(12.0, 0.0);
    t.button(within, egui::PointerButton::Secondary, true, NO);
    t.button(within, egui::PointerButton::Secondary, false, NO);
    t.h.step();
    assert_eq!(t.picked(), "Shop");
    t.h.get_by_label_contains(crate::t("Вырезать", "Cut")).click();
    for _ in 0..3 {
        t.h.step();
    }
    assert!(t.body().starts_with("class :"), "{}", &t.body()[..20]);
    // A resting caret: the word's places.
    t.caret_at(t.body().find("value").unwrap() + 1);
    for _ in 0..60 {
        t.h.step();
    }
    t.shot("same-words");
    assert_eq!(t.h.state().docs[1].view.same_count(), 401);
}

/// A cell gives the wheel to the notebook while it's picked in.
#[test]
fn cells_menu_and_wheel() {
    let mut t = start("cells", "index.html");
    let f = t.dir.join("site/n.ipynb");
    let lines: Vec<String> = (0..80).map(|i| format!("a{i} = {i}\n")).collect();
    std::fs::write(&f, serde_json::json!({"nbformat": 4, "nbformat_minor": 5, "metadata": {}, "cells": [{"cell_type": "code", "id": "x", "metadata": {}, "execution_count": null, "outputs": [], "source": lines}]}).to_string()).unwrap();
    t.h.state_mut().open_file_for_test(&f.canonicalize().unwrap());
    for _ in 0..4 {
        t.h.step();
    }
    let caret = |t: &T| {
        let a = t.h.state();
        let n = a.docs[a.active].nb.as_ref().unwrap();
        (n.cell().b.slice(n.cell().b.caret().range()).lines().count(), n.cell().view.caret_at)
    };
    t.shot("cell");
    let from = caret(&t).1.unwrap().center() + egui::vec2(10.0, 0.0);
    t.button(from, LEFT, true, NO);
    let to = from + egui::vec2(20.0, 100.0);
    t.event(Event::PointerMoved(to));
    t.h.step();
    let n = caret(&t).0;
    t.wheel(-8.0, NO);
    let more = caret(&t).0;
    assert!(n >= 4 && more > n + 6, "{n} {more}");
    t.button(to, LEFT, false, NO);
    t.button(to, egui::PointerButton::Secondary, true, NO);
    t.button(to, egui::PointerButton::Secondary, false, NO);
    t.h.step();
    t.h.step();
    t.shot("cell-menu");
    t.h.get_by_label_contains(crate::t("Вырезать", "Cut"));
}

/// Waits until git has been asked and has answered.
fn git_rest(t: &mut T) {
    t.h.state_mut().git.soon();
    t.wait_long(|h| h.state().git.settled());
    t.h.step();
}

fn git_files(t: &T) -> Vec<String> {
    t.h.state().git.repo().map(|s| s.files.iter().map(|f| f.path.clone()).collect()).unwrap_or_default()
}

fn git_message(t: &mut T, m: &str) {
    t.h.state_mut().git.message = m.into();
    t.h.step();
}

#[test]
fn git_from_nothing_to_history() {
    crate::git::for_tests();
    let mut t = start("git1", "index.html");
    t.key(C | Modifiers::SHIFT, Key::G);
    git_rest(&mut t);
    t.shot("git-none");
    t.h.get_by_label(crate::t("Создать репозиторий", "Create a repository")).click();
    t.h.step();
    git_rest(&mut t);
    assert_eq!(git_files(&t).len(), 5, "{:?}", git_files(&t));
    // Everything, with Ctrl+Enter from the message's field.
    git_message(&mut t, "Начало");
    t.h.ctx.memory_mut(|m| m.request_focus(egui::Id::new("commit message")));
    t.h.step();
    t.key(C, Key::Enter);
    t.wait_long(|h| h.state().git.repo().is_some_and(|s| s.log.len() == 1));
    git_rest(&mut t);
    assert_eq!((git_files(&t), t.h.state().git.message.as_str()), (vec![], ""));

    // Typed, not saved: signs by the text; the tree and the list after saving.
    t.h.state_mut().refocus_for_test();
    t.h.step();
    t.text("<!-- верх -->");
    t.key(NO, Key::Enter);
    t.wait_long(|h| !h.state().docs[0].since.hunks.is_empty());
    let text = t.body().replace("<h1>Привет</h1>", "<h1>Здравствуйте</h1>").replace("  <title>Верстак</title>\n", "");
    std::fs::write(t.dir.join("site/index.html"), &text).unwrap();
    std::fs::write(t.dir.join("site/.env"), "SECRET=1").unwrap();
    std::fs::write(t.dir.join("site/новый.py"), "x = 1\n").unwrap();
    std::fs::remove_file(t.dir.join("site/package.json")).unwrap();
    while t.h.state().docs[0].dirty() {
        t.key(C, Key::Z);
    }
    t.h.state_mut().check_disk();
    git_rest(&mut t);
    t.wait_long(|h| h.state().docs[0].since.hunks.len() == 3);
    assert_eq!(git_files(&t), ["index.html", "package.json", "новый.py"], "(.env is left out by the made .gitignore)");
    t.shot("git-changes");

    // Only what's ticked goes in.
    t.h.get_by_label(&format!("{}: index.html", crate::t("В коммит", "To the commit"))).click();
    t.h.step();
    git_rest(&mut t);
    git_message(&mut t, "Приветствие\n\nи верх");
    t.h.get_by_label(&format!("{} (1)", crate::t("Закоммитить", "Commit"))).click();
    t.h.step();
    t.wait_long(|h| h.state().git.repo().is_some_and(|s| s.log.len() == 2));
    git_rest(&mut t);
    assert_eq!(git_files(&t), ["package.json", "новый.py"]);
    t.wait_long(|h| h.state().docs[0].since.hunks.is_empty());

    // The history: a commit's files, one of them compared.
    t.h.get_by_label("Приветствие").click();
    t.h.step();
    // (Not the tab's name, nor the status line's.)
    let row = |h: &Harness<'static, App>| h.query_all_by_label("index.html").map(|n| n.rect().center()).find(|c| c.x < 250.0 && c.y < 700.0);
    t.wait_long(|h| row(h).is_some());
    let at = row(&t.h).unwrap();
    t.h.hover_at(at);
    t.h.drag_at(at);
    t.h.step();
    t.h.drop_at(at);
    t.h.step();
    t.wait_long(|h| h.state().docs.iter().any(|d| d.cmp.as_ref().is_some_and(|c| c.ready())));
    for _ in 0..3 {
        t.h.step();
    }
    let a = t.h.state().active;
    let [old, new] = t.h.state().docs[a].cmp.as_ref().unwrap().sides();
    assert!(old.contains("Привет</h1>") && new.contains("Здравствуйте") && new.starts_with("<!-- верх"));
    t.shot("git-compare");
    // It's no text: keys do nothing to it, and it's closed without a question.
    t.key(C, Key::S);
    t.key(C, Key::F);
    assert!(!t.h.state().find.open);
    t.key(C, Key::W);
    assert_eq!(t.h.state().docs.len(), 1);

    // The last one taken back, its message with it.
    t.h.state_mut().git_do_for_test("undo");
    t.wait_long(|h| h.state().git.repo().is_some_and(|s| s.log.len() == 1));
    git_rest(&mut t);
    assert_eq!(t.h.state().git.message, "Приветствие\n\nи верх");
    assert!(git_files(&t).contains(&"index.html".to_string()));

    // A file as it was: asked first.
    t.h.get_by_label("package.json").hover();
    t.h.step();
    t.h.step();
    t.h.get_by_label(&format!("{}: package.json", crate::t("Вернуть как было", "Restore"))).click();
    t.h.step();
    t.h.step();
    t.h.get_by_label(crate::t("Вернуть", "Restore")).click();
    t.h.step();
    t.wait_long(|h| h.state().git.repo().is_some_and(|s| !s.files.iter().any(|f| f.path == "package.json")));
    assert!(t.dir.join("site/package.json").exists());
}

#[test]
fn git_change_is_peeked_and_undone() {
    crate::git::for_tests();
    let mut t = start("git2", "index.html");
    let site = t.dir.join("site");
    for a in [&["init", "-q"][..], &["add", "-A"], &["commit", "-q", "-m", "one"]] {
        crate::git::run(&site, a).unwrap();
    }
    git_rest(&mut t);
    t.text("<!-- 1 -->");
    t.wait_long(|h| h.state().docs[0].since.hunks.first().is_some_and(|h| h.old.len() == 1));
    t.key(NO, Key::Home);
    // Its sign is by the text's left edge.
    let r = t.h.state().docs[0].view.caret_at.unwrap();
    let at = egui::pos2(r.left() - 3.0, r.center().y);
    t.h.hover_at(at);
    t.h.step();
    t.h.drag_at(at);
    t.h.step();
    t.h.drop_at(at);
    t.h.step();
    t.h.step();
    t.shot("git-peek");
    assert!(t.h.state().docs[0].b.caret().empty(), "the line isn't picked");
    t.h.get_by_label(crate::t("Вернуть как было", "Restore")).click();
    t.h.step();
    t.h.step();
    assert_eq!(t.body(), PAGE);
    t.key(C, Key::Z);
    assert_ne!(t.body(), PAGE);
    // To the change from below.
    t.key(C, Key::End);
    t.key(Modifiers::ALT, Key::F5);
    let b = &t.h.state().docs[0].b;
    assert_eq!(b.line_of(b.caret().head), 0);
}

#[test]
fn git_branches_conflicts_and_the_server() {
    crate::git::for_tests();
    let mut t = start("git3", "style.css");
    let (site, far) = (t.dir.join("site"), t.dir.join("far.git"));
    let git = |a: &[&str]| crate::git::run(&site, a).unwrap();
    crate::git::run(&t.dir, &["init", "-q", "--bare", "-b", "main", "far.git"]).unwrap();
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "one"]);
    t.key(C | Modifiers::SHIFT, Key::G);
    git_rest(&mut t);
    // A branch, by its menu's first item.
    t.h.state_mut().git_do_for_test("branch");
    t.h.step();
    t.h.step();
    t.text("синий фон");
    t.shot("git-branch");
    t.h.get_by_label(crate::t("Создать и перейти", "Create and switch")).click();
    t.h.step();
    git_rest(&mut t);
    assert_eq!(t.h.state().git.repo().unwrap().branch.as_deref(), Some("синий-фон"));
    // The same line changed on both; what isn't saved is saved with the commit.
    t.h.state_mut().refocus_for_test();
    t.h.step();
    t.key(C, Key::A);
    t.text("body { color: blue }");
    git_message(&mut t, "blue");
    t.h.state_mut().git_do_for_test("commit");
    t.wait_long(|h| h.state().git.repo().is_some_and(|s| s.log.len() == 2));
    t.h.state_mut().git_do_for_test("switch main");
    t.wait_long(|h| h.state().git.repo().is_some_and(|s| s.branch.as_deref() == Some("main")));
    t.wait_long(|h| h.state().docs[0].b.rope.to_string().contains("#fff"));
    std::fs::write(site.join("style.css"), "body { color: red }\n").unwrap();
    git(&["commit", "-qam", "red"]);
    git_rest(&mut t);
    t.h.state_mut().git_do_for_test("merge синий-фон");
    t.wait_long(|h| h.state().git.failed().is_some());
    git_rest(&mut t);
    t.wait_long(|h| h.state().docs[0].since.conflicts.len() == 1);
    t.h.step();
    t.shot("git-conflict");
    t.h.get_by_label_contains(crate::t("Нижнее", "The lower")).click();
    t.h.step();
    t.wait_long(|h| h.state().docs[0].since.conflicts.is_empty());
    assert_eq!(t.body().trim(), "body { color: blue }");
    t.h.step();
    t.h.get_by_label(crate::t("Отметить решённым", "Mark as settled")).click();
    t.h.step();
    git_rest(&mut t);
    assert!(t.h.state().git.message.contains("Merge branch"), "{}", t.h.state().git.message);
    t.h.state_mut().git_do_for_test("commit");
    t.wait_long(|h| h.state().git.repo().is_some_and(|s| s.doing.is_none() && s.log.len() == 4));
    git_rest(&mut t);
    // To the server, which isn't known yet.
    t.h.state_mut().git_do_for_test("push");
    t.h.step();
    t.h.step();
    t.text(far.to_str().unwrap());
    t.h.get_by_label(crate::t("Отправить", "Push")).click();
    t.h.step();
    t.wait_long(|h| h.state().git.repo().is_some_and(|s| s.upstream.is_some()));
    git_rest(&mut t);
    assert_eq!(t.h.state().git.failed(), None);
    assert!(t.h.state().git.repo().unwrap().log.iter().all(|c| !c.ours));
    // Another's commit comes from there.
    let other = t.dir.join("other");
    crate::git::run(&t.dir, &["clone", "-q", far.to_str().unwrap(), other.to_str().unwrap()]).unwrap();
    std::fs::write(other.join("style.css"), "body { color: green }\n").unwrap();
    crate::git::run(&other, &["commit", "-qam", "green"]).unwrap();
    crate::git::run(&other, &["push", "-q"]).unwrap();
    t.h.state_mut().git_do_for_test("fetch");
    t.wait_long(|h| h.state().git.repo().is_some_and(|s| s.behind == 1));
    t.shot("git-behind");
    // The branches from the status line, in a light look; a message ready.
    t.h.state_mut().settings.scheme = "github-light".into();
    let ctx = t.h.ctx.clone();
    t.h.state_mut().look_for_test(&ctx);
    std::fs::write(site.join("a.txt"), "x").unwrap();
    git_rest(&mut t);
    git_message(&mut t, "готово");
    t.h.get_by_label(&format!("{}: a.txt", crate::t("В коммит", "To the commit"))).click();
    t.h.step();
    git_rest(&mut t);
    let at = t.h.query_all_by_label_contains("main").map(|n| n.rect().center()).max_by(|a, b| a.y.total_cmp(&b.y)).unwrap();
    for down in [true, false] {
        t.h.hover_at(at);
        t.h.step();
        if down { t.h.drag_at(at) } else { t.h.drop_at(at) }
        t.h.step();
    }
    t.h.step();
    t.shot("git-menu");
    t.h.get_by_label("синий-фон ⏵");
    t.key(NO, Key::Escape);
    git(&["reset", "-q"]);
    std::fs::remove_file(site.join("a.txt")).unwrap();
    git_rest(&mut t);
    t.h.state_mut().git_do_for_test("pull");
    t.wait_long(|h| h.state().docs[0].b.rope.to_string().contains("green"));
    git_rest(&mut t);
    assert_eq!((t.h.state().git.failed(), t.h.state().git.repo().unwrap().behind), (None, 0));
}

#[test]
fn git_asks_whose_commits() {
    crate::git::for_tests();
    let mut t = start("git4", "index.html");
    let empty = t.dir.join("no-names");
    std::fs::write(&empty, "").unwrap();
    unsafe { std::env::set_var("GIT_CONFIG_GLOBAL", &empty) };
    let site = t.dir.join("site");
    crate::git::run(&site, &["init", "-q"]).unwrap();
    t.key(C | Modifiers::SHIFT, Key::G);
    git_rest(&mut t);
    t.shot("git-who");
    for (n, (hint, s)) in [("Имя", "Мария"), ("Почта", "m@example.com")].into_iter().enumerate() {
        let _ = hint;
        let r = t.h.query_all_by_role(egui::accesskit::Role::TextInput).nth(n).unwrap().rect().center();
        t.h.hover_at(r);
        t.h.drag_at(r);
        t.h.step();
        t.h.drop_at(r);
        t.h.step();
        t.text(s);
    }
    t.h.get_by_label(crate::t("Только для этого проекта", "For this project only")).click();
    t.h.step();
    t.h.get_by_label(crate::t("Запомнить", "Keep")).click();
    t.h.step();
    t.wait_long(|h| h.state().git.repo().is_some_and(|s| s.named));
    assert_eq!(crate::git::run(&site, &["config", "user.name"]).unwrap().trim(), "Мария");
    assert_eq!(std::fs::read_to_string(&empty).unwrap(), "");
    unsafe { std::env::remove_var("GIT_CONFIG_GLOBAL") };
}

const SHOP_TESTS: &str = "from django.test import TestCase, SimpleTestCase\n\nfrom main.views import broken\n\n\nclass PagesTest(TestCase):\n    def test_home(self):\n        self.assertEqual(self.client.get(\"/\").status_code, 200)\n\n    def test_nowhere(self):\n        \"\"\"\n        def test_quoted(self): ...\n        \"\"\"\n        print(\"слово теста\")\n        page = self.client.get(\"/nowhere/\")\n        self.assertEqual(page.status_code, 200)\n\n    def test_error(self):\n        broken()\n\n\nclass SumTest(SimpleTestCase):\n    def test_sum(self):\n        self.assertEqual(1 + 1, 2)\n";

/// Tests found, run whole, one by one and again; with the project's own Python.
fn tests_of_a_project(name: &str, pytest: bool) {

    use crate::django::testing::{At, St};
    use crate::keys::Cmd;
    let mut t = start(name, "index.html");
    let mut p = crate::django::Plan { parent: t.dir.clone(), name: "shop".into(), python: "3.13".into(), admin_password: "x".into(), git: false, ..Default::default() };
    p.extras = crate::django::EXTRAS.iter().map(|e| pytest && e.package == "pytest-django").collect();
    let mut j = crate::proc::Job::start("new", p.steps(), &Default::default());
    while !j.poll() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(j.done, Some(true), "{:?}", j.lines);
    let dir = p.dir().canonicalize().unwrap();
    let file = dir.join("main/tests.py");
    std::fs::write(&file, SHOP_TESTS).unwrap();
    let views = std::fs::read_to_string(dir.join("main/views.py")).unwrap();
    std::fs::write(dir.join("main/views.py"), format!("{views}\n\ndef broken():\n    raise KeyError(\"цена\")\n")).unwrap();
    std::fs::write(dir.join("main/test_bad.py"), "import nothing_here\n").unwrap();
    t.h.state_mut().open_for_test(&dir);
    t.h.step();
    let at = |s: &str| -> At { std::iter::once("main/tests.py").chain(s.split(' ').filter(|s| !s.is_empty())).map(String::from).collect() };
    let rest = |t: &mut T| {
        t.wait_long(|h| h.state().tests.settled());
        for _ in 0..3 {
            t.h.step();
        }
    };
    let count = |t: &T| t.h.state().tests.suite.count();


    // Looked for when the panel's opened; what can't be imported is seen.
    t.key(C | Modifiers::SHIFT, Key::T);
    rest(&mut t);
    assert_eq!(t.h.state().tests.suite.known.len(), 4, "{:?} {:?}", t.h.state().tests.suite.log, t.h.state().tests.wrong);
    assert_eq!(count(&t), (0, 0, 1, 0));
    t.shot(&format!("{name}-found"));
    t.h.get_by_label(crate::t("Все тесты", "All tests")).click();
    t.h.step();
    t.wait_long(|h| h.state().tests.running());
    rest(&mut t);
    assert_eq!(count(&t), (2, 0, 3, 0), "{:#?}", t.h.state().tests.suite.log);
    let o = t.h.state().tests.suite.results[&at("PagesTest test_nowhere")].clone();
    assert!(o.st == St::Fail && o.said.contains("404 != 200") && o.out.contains("слово теста") && o.places == [("main/tests.py".to_string(), 16, "self.assertEqual(page.status_code, 200)".to_string())], "{o:?}");
    let o = &t.h.state().tests.suite.results[&at("PagesTest test_error")];
    assert!(o.said.contains("цена") && o.places.last().unwrap().0 == "main/views.py", "{o:?}");
    // The row of one that failed: to its line, with what it said below.
    t.h.get_by_label("test_nowhere").click();
    for _ in 0..4 {
        t.h.step();
    }
    {
        let a = t.h.state();
        let b = &a.docs[a.active].b;
        assert_eq!(b.line_of(b.caret().head), 15);
        assert_eq!(a.ide.tab, Some(crate::app::ide::Tab::Tests));
    }
    t.shot(&format!("{name}-failed"));
    // (Python takes a file of the same size and second for the one it knows.)
    std::thread::sleep(std::time::Duration::from_millis(1100));
    // Mended (and not saved): run by its sign, the others stay as they were.
    t.h.state_mut().refocus_for_test();
    t.h.step();
    t.key(NO, Key::End);
    t.key(NO, Key::ArrowLeft);
    for _ in 0..3 {
        t.key(NO, Key::Backspace);
    }
    t.text("404");
    assert!(t.body().contains("page.status_code, 404)"), "{}", t.body());
    let sign = t.h.query_all_by_label_contains(&format!("{} test_nowhere", crate::t("Запустить", "Run"))).map(|n| n.rect().center()).max_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
    t.h.hover_at(sign);
    t.h.step();
    t.h.drag_at(sign);
    t.h.step();
    t.h.drop_at(sign);
    t.h.step();
    t.wait_long(|h| h.state().tests.running());
    rest(&mut t);
    assert_eq!(count(&t), (3, 0, 2, 0), "{:?}", t.h.state().tests.suite.results);
    assert_eq!(t.h.state().tests.suite.known.len(), 4);
    // By the keys, at the caret; the class when it isn't in a test.
    t.h.state_mut().refocus_for_test();
    t.h.step();
    t.key(C, Key::End);
    t.key(C, Key::F5);
    rest(&mut t);
    let log = t.h.state().tests.suite.log[0].clone();
    assert!(log.ends_with(if pytest { "main/tests.py::SumTest::test_sum" } else { "main.tests.SumTest.test_sum" }), "{log}");
    t.key(C, Key::Home);
    assert_eq!(t.h.state().test_at_for_test(), Some(at("")));
    // The failed ones; the error's place in the views is said there too.
    t.h.state_mut().run_for_test(Cmd::TestFailed);
    rest(&mut t);
    assert_eq!(count(&t), (3, 0, 2, 0));
    assert!(t.h.state().tests.suite.results.contains_key(&vec!["main/test_bad.py".to_string()]), "{:?}", t.h.state().tests.suite.results.keys());
    t.h.state_mut().open_file_for_test(&dir.join("main/views.py"));
    t.h.step();
    t.key(C, Key::End);
    t.shot(&format!("{name}-views"));
    // On every save.
    t.h.get_by_label(crate::t("Запускать последние тесты при каждом сохранении", "Run the last tests on every save")).click();
    t.h.step();
    t.h.state_mut().refocus_for_test();
    t.h.step();
    t.key(C, Key::End);
    t.text("\n# x");
    t.key(C, Key::S);
    t.wait_long(|h| h.state().tests.running());
    rest(&mut t);
    // A project that can't start: why, in a word.
    std::fs::write(dir.join("config/settings.py"), "import no_such_thing\n").unwrap();
    t.h.state_mut().run_for_test(Cmd::TestAll);
    rest(&mut t);
    assert!(t.h.state().tests.wrong.as_ref().is_some_and(|w| w.contains("no_such_thing")), "{:?}", t.h.state().tests.wrong);
    t.shot(&format!("{name}-wrong"));
}

#[test]
#[ignore]
fn real_tests_django() {
    tests_of_a_project("tests-django", false);
}

#[test]
#[ignore]
fn real_tests_pytest() {
    tests_of_a_project("tests-pytest", true);
}

#[test]
fn git_clones() {
    crate::git::for_tests();
    let mut t = start("clone", "index.html");
    let site = t.dir.join("site");
    for a in [&["init", "-q", "-b", "main"][..], &["add", "-A"], &["commit", "-q", "-m", "one"]] {
        crate::git::run(&site, a).unwrap();
    }
    std::fs::create_dir_all(t.dir.join("sites/taken")).unwrap();
    std::fs::write(t.dir.join("sites/taken/x"), "").unwrap();
    let parent = t.dir.join("sites");
    t.h.state_mut().run_for_test(crate::keys::Cmd::GitClone);
    t.h.step();
    t.h.step();
    t.h.state_mut().clone.as_mut().unwrap().parent = parent.clone();
    // What isn't there: said, and it can be tried again.
    t.text(t.dir.join("nothing.git").to_str().unwrap());
    assert_eq!(t.h.state().clone.as_ref().unwrap().name, "nothing");
    t.key(NO, Key::Enter);
    t.wait_long(|h| h.state().clone.as_ref().unwrap().wrong.is_some());
    t.h.step();
    t.shot("clone-wrong");
    assert!(!parent.join("nothing").exists());
    {
        let c = t.h.state_mut().clone.as_mut().unwrap();
        (c.url, c.name) = (site.to_string_lossy().into_owned(), "taken".into());
    }
    t.h.step();
    t.h.get_by_label(crate::t("Такая папка уже есть, и она не пустая", "There's such a folder already, and it isn't empty"));
    t.h.state_mut().clone.as_mut().unwrap().name = "mine".into();
    t.h.step();
    t.h.get_by_label(crate::t("Клонировать", "Clone")).click();
    t.h.step();
    t.wait_long(|h| h.state().clone.is_none());
    git_rest(&mut t);
    assert_eq!(t.h.state().folder.as_ref().unwrap(), &parent.join("mine").canonicalize().unwrap());
    assert_eq!(t.h.state().git.repo().unwrap().log.len(), 1);
    assert_eq!(std::fs::read_to_string(parent.join("taken/x")).unwrap(), "");
}

/// Without Django: what stands for Python says what the script would.
#[cfg(unix)]
#[test]
fn tests_in_the_panel_and_by_the_text() {
    use crate::django::testing::St;
    use std::os::unix::fs::PermissionsExt;
    let mut t = start("code-tests", "index.html");
    let site = t.dir.join("site").canonicalize().unwrap();
    let text = "from django.test import TestCase\n\n\nclass PagesTest(TestCase):\n    def test_one(self):\n        pass\n\n    def test_two(self):\n        self.assertEqual(1, 2)\n\n\nclass Same(PagesTest):\n    pass\n";
    std::fs::write(site.join("shop/tests.py"), text).unwrap();
    let test = |c: &str, n: &str, l: usize| format!("{{\"at\": [\"shop/tests.py\", \"{c}\", \"{n}\"], \"run\": \"shop.tests.{c}.{n}\", \"line\": {l}}}");
    let plan = |v: &[String]| format!("@@verstak@@{{\"e\": \"plan\", \"tests\": [{}]}}", v.join(", "));
    let at = "\"at\": [\"shop/tests.py\", \"PagesTest\",";
    let all = [test("PagesTest", "test_one", 5), test("PagesTest", "test_two", 8), test("Same", "test_one", 5), test("Same", "test_two", 8)];
    let two = format!("@@verstak@@{{\"e\": \"start\", {at} \"test_two\"]}}\nпечать@@verstak@@{{\"e\": \"fail\", {at} \"test_two\"], \"message\": \"1 != 2\", \"text\": \"Traceback:\\n  File \\\"shop/tests.py\\\", line 9, in test_two\", \"places\": [[\"shop/tests.py\", 9]]}}\n@@verstak@@{{\"e\": \"stop\", {at} \"test_two\"], \"time\": 0.25}}");
    let one = format!("@@verstak@@{{\"e\": \"start\", {at} \"test_one\"]}}\n@@verstak@@{{\"e\": \"ok\", {at} \"test_one\"]}}\n@@verstak@@{{\"e\": \"stop\", {at} \"test_one\"], \"time\": 0.5}}");
    let py = site.join(".venv/bin/python");
    std::fs::create_dir_all(py.parent().unwrap()).unwrap();
    // $4: list or run; the last one: what to run.
    let sh = format!("#!/bin/sh\nfor last; do :; done\ncase \"$4 $last\" in\nlist*) cat <<'X'\n{}\nX\n;;\n*test_two) cat <<'X'\n{}\n{two}\nX\nexit 1;;\n'run run') cat <<'X'\nCreating test database\n{}\n{one}\n{two}\nX\nexit 1;;\nesac\n", plan(&all), plan(&all[1..2]), plan(&all));
    std::fs::write(&py, sh).unwrap();
    std::fs::set_permissions(&py, std::fs::Permissions::from_mode(0o755)).unwrap();
    t.h.state_mut().open_for_test(&site);
    t.h.state_mut().open_file_for_test(&site.join("shop/tests.py"));
    t.h.step();
    t.key(C | Modifiers::SHIFT, Key::T);
    let rest = |t: &mut T| {
        t.wait_long(|h| h.state().tests.settled());
        for _ in 0..3 {
            t.h.step();
        }
    };
    rest(&mut t);
    assert_eq!(t.h.state().tests.suite.known.len(), 4, "{:?}", t.h.state().tests.wrong);
    t.h.get_by_label(crate::t("Все тесты", "All tests")).click();
    t.h.step();
    rest(&mut t);
    let count = |t: &T| t.h.state().tests.suite.count();
    // (The other two were never told of: they aren't taken for passed.)
    assert_eq!(count(&t), (1, 0, 1, 0), "{:?}", t.h.state().tests.suite.log);
    t.shot("tests");
    // A line put over it all: what's said goes down with its line.
    t.h.state_mut().refocus_for_test();
    t.h.step();
    t.key(C, Key::Home);
    t.key(NO, Key::Enter);
    let (signs, notes) = t.h.state().test_signs_for_test();
    assert_eq!(notes, [(9, "1 != 2".to_string())]);
    let v: Vec<_> = signs.unwrap().iter().map(|s| (s.line, s.st)).collect();
    assert_eq!(v, [(4, Some(St::Fail)), (5, Some(St::Ok)), (8, Some(St::Fail)), (12, None)]);
    // The one at the caret, from an empty line under it; the other stays.
    let l = t.h.state().docs[t.h.state().active].b.line_start(10);
    t.h.state_mut().docs[1].b.set_caret(crate::buffer::Caret::at(l));
    t.key(C, Key::F5);
    rest(&mut t);
    let a = t.h.state();
    assert_eq!((count(&t), a.tests.suite.log[0].as_str(), a.docs[1].dirty()), ((1, 0, 1, 0), "$ python manage.py test shop.tests.PagesTest.test_two", false));
    // Mended by hand: nothing's said where the line is another.
    // (The canned answer has the line's number of before, the `def`'s now.)
    t.key(NO, Key::ArrowUp);
    t.key(NO, Key::ArrowUp);
    t.key(NO, Key::End);
    t.text("  # ?");
    assert!(t.h.state().test_signs_for_test().1.is_empty(), "{:?}", t.h.state().test_signs_for_test().1);
}

/// What a clone of our project needs is set up by a button.
#[test]
#[ignore]
fn real_prepare() {
    let mut t = start("prepare", "index.html");
    let p = crate::django::Plan { parent: t.dir.clone(), name: "shop".into(), python: "3.13".into(), admin_password: "x".into(), ..Default::default() };
    let mut j = crate::proc::Job::start("new", p.steps(), &Default::default());
    while !j.poll() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(j.done, Some(true), "{:?}", j.lines);
    crate::git::run(&p.dir(), &["add", "-A"]).unwrap();
    crate::git::run(&p.dir(), &["-c", "user.name=T", "-c", "user.email=t@example.com", "commit", "-qm", "one"]).unwrap();
    t.h.state_mut().run_for_test(crate::keys::Cmd::GitClone);
    t.h.step();
    {
        let c = t.h.state_mut().clone.as_mut().unwrap();
        (c.url, c.name, c.parent) = (p.dir().to_string_lossy().into_owned(), "copy".into(), t.dir.clone());
    }
    t.h.step();
    t.h.get_by_label(crate::t("Клонировать", "Clone")).click();
    t.h.step();
    t.wait_long(|h| h.state().clone.is_none());
    t.h.step();
    t.h.step();
    t.shot("clone-opened");
    t.h.get_by_label(crate::t("Подготовить проект", "Set the project up")).click();
    t.h.step();
    t.wait_long(|h| h.state().ide.task.as_ref().is_some_and(|j| j.done.is_some()));
    let j = t.h.state().ide.task.as_ref().unwrap();
    assert_eq!(j.done, Some(true), "{:?}", j.lines);
    t.wait_long(|h| h.state().ide.project.python.is_some());
    assert!(t.dir.join("copy/db.sqlite3").exists());
    t.shot("clone-ready");
}

/// A clone from GitHub, with its percents.
#[test]
#[ignore]
fn real_clone() {
    let mut t = start("far-clone", "index.html");
    t.h.state_mut().run_for_test(crate::keys::Cmd::GitClone);
    t.h.step();
    t.h.step();
    t.h.state_mut().clone.as_mut().unwrap().parent = t.dir.clone();
    t.text("github.com/lucide-icons/no-such-repository");
    t.key(NO, Key::Enter);
    t.wait_long(|h| h.state().clone.as_ref().unwrap().wrong.is_some());
    t.h.step();
    t.shot("clone-closed");
    t.h.state_mut().clone.as_mut().unwrap().url = "https://github.com/sendement/verstak".into();
    t.h.state_mut().clone.as_mut().unwrap().name = "v".into();
    t.h.step();
    t.h.get_by_label(crate::t("Клонировать", "Clone")).click();
    t.h.step();
    t.wait_long(|h| h.state().clone.as_ref().is_none_or(|c| c.job.as_ref().is_some_and(|j| j.lines.iter().any(|l| l.contains("Receiving objects:  2") || l.contains("Receiving objects:  5")))));
    t.shot("clone-goes");
    t.wait_long(|h| h.state().clone.is_none());
    assert!(t.dir.join("v/Cargo.toml").exists());
}

/// A panel with thousands of tests: how long a frame takes with a news of each.
#[test]
fn many_tests_stay_quick() {
    use crate::django::testing::Kind;
    let mut t = start("code-many", "index.html");
    let site = t.dir.join("site").canonicalize().unwrap();
    let py = site.join(if cfg!(windows) { ".venv/Scripts/python.exe" } else { ".venv/bin/python" });
    std::fs::create_dir_all(py.parent().unwrap()).unwrap();
    std::fs::write(&py, "").unwrap();
    t.h.state_mut().open_for_test(&site);
    let at = |i: usize| format!("[\"app{}/tests.py\", \"Case{}\", \"test_{i}\"]", i / 200, i / 20);
    let plan: Vec<String> = (0..5000).map(|i| format!("{{\"at\": {}, \"run\": \"x.{i}\", \"line\": {i}}}", at(i))).collect();
    let g = &mut t.h.state_mut().tests;
    g.suite.begin(vec![]);
    g.suite.line(&site, Kind::Django, &format!("@@verstak@@{{\"e\": \"plan\", \"tests\": [{}]}}", plan.join(",")));
    t.key(C | Modifiers::SHIFT, Key::T);
    let from = Instant::now();
    for i in 0..60 {
        let g = &mut t.h.state_mut().tests;
        for k in 0..20 {
            for e in ["start", if k == 7 { "fail" } else { "ok" }, "stop"] {
                g.suite.line(&site, Kind::Django, &format!("@@verstak@@{{\"e\": \"{e}\", \"at\": {}, \"message\": \"no\"}}", at(i * 20 + k)));
            }
        }
        g.stale_for_test();
        t.h.step();
    }
    let one = from.elapsed() / 60;
    println!("a frame: {one:?}");
    t.shot("tests-many");
    if !cfg!(debug_assertions) {
        assert!(one.as_millis() < 30, "{one:?}");
    }
}

const SHOP_DEBUG: &str = "from django.http import Http404\nfrom django.shortcuts import render\n\n\ndef add(items):\n    total = 0\n    for i in items:\n        total += i\n    return total\n\n\ndef page(request):\n    items = [1, 2, 3]\n    name = \"мир\"\n    total = add(items)\n    return render(request, \"dbg.html\", {\"name\": name, \"total\": total})\n\n\ndef broken(request=None):\n    prices = {\"хлеб\": 1}\n    return prices[\"молоко\"]\n\n\ndef gone(request):\n    raise Http404(\"нет такого\")\n\n\ndef forever(request):\n    n = 0\n    while n >= 0:\n        n += 1\n    return render(request, \"dbg.html\", {})\n";

/// The site and a test under the debugger, with a Python and a debugpy of
/// their own.
#[test]
#[ignore]
fn real_debug() {
    use crate::app::ide::Tab;
    use crate::dap::{Run, Why};
    use crate::keys::Cmd;
    use std::io::{Read, Write};
    let mut t = start("debug", "index.html");
    unsafe { std::env::set_var("VERSTAK_TOOLS", t.dir.join("tools dir")) };
    let p = crate::django::Plan { parent: t.dir.clone(), name: "shop".into(), python: std::env::var("VERSTAK_PY").unwrap_or("3.13".into()), admin_password: "x".into(), git: false, ..Default::default() };
    let mut j = crate::proc::Job::start("new", p.steps(), &Default::default());
    while !j.poll() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(j.done, Some(true), "{:?}", j.lines);
    let dir = p.dir().canonicalize().unwrap();
    let (code, page) = (dir.join("main/dbg.py"), dir.join("templates/dbg.html"));
    std::fs::create_dir_all(page.parent().unwrap()).unwrap();
    std::fs::write(&code, SHOP_DEBUG).unwrap();
    std::fs::write(&page, "<h1>{{ name }}</h1>\n<p>{{ total }}</p>\n").unwrap();
    std::fs::write(dir.join("main/tests.py"), "from django.test import SimpleTestCase\n\nfrom main.dbg import add, broken\n\n\nclass SumTest(SimpleTestCase):\n    def test_sum(self):\n        got = add([1, 2])\n        self.assertEqual(got, 3)\n\n    def test_bad(self):\n        broken()\n").unwrap();
    let urls = std::fs::read_to_string(dir.join("config/urls.py")).unwrap();
    let urls = format!("{urls}\nfrom main import dbg\nurlpatterns = [path(\"dbg/\", dbg.page), path(\"bad/\", dbg.broken), path(\"gone/\", dbg.gone), path(\"ever/\", dbg.forever)] + urlpatterns\n");
    std::fs::write(dir.join("config/urls.py"), urls).unwrap();
    t.h.state_mut().open_for_test(&dir);
    t.h.state_mut().ide.no_window();
    t.h.state_mut().open_file_for_test(&code);
    for _ in 0..4 {
        t.h.step();
    }
    // (Several of these may be run at once.)
    t.h.state_mut().ide.port = (8100 + std::process::id() % 800).to_string();
    // What can't begin says why.
    let settings = std::fs::read(dir.join("config/settings.py")).unwrap();
    std::fs::write(dir.join("config/settings.py"), "import no_such_thing\n").unwrap();
    t.key(NO, Key::F7);
    t.wait_long(|h| !h.state().ide.running());
    for _ in 0..4 {
        t.h.step();
    }
    assert_eq!(t.h.state().ide.tab, Some(Tab::Server));
    assert!(t.h.state().ide.server.as_ref().unwrap().lines.iter().any(|l| l.contains("no_such_thing")));
    std::fs::write(dir.join("config/settings.py"), settings).unwrap();
    t.h.state_mut().ide.tab = None;
    for _ in 0..4 {
        t.h.step();
    }
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let dot = |t: &mut T, l: usize| {
        let at = { let a = t.h.state(); a.docs[a.active].view.dot_at(l) };
        t.button(at, LEFT, true, NO);
        t.button(at, LEFT, false, NO);
        t.h.step();
    };
    let lines = |t: &T, p: &std::path::Path| t.h.state().debug.breaks.get(p).map(|v| v.iter().map(|b| b.line + 1).collect::<Vec<_>>()).unwrap_or_default();
    dot(&mut t, 14);
    dot(&mut t, 12);
    dot(&mut t, 12);
    assert_eq!(lines(&t, &code), [15]);
    // (A line put over it, not saved: the place goes with its own.)
    t.h.state_mut().refocus_for_test();
    t.h.step();
    t.key(C, Key::Home);
    t.key(NO, Key::Enter);
    t.h.step();
    assert_eq!(lines(&t, &code), [16]);
    t.key(NO, Key::F7);
    t.wait_long(|h| h.state().debug.ready() && h.state().ide.url.is_some());
    assert!(t.dir.join("tools dir/debug").read_dir().unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".new")));
    assert!(!t.h.state().docs[t.h.state().active].dirty());
    let url = t.h.state().ide.url.clone().unwrap();
    let host = url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let get = |path: &str| {
        let (host, path) = (host.clone(), path.to_string());
        std::thread::spawn(move || {
            let mut s = std::net::TcpStream::connect(&host).unwrap();
            write!(s, "GET {path} HTTP/1.0\r\nHost: {host}\r\n\r\n").unwrap();
            let mut b = Vec::new();
            let _ = s.read_to_end(&mut b);
            String::from_utf8_lossy(&b).into_owned()
        })
    };
    let at = |t: &T| t.h.state().debug.stop().and_then(|s| s.frame()).map(|f| (f.path.file_name().unwrap().to_string_lossy().into_owned(), f.line + 1, f.name.clone()));
    let full = |h: &mut Harness<'static, App>| h.state().debug.stop().is_some_and(|s| !s.locals().is_empty());
    let is = |f: &str, l: usize, n: &str| Some((f.to_string(), l, n.to_string()));
    let steps = |t: &mut T| for _ in 0..4 { t.h.step() };

    let got = get("/dbg/");
    t.wait_long(full);
    steps(&mut t);
    assert_eq!(at(&t), is("dbg.py", 16, "page"));
    assert_eq!(t.h.state().ide.tab, Some(Tab::Debug));
    t.shot("debug-stop");
    // Into the function, a line on, out of it.
    t.key(NO, Key::F11);
    t.wait_long(full);
    t.key(NO, Key::F10);
    t.wait_long(|h| full(h) && h.state().debug.stop().unwrap().locals().iter().any(|v| v.name == "total"));
    assert_eq!(at(&t), is("dbg.py", 8, "add"));
    steps(&mut t);
    assert_eq!(t.h.state().debug.stop().unwrap().frames.len(), 2);
    t.shot("debug-inside");
    t.key(Modifiers::SHIFT, Key::F11);
    t.wait_long(|h| full(h) && h.state().debug.stop().unwrap().frame().unwrap().name == "page");
    if at(&t).unwrap().1 == 16 {
        t.key(NO, Key::F10);
    }
    t.wait_long(|h| full(h) && h.state().debug.stop().unwrap().frame().unwrap().line == 16);
    // The console, a watch, a value changed (and one that can't be).
    let log = |t: &T| t.h.state().debug.log.iter().map(|l| l.1.clone()).collect::<Vec<_>>();
    let field = t.h.query_all_by_role(egui::accesskit::Role::TextInput).map(|n| n.rect().center()).max_by(|a, b| (a.x + a.y).total_cmp(&(b.x + b.y))).unwrap();
    t.button(field, LEFT, true, NO);
    t.button(field, LEFT, false, NO);
    t.text("total * 2");
    t.key(NO, Key::Enter);
    t.wait_long(|h| h.state().debug.log.last().is_some_and(|l| l.1 == "12"));
    t.text("nothing_such");
    t.key(NO, Key::Enter);
    t.wait_long(|h| h.state().debug.log.last().is_some_and(|l| l.1.contains("NameError")));
    t.text("name = 'всем'");
    t.key(NO, Key::Enter);
    t.wait_long(|h| full(h) && h.state().debug.stop().unwrap().locals().iter().any(|v| v.name == "name" && v.value == "'всем'"));
    t.h.state_mut().debug.watch.push("len(items) + total".into());
    t.h.state_mut().debug.look();
    t.wait_long(|h| h.state().debug.stop().unwrap().watched.values().any(|v| v.as_ref().is_ok_and(|v| v.value == "9")));
    t.wait_long(full);
    t.h.get_by_label_contains("items = [1, 2, 3]").click();
    t.wait_long(|h| h.query_all_by_label("1 = 2").next().is_some());
    // What's under the pointer.
    let over = { let a = t.h.state(); let v = &a.docs[a.active].view; v.dot_at(15) + egui::vec2(95.0, 0.0) };
    t.event(Event::PointerMoved(over));
    t.wait_long(|h| h.state().assist.told().1.is_none() && h.state().assist.value().is_some());
    assert_eq!(t.h.state().assist.value().as_deref(), Some("6  (int)"));
    t.shot("debug-values");
    // On to the template.
    t.h.state_mut().open_file_for_test(&page);
    steps(&mut t);
    dot(&mut t, 1);
    t.h.state_mut().run_for_test(Cmd::Resume);
    t.wait_long(|h| full(h) && h.state().debug.stop().unwrap().frame().unwrap().path.extension().unwrap() == "html");
    steps(&mut t);
    assert_eq!(at(&t).unwrap().1, 2);
    t.shot("debug-template");
    // (F5 is `on` here, not a restart.)
    t.key(NO, Key::F5);
    let s = { while !got.is_finished() { t.h.step(); } got.join().unwrap() };
    assert!(s.contains("<h1>всем</h1>\n<p>6</p>"), "{s}\n{:?}", log(&t));
    assert!(t.h.state().debug.stop().is_none() && t.h.state().ide.running());
    // An answer of Django's isn't an error; an error is.
    let got = get("/gone/");
    while !got.is_finished() { t.h.step(); }
    assert!(got.join().unwrap().contains("404") && t.h.state().debug.stop().is_none());
    let got = get("/bad/");
    t.wait_long(full);
    steps(&mut t);
    assert_eq!((at(&t), &t.h.state().debug.stop().unwrap().why), (is("dbg.py", 22, "broken"), &Why::Error("KeyError".into(), "'молоко'".into())));
    t.shot("debug-error");
    t.key(NO, Key::F5);
    while !got.is_finished() { t.h.step(); }
    // What goes on for ever is paused, and let out.
    let got = get("/ever/");
    std::thread::sleep(std::time::Duration::from_millis(400));
    t.h.state_mut().run_for_test(Cmd::Pause);
    t.wait_long(full);
    assert_eq!((at(&t).unwrap().2.as_str(), &t.h.state().debug.stop().unwrap().why), ("forever", &Why::Pause));
    t.h.state_mut().debug.eval("n = -9", crate::dap::Ask::Set);
    t.wait_long(|h| full(h) && h.state().debug.stop().unwrap().locals().iter().any(|v| v.value == "-9"));
    t.h.state_mut().run_for_test(Cmd::Resume);
    // (A place in the template stops this one too.)
    t.wait_long(full);
    t.h.state_mut().run_for_test(Cmd::Break);
    assert!(lines(&t, &page).is_empty());
    t.h.state_mut().run_for_test(Cmd::Resume);
    while !got.is_finished() { t.h.step(); }
    // A place that only tells, and one with a condition; run to a line.
    {
        let v = t.h.state_mut().debug.breaks.get_mut(&code).unwrap();
        v[0].say = "итог {len(items)}".into();
        v.push(crate::dap::Break { line: 8, on: true, cond: "i == 2".into(), ..Default::default() });
        v.sort_by_key(|b| b.line);
    }
    t.h.state_mut().debug.told(&code);
    t.wait_long(|h| h.state().debug.breaks.values().flatten().all(|b| b.sure == Some(true)));
    let got = get("/dbg/");
    t.wait_long(full);
    assert_eq!(at(&t), is("dbg.py", 9, "add"));
    assert!(t.h.state().debug.stop().unwrap().locals().iter().any(|v| v.name == "i" && v.value == "2"), "{:?}", t.h.state().debug.stop().unwrap().locals());
    assert!(log(&t).contains(&"итог 3".to_string()), "{:?}", log(&t));
    t.h.state_mut().debug.go_to(&code, 9);
    t.wait_long(|h| full(h) && h.state().debug.stop().unwrap().frame().unwrap().line == 9);
    t.key(NO, Key::F5);
    while !got.is_finished() { t.h.step(); }
    // Saved: runserver begins again, and still stops where it's told.
    t.h.state_mut().open_file_for_test(&code);
    steps(&mut t);
    t.key(C, Key::Home);
    t.key(NO, Key::Enter);
    t.key(C, Key::S);
    let n = t.h.state().ide.server.as_ref().unwrap().lines.len();
    t.wait_long(|h| h.state().ide.server.as_ref().unwrap().lines[n..].iter().any(|l| l.contains("Quit the server")) && h.state().debug.ready());
    let got = get("/dbg/");
    t.wait_long(full);
    assert_eq!(at(&t), is("dbg.py", 10, "add"));
    // Stopped while it stands there: nothing's left.
    t.key(Modifiers::SHIFT, Key::F5);
    t.wait_long(|h| !h.state().ide.running() && !h.state().debug.active());
    let _ = got.join();
    // A test: its line, then the error in what it calls.
    t.h.state_mut().open_file_for_test(&dir.join("main/tests.py"));
    steps(&mut t);
    t.h.state_mut().debug.breaks.clear();
    dot(&mut t, 7);
    t.h.state_mut().refocus_for_test();
    t.h.step();
    t.key(C, Key::Home);
    for _ in 0..5 {
        t.key(NO, Key::ArrowDown);
    }
    t.key(C, Key::F7);
    t.wait_long(full);
    steps(&mut t);
    assert_eq!((at(&t), t.h.state().debug.stopped()), (is("dbg.py", 23, "broken"), Some(Run::Tests)));
    // (From what called it.)
    t.h.state_mut().debug.choose(1);
    t.wait_long(full);
    assert_eq!(at(&t).unwrap().2, "test_bad");
    t.h.state_mut().run_for_test(Cmd::Resume);
    t.wait_long(full);
    steps(&mut t);
    assert_eq!(at(&t), is("tests.py", 8, "test_sum"));
    t.shot("debug-test");
    t.h.state_mut().run_for_test(Cmd::Resume);
    t.wait_long(|h| !h.state().tests.running());
    steps(&mut t);
    assert_eq!(t.h.state().tests.suite.count(), (1, 0, 1, 0));
    assert!(!t.h.state().debug.active());
    unsafe { std::env::remove_var("VERSTAK_TOOLS") };
}

/// Places to stop at: put, asked about, kept, gone with their lines.
#[test]
fn breakpoints_by_the_numbers() {
    use crate::keys::Cmd;
    let mut t = start("code-breaks", "index.html");
    let site = t.dir.join("site").canonicalize().unwrap();
    let views = site.join("shop/views.py");
    t.h.state_mut().open_for_test(&site);
    t.h.state_mut().open_file_for_test(&views);
    for _ in 0..4 {
        t.h.step();
    }
    let at = |t: &T, l: usize| { let a = t.h.state(); a.docs[a.active].view.dot_at(l) };
    let all = |t: &T| t.h.state().debug.breaks.get(&views).cloned().unwrap_or_default();
    let p = at(&t, 6);
    t.button(p, LEFT, true, NO);
    t.button(p, LEFT, false, NO);
    // The caret's line, by the key.
    t.h.state_mut().refocus_for_test();
    t.h.step();
    t.key(C, Key::End);
    t.key(NO, Key::ArrowUp);
    t.key(NO, Key::F9);
    assert_eq!(all(&t).iter().map(|b| (b.line, b.text.as_str())).collect::<Vec<_>>(), [(6, "a = Article.objects.first()"), (8, "return render(request, \"shop/home.html\", {\"articles\": a, \"who\": who})")]);
    // The right button puts one and asks.
    let p = at(&t, 7);
    t.button(p, egui::PointerButton::Secondary, true, NO);
    t.button(p, egui::PointerButton::Secondary, false, NO);
    for _ in 0..3 {
        t.h.step();
    }
    t.text("who.pk > 3");
    t.shot("break-ask");
    t.key(NO, Key::Enter);
    t.h.step();
    assert_eq!((all(&t).len(), all(&t)[1].cond.as_str()), (3, "who.pk > 3"));
    // Lines put over them, one taken out.
    t.key(C, Key::Home);
    t.key(NO, Key::Enter);
    t.key(NO, Key::Enter);
    assert_eq!(all(&t).iter().map(|b| b.line).collect::<Vec<_>>(), [8, 9, 10]);
    let l = { let a = t.h.state(); a.docs[a.active].b.line_start(9) };
    let n = t.h.state().active;
    t.h.state_mut().docs[n].b.set_caret(crate::buffer::Caret::at(l));
    t.key(C | Modifiers::SHIFT, Key::K);
    t.h.step();
    assert_eq!(all(&t).iter().map(|b| b.line).collect::<Vec<_>>(), [8, 9]);
    t.h.state_mut().ide.tab = Some(crate::app::ide::Tab::Debug);
    t.key(C, Key::S);
    for _ in 0..4 {
        t.h.step();
    }
    t.shot("breaks");
    t.h.get_by_label_contains(crate::t("Останавливаться на ошибках", "Stop at errors"));
    // Kept, and found again though the file was changed meanwhile.
    t.h.state_mut().leave();
    let text = std::fs::read_to_string(&views).unwrap();
    std::fs::write(&views, format!("# one\n# two\n{text}")).unwrap();
    let h = Harness::builder().with_size([1200.0, 750.0]).with_step_dt(1.0 / 60.0).wgpu().build_eframe({ let v = vec![site.clone(), views.clone()]; |cc| App::new(&cc.egui_ctx, v) });
    t.h = h;
    for _ in 0..5 {
        t.h.step();
    }
    assert_eq!(all(&t).iter().map(|b| (b.line, b.on)).collect::<Vec<_>>(), [(10, true), (11, true)]);
    // Not in what isn't the project's code; nothing to go on with.
    t.h.state_mut().open_file_for_test(&site.join("style.css"));
    t.h.step();
    for c in [Cmd::Break, Cmd::StepOver, Cmd::Resume, Cmd::RunToHere, Cmd::Pause] {
        t.h.state_mut().run_for_test(c);
        t.h.step();
    }
    assert_eq!(t.h.state().debug.breaks.len(), 1);
}
