//! The right click's menu over the text: of a file and of a notebook's cell.

use egui::{Event, Response, Ui};

use crate::actions::Act;
use crate::buffer::Buffer;
use crate::keys::{self, Cmd};
use crate::syntax::Lang;
use crate::t;
use crate::view::View;

/// What's chosen beyond the text itself.
pub enum Chosen {
    Cmd(Cmd),
    /// The system's clipboard is asked for; the text needs the focus.
    Paste,
    /// The text has done it.
    Done,
    Show,
    CopyPath,
}

pub struct What {
    pub lang: Lang,
    /// A language server is there to ask.
    pub known: bool,
    /// The file is on the disk.
    pub file: bool,
    pub cell: bool,
    /// From the last commit's.
    pub differs: bool,
    /// The test at the caret.
    pub test: Option<String>,
    /// A place to stop at can be here.
    pub stops: bool,
    /// The debugger has stopped.
    pub stopped: bool,
}

fn item(ui: &mut Ui, name: &str, keys: &str, on: bool) -> bool {
    ui.add_enabled(on, egui::Button::new(name).shortcut_text(crate::os::keys(keys))).clicked()
}

pub fn text(resp: &Response, b: &Buffer, view: &mut View, w: What) -> Option<Chosen> {
    let mut out = None;
    resp.context_menu(|ui| {
        ui.set_min_width(290.0);
        let cmd = |ui: &mut Ui, out: &mut Option<Chosen>, c: Cmd, name: &str, on: bool| {
            let row = keys::ALL.iter().find(|r| r.0 == c).unwrap();
            if ui.add_enabled(on, egui::Button::new(name).shortcut_text(keys::keys(row))).clicked() {
                *out = Some(Chosen::Cmd(c));
            }
        };
        let k = b.caret();
        let word = !k.empty() || !b.word_at(k.head).is_empty();
        let picked = b.carets.iter().any(|k| !k.empty());
        if w.cell {
            cmd(ui, &mut out, Cmd::RunCell, t("Выполнить блок", "Run the cell"), true);
            ui.separator();
        }
        if let Some(n) = &w.test {
            cmd(ui, &mut out, Cmd::TestHere, &format!("{} {n}", t("Запустить", "Run")), true);
            cmd(ui, &mut out, Cmd::DebugTest, &format!("{} {n}", t("Отладить", "Debug")), true);
            ui.separator();
        }
        if w.stops {
            cmd(ui, &mut out, Cmd::Break, t("Точка остановки", "Breakpoint"), true);
            if w.stopped {
                cmd(ui, &mut out, Cmd::RunToHere, t("Выполнить до этой строки", "Run to this line"), true);
                cmd(ui, &mut out, Cmd::Watch, t("Следить за выражением", "Watch the expression"), word);
            }
            ui.separator();
        }
        if w.known {
            cmd(ui, &mut out, Cmd::Define, t("Перейти к определению", "Go to the definition"), word);
            cmd(ui, &mut out, Cmd::References, t("Где используется", "Where it's used"), word);
            cmd(ui, &mut out, Cmd::Rename, t("Переименовать везде…", "Rename everywhere…"), word);
            cmd(ui, &mut out, Cmd::Fixes, t("Исправления…", "Fixes…"), true);
            ui.separator();
        }
        // (With nothing picked it's the line, as with the keys.)
        for (e, all, line, keys) in [(Event::Cut, t("Вырезать", "Cut"), t("Вырезать строку", "Cut the line"), "Ctrl+X"), (Event::Copy, t("Копировать", "Copy"), t("Копировать строку", "Copy the line"), "Ctrl+C")] {
            if item(ui, if picked { all } else { line }, keys, b.len() > 0) {
                view.todo.push(e);
                out = Some(Chosen::Done);
            }
        }
        if item(ui, t("Вставить", "Paste"), "Ctrl+V", true) {
            out = Some(Chosen::Paste);
        }
        cmd(ui, &mut out, Cmd::Act(Act::SelectAll), t("Выделить всё", "Select all"), b.len() > 0);
        ui.separator();
        cmd(ui, &mut out, Cmd::Act(Act::Undo), t("Отменить", "Undo"), b.can_undo());
        cmd(ui, &mut out, Cmd::Act(Act::Redo), t("Вернуть", "Redo"), b.can_redo());
        ui.separator();
        cmd(ui, &mut out, Cmd::Act(Act::Comment), t("Закомментировать строки", "Comment the lines"), true);
        ui.menu_button(t("Строки", "Lines"), |ui| {
            ui.set_min_width(250.0);
            for (a, ru, en) in [(Act::Duplicate, "Повторить", "Duplicate"), (Act::DeleteLine, "Удалить", "Delete"), (Act::MoveUp, "Переместить вверх", "Move up"), (Act::MoveDown, "Переместить вниз", "Move down"), (Act::Indent, "Сдвинуть вправо", "Indent"), (Act::Outdent, "Сдвинуть влево", "Outdent")] {
                cmd(ui, &mut out, Cmd::Act(a), t(ru, en), true);
            }
        });
        ui.menu_button(t("Выделение", "Selection"), |ui| {
            ui.set_min_width(290.0);
            cmd(ui, &mut out, Cmd::Act(Act::Grow), t("Расширить по смыслу", "Grow by meaning"), true);
            cmd(ui, &mut out, Cmd::Act(Act::NextSame), t("Добавить следующее такое же", "Add the next of the same"), word);
            cmd(ui, &mut out, Cmd::Act(Act::AllSame), t("Все такие же", "All of the same"), word);
            ui.separator();
            cmd(ui, &mut out, Cmd::Act(Act::Upper), t("ВЕРХНИЙ РЕГИСТР", "UPPER CASE"), word);
            cmd(ui, &mut out, Cmd::Act(Act::Lower), t("нижний регистр", "lower case"), word);
        });
        if w.known && !w.cell && matches!(w.lang, Lang::Python | Lang::Html | Lang::Css | Lang::Js | Lang::Ts | Lang::Tsx | Lang::Json) {
            cmd(ui, &mut out, Cmd::Format, t("Форматировать файл", "Format the file"), true);
        }
        ui.separator();
        cmd(ui, &mut out, Cmd::Find, t("Найти в файле", "Find in the file"), true);
        cmd(ui, &mut out, Cmd::Search, t("Найти в проекте", "Find in the project"), true);
        if w.file {
            ui.separator();
            if w.differs {
                cmd(ui, &mut out, Cmd::CompareFile, t("Сравнить с последним коммитом", "Compare with the last commit"), true);
            }
            if ui.button(t("Скопировать путь", "Copy the path")).clicked() {
                out = Some(Chosen::CopyPath);
            }
            if ui.button(crate::os::show_name()).clicked() {
                out = Some(Chosen::Show);
            }
        }
    });
    out
}
