//! The questions of a release: where the site will live is always asked.

use super::ide::RED;
use super::*;
use crate::django::release::{Release, Web, slug};
use crate::proc::Job;

pub struct Making {
    pub r: Release,
    pub job: Option<Job>,
}

type Kept = HashMap<PathBuf, Release>;

impl App {
    pub(super) fn open_release(&mut self) {
        let (Some(python), Some(dir)) = (self.ide.project.python.clone(), self.ide.project.manage.clone()) else {
            return self.say(t("Откройте проект Django с окружением .venv", "Open a Django project with a .venv"));
        };
        if let Some(d) = self.docs.iter().find(|d| d.b.dirty() && d.path.as_ref().is_some_and(|p| p.starts_with(&dir))) {
            let n = d.name();
            return self.say(format!("{n}: {}", t("сначала сохраните файл (Ctrl+S)", "save the file first (Ctrl+S)")));
        }
        let mut r = load::<Kept>("releases.json").remove(&dir).unwrap_or_default();
        if r.name.is_empty() {
            r.name = slug(&dir.file_name().unwrap_or_default().to_string_lossy());
        }
        (r.python, r.dir) = (python, dir);
        self.ide.release = Some(Making { r, job: None });
    }

    pub(super) fn release_ui(&mut self, ctx: &egui::Context) {
        let Some(mut m) = self.ide.release.take() else { return };
        if let Some(j) = &mut m.job {
            j.poll();
        }
        let s = self.scheme();
        let mut close = false;
        let w = egui::Modal::new("release".into()).show(ctx, |ui| {
            ui.set_width(620.0f32.min(ctx.content_rect().width() - 60.0));
            ui.heading(t("Релиз", "Release"));
            ui.add_space(6.0);
            let Some(j) = &m.job else {
                let was = m.r.hosts.is_empty();
                questions(ui, &mut m.r);
                let wrong = m.r.wrong();
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add_enabled(wrong.is_none(), egui::Button::new(RichText::new(t("Собрать", "Build")).strong())).clicked() {
                        let mut all: Kept = load("releases.json");
                        all.insert(m.r.dir.clone(), m.r.clone());
                        save("releases.json", &all);
                        m.job = Some(Job::start("release", m.r.steps(), ctx));
                    }
                    close = ui.button(t("Отмена", "Cancel")).clicked();
                    if let Some(w) = wrong {
                        ui.weak(w);
                    }
                });
                if was {
                    ui.memory_mut(|x| if x.focused().is_none() { x.request_focus(Id::new("release-hosts")) });
                }
                return;
            };
            ide::steps(ui, j, s);
            ui.add_space(6.0);
            if j.done == Some(true) {
                let f = m.r.file();
                let size = std::fs::metadata(&f).map_or(0, |x| x.len());
                ui.label(RichText::new(f.to_string_lossy()).strong());
                ui.weak(if size < 1_000_000 { format!("{} {}", size.div_ceil(1000), t("КБ", "KB")) } else { format!("{:.1} {}", size as f64 / 1e6, t("МБ", "MB")) });
                ui.add_space(6.0);
                for (what, cmd) in m.r.howto() {
                    ui.weak(what);
                    ui.horizontal(|ui| {
                        if ui.small_button(t("Копировать", "Copy")).clicked() {
                            ui.ctx().copy_text(cmd.clone());
                        }
                        ui.add(egui::Label::new(RichText::new(&cmd).monospace()).selectable(true).wrap());
                    });
                }
                ui.add_space(4.0);
                ui.weak(t("Подробности и обновление сайта — в README.md внутри архива.", "Details, and how to update the site, are in README.md inside the archive."));
            } else {
                egui::Frame::new().fill(c(s.field)).inner_margin(6.0).show(ui, |ui| {
                    ui.set_height(200.0);
                    ide::log(ui, &j.lines, 12.0, s);
                });
            }
            ui.add_space(8.0);
            let (mut again, mut back) = (false, false);
            ui.horizontal(|ui| {
                match j.done {
                    None => {
                        if ui.button(t("Остановить", "Stop")).clicked() {
                            j.stop();
                        }
                    }
                    Some(ok) => {
                        if ok && ui.button(t("Показать папку", "Show the folder")).clicked() {
                            let d = m.r.dir.join("release");
                            ui.ctx().open_url(egui::OpenUrl::new_tab(format!("file://{}", d.to_string_lossy())));
                        }
                        close = ui.button(t("Закрыть", "Close")).clicked();
                        again = !ok && ui.button(t("Повторить этот шаг", "Try this step again")).clicked();
                        back = ui.button(t("Назад к вопросам", "Back to the questions")).clicked();
                        // (Changes not in migrations yet.)
                        if !ok && j.at == 1 {
                            ui.colored_label(RED, t("Создайте миграции: вкладка «Проект»", "Make migrations: the Project tab"));
                        }
                    }
                }
            });
            if again && let Some(j) = m.job.take() {
                m.job = Some(j.again(ctx));
            } else if back {
                m.job = None;
            }
        });
        close |= w.should_close() && m.job.as_ref().is_none_or(|j| j.done.is_some());
        if !close {
            self.ide.release = Some(m);
        }
    }
}

fn questions(ui: &mut Ui, r: &mut Release) {
    egui::Grid::new("release").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
        ui.label(t("Адрес сайта", "The site's address"));
        ui.vertical(|ui| {
            ui.add(egui::TextEdit::singleline(&mut r.hosts).id(Id::new("release-hosts")).hint_text("example.com www.example.com").desired_width(360.0));
            ui.weak(t("домен или IP сервера; несколько — через пробел", "a domain or the server's IP; several by spaces"));
        });
        ui.end_row();
        ui.label(t("Веб-сервер", "Web server"));
        ui.horizontal(|ui| {
            ui.selectable_value(&mut r.web, Web::Nginx, "nginx");
            ui.selectable_value(&mut r.web, Web::Apache, "Apache");
        });
        ui.end_row();
        ui.label(t("Порт", "Port"));
        ui.add(egui::TextEdit::singleline(&mut r.port).desired_width(60.0));
        ui.end_row();
        ui.label("HTTPS");
        ui.vertical(|ui| {
            ui.checkbox(&mut r.https, t("бесплатный сертификат Let's Encrypt", "a free Let's Encrypt certificate"));
            if r.https {
                ui.add(egui::TextEdit::singleline(&mut r.email).hint_text(t("почта для Let's Encrypt (можно пусто)", "e-mail for Let's Encrypt (may be empty)")).desired_width(260.0));
                ui.weak(t("При установке принимаются условия letsencrypt.org", "Installing it accepts the terms of letsencrypt.org"));
            }
        });
        ui.end_row();
        ui.label(t("Имя на сервере", "Name on the server"));
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut r.name).desired_width(160.0));
            ui.weak(format!("/srv/{}", r.name));
        });
        ui.end_row();
        ui.label(t("Как ставить", "How to install"));
        ui.vertical(|ui| {
            ui.checkbox(&mut r.server, t("прямо на Linux-сервер: install.sh", "right on a Linux server: install.sh"));
            ui.checkbox(&mut r.docker, t("в контейнерах: docker.sh", "in containers: docker.sh"));
        });
        ui.end_row();
        ui.label(t("База", "Database"));
        ui.vertical(|ui| {
            ui.checkbox(&mut r.db_here, t("на том же сервере, создать самому", "on the same server, made by the installer")).on_hover_text(t("Для PostgreSQL и MySQL. Иначе установка попросит адрес и пароль готовой базы", "For PostgreSQL and MySQL. Otherwise the installer asks for the access to a ready one"));
            ui.checkbox(&mut r.data, t("взять с собой media и нынешнюю базу SQLite", "take media and today's SQLite base along")).on_hover_text(t("Только при первой установке: обновление данные не трогает. Вместе с базой уедут и пользователи с паролями", "For the first install only: an update leaves the data alone. The users with their passwords go with the base"));
        });
        ui.end_row();
    });
}
