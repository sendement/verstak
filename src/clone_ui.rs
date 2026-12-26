//! Somebody's repository brought here: its address, where to, how it goes.

use super::*;
use crate::git;
use crate::icons::Ic;
use crate::proc::Job;

pub struct Cloning {
    pub url: String,
    pub parent: PathBuf,
    pub name: String,
    /// The name was written by hand: it doesn't follow the address.
    named: bool,
    fresh: bool,
    pub job: Option<Job>,
    /// What git said when it failed.
    pub wrong: Option<String>,
}

impl Cloning {
    fn to(&self) -> PathBuf {
        self.parent.join(self.name.trim())
    }

    /// Why it can't be started.
    fn cannot(&self) -> Option<&'static str> {
        let n = self.name.trim();
        if git::address(&self.url).is_empty() {
            Some("")
        } else if n.is_empty() || n.contains(['/', '\\', ':']) || n == "." || n == ".." {
            Some(t("Нужно имя папки", "The folder needs a name"))
        } else if std::fs::read_dir(self.to()).is_ok_and(|mut d| d.next().is_some()) || self.to().is_file() {
            Some(t("Такая папка уже есть, и она не пустая", "There's such a folder already, and it isn't empty"))
        } else {
            None
        }
    }
}

/// The percents git tells: of what, and how many.
fn progress(lines: &[String]) -> Option<(&str, f32)> {
    let l = lines.iter().rev().find(|l| l.contains('%'))?;
    let (name, rest) = l.trim_start_matches("remote: ").split_once(':')?;
    Some((name, rest.split('%').next()?.trim().parse::<f32>().ok()? / 100.0))
}

impl App {
    pub(super) fn open_clone(&mut self) {
        let parent = self.folder.as_ref().and_then(|f| f.parent()).map(Path::to_path_buf).or_else(dirs::home_dir).unwrap_or_default();
        self.clone = Some(Cloning { url: String::new(), parent, name: String::new(), named: false, fresh: true, job: None, wrong: None });
    }

    pub(super) fn clone_ui(&mut self, ctx: &egui::Context) {
        let Some(mut n) = self.clone.take() else { return };
        if n.job.as_mut().is_some_and(|j| j.poll())
            && let Some(j) = n.job.take()
        {
            if j.done == Some(true) {
                let to = n.to();
                self.open_folder(to.clone(), ctx);
                // (What's to be done next is there: the environment, the packages.)
                self.side = Some(if to.join("manage.py").is_file() { Side::Django } else { Side::Files });
                self.say(format!("{}: {}", t("Скачано", "Downloaded"), n.name.trim()));
                return;
            }
            n.wrong = Some(j.lines.iter().filter(|l| !l.starts_with("$ ") && !l.contains('%')).cloned().collect::<Vec<_>>().join("\n"));
        }
        let (mut close, mut browse, mut go, mut by_hand) = (false, false, false, false);
        let m = egui::Modal::new("clone".into()).show(ctx, |ui| {
            ui.set_width(500.0f32.min(ctx.content_rect().width() - 60.0));
            ui.heading(t("Клонировать репозиторий", "Clone a repository"));
            ui.add_space(6.0);
            let busy = n.job.is_some();
            ui.add_enabled_ui(!busy, |ui| {
                ui.label(t("Адрес: с GitHub, GitLab или своего сервера", "The address: from GitHub, GitLab or your own server"));
                let r = ui.add(egui::TextEdit::singleline(&mut n.url).id(Id::new("clone-url")).hint_text("https://github.com/django/django").desired_width(f32::INFINITY));
                if std::mem::take(&mut n.fresh) {
                    r.request_focus();
                }
                if r.changed() {
                    n.wrong = None;
                    if !n.named {
                        n.name = git::folder_name(&git::address(&n.url));
                    }
                }
                go = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.add_space(6.0);
                egui::Grid::new("clone-to").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                    ui.label(t("Где", "Where"));
                    ui.horizontal(|ui| {
                        browse = ui.button(t("Выбрать…", "Choose…")).clicked();
                        ui.add(egui::Label::new(n.parent.to_string_lossy()).truncate());
                    });
                    ui.end_row();
                    ui.label(t("Папка", "Folder"));
                    if ui.add(egui::TextEdit::singleline(&mut n.name).id(Id::new("clone-name")).desired_width(260.0)).changed() {
                        n.named = !n.name.trim().is_empty();
                    }
                    ui.end_row();
                });
            });
            ui.add_space(6.0);
            if let Some(j) = &n.job {
                let (name, part) = progress(&j.lines).unwrap_or((t("Соединяюсь с сервером…", "Reaching the server…"), 0.0));
                ui.add(egui::ProgressBar::new(part).desired_height(6.0).fill(look::GREEN));
                ui.horizontal(|ui| {
                    ui.spinner();
                    let name = match name {
                        "Receiving objects" => t("Скачиваю", "Downloading"),
                        "Resolving deltas" => t("Собираю", "Putting it together"),
                        "Updating files" => t("Раскладываю файлы", "Writing the files"),
                        "Counting objects" | "Compressing objects" | "Enumerating objects" => t("Сервер готовит файлы", "The server prepares the files"),
                        x => x,
                    };
                    ui.weak(if part > 0.0 { format!("{name}: {:.0}%", part * 100.0) } else { name.into() });
                });
            }
            if let Some(w) = &n.wrong {
                self.boxed(ui, look::RED, |ui| {
                    ui.label(git::advice(w).unwrap_or(t("Не получилось.", "It didn't work.")));
                    ui.add(egui::Label::new(RichText::new(w).monospace().size(11.5)).wrap());
                    if git::wants_terminal(w) {
                        by_hand = ui.button(t("Выполнить в терминале", "Do it in the terminal")).clicked();
                    }
                });
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if let Some(j) = &n.job {
                    if ui.button(t("Остановить", "Stop")).clicked() {
                        j.stop();
                    }
                    return;
                }
                let why = n.cannot();
                go |= ui.add_enabled(why.is_none(), look::tinted(Ic::Clone, Some(t("Клонировать", "Clone")), look::GREEN)).clicked();
                close = ui.button(t("Отмена", "Cancel")).clicked();
                if let Some(w) = why {
                    ui.weak(w);
                }
            });
        });
        close |= n.job.is_none() && !browse && self.pick.is_none() && m.should_close();
        if browse {
            let d = self.chooser(Some(&n.parent));
            self.dialog(ctx, move || d.pick_folder().map(Pick::Parent));
        }
        let url = git::address(&n.url);
        if by_hand {
            let line = format!("git clone -- {} {}", crate::term::quote(Path::new(&url)), crate::term::quote(&n.to()));
            self.type_in_terminal(&line, ctx);
            self.say(t("Когда терминал закончит, откройте папку: Файл → Открыть папку", "When the terminal is done, open the folder: File → Open a folder"));
            return;
        }
        if go && n.job.is_none() && n.cannot().is_none() {
            n.wrong = None;
            n.job = Some(Job::start("git clone", vec![git::far("clone", &n.parent, &["clone", "--progress", "--", &url, &n.to().to_string_lossy()])], ctx));
        }
        if close { self.refocus = true } else { self.clone = Some(n) }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn percents() {
        let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(super::progress(&v(&["$ git clone", "Cloning into 'x'...", "remote: Counting objects:  50% (2/4)"])), Some(("Counting objects", 0.5)));
        assert_eq!(super::progress(&v(&["Receiving objects: 100% (4/4), 1.2 MiB | 60.00 KiB/s, done.", "warning: odd"])), Some(("Receiving objects", 1.0)));
        assert_eq!(super::progress(&v(&["Cloning into 'x'..."])), None);
    }
}
