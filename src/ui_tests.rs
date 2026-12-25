//! The window drawn offscreen; pictures land in VERSTAK_SHOT_DIR.

use std::path::PathBuf;
use std::time::Instant;

use egui::{Event, Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::app::App;

static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

const PAGE: &str = "<!DOCTYPE html>\n<html lang=\"ru\">\n<head>\n  <title>Верстак</title>\n  <style>\n    .card { color: #ff7a45; background: rgb(40, 44, 52); padding: 12px }\n  </style>\n</head>\n<body>\n  <!-- Карточка -->\n  <div class=\"card\" id=\"main\">\n    <h1>Привет</h1>\n  </div>\n  <script>\n    const items = [1, 2, 3].map((x) => x * 2);\n    function show(name) {\n      return `Hi, ${name}`;\n    }\n  </script>\n</body>\n</html>\n";

struct T {
    h: Harness<'static, App>,
    dir: PathBuf,
    _g: std::sync::MutexGuard<'static, ()>,
}

fn start(name: &str, open: &str) -> T {
    let g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("verstak-ui-{}-{name}", std::process::id()));
    std::fs::create_dir_all(dir.join("site/src")).unwrap();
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
    fn wait(&mut self, mut ok: impl FnMut(&mut Harness<'static, App>) -> bool) {
        for _ in 0..300 {
            self.h.step();
            if ok(&mut self.h) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("waited too long");
    }
    fn wait_long(&mut self, mut ok: impl FnMut(&mut Harness<'static, App>) -> bool) {
        for _ in 0..3000 {
            self.h.step();
            if ok(&mut self.h) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        self.shot("stuck");
        panic!("waited too long");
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
    let at = egui::pos2(262.0 + 50.0 + 8.5 * 9.0, 32.0 + 12.0);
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

/// A whole project from the window, run and looked at. Needs the network.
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
