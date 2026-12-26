//! The commands and their keys (the same as in zapros where both have
//! them).

use egui::{Key, KeyboardShortcut, Modifiers};

use crate::actions::Act;
use crate::t;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    OpenFolder,
    OpenFile,
    QuickOpen,
    Commands,
    GotoLine,
    NewTab,
    Save,
    SaveAs,
    CloseTab,
    NextTab,
    PrevTab,
    SidePanel,
    Files,
    Search,
    Find,
    Replace,
    Bigger,
    Smaller,
    NextSpace,
    PrevSpace,
    NewNotebook,
    RunCell,
    RunCellNext,
    NewProject,
    Django,
    Tests,
    TestAll,
    TestHere,
    TestAgain,
    TestFailed,
    Run,
    Stop,
    /// The debugger.
    Debug,
    DebugTest,
    Break,
    Resume,
    StepOver,
    StepInto,
    StepOut,
    RunToHere,
    Pause,
    Watch,
    Site,
    Terminal,
    Models,
    Release,
    /// The code's hints and what's asked about it.
    Hints,
    Define,
    Back,
    References,
    Rename,
    Fixes,
    Format,
    NextWrong,
    PrevWrong,
    SetUpHints,
    FormatOnSave,
    Git,
    GitPull,
    GitPush,
    GitBranch,
    GitClone,
    CompareFile,
    NextChange,
    PrevChange,
    Act(Act),
}

const C: Modifiers = Modifiers::COMMAND;
const A: Modifiers = Modifiers::ALT;
const CS: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);
const CA: Modifiers = Modifiers::COMMAND.plus(Modifiers::ALT);
const AS: Modifiers = Modifiers::ALT.plus(Modifiers::SHIFT);
const CAS: Modifiers = CA.plus(Modifiers::SHIFT);
const N: Modifiers = Modifiers::NONE;

type Row = (Cmd, &'static str, &'static str, &'static [(Modifiers, Key)]);

pub const ALL: &[Row] = &[
    (Cmd::QuickOpen, "Найти файл проекта по имени", "Find a project's file by name", &[(C, Key::P)]),
    (Cmd::Commands, "Палитра команд", "Command palette", &[(CS, Key::P), (N, Key::F1)]),
    (Cmd::GotoLine, "Перейти к строке", "Go to line", &[(C, Key::G)]),
    (Cmd::OpenFolder, "Открыть папку…", "Open a folder…", &[(CS, Key::O)]),
    (Cmd::OpenFile, "Открыть файл…", "Open a file…", &[(C, Key::O)]),
    (Cmd::NewTab, "Новая вкладка", "New tab", &[(C, Key::N), (C, Key::T)]),
    (Cmd::Save, "Сохранить", "Save", &[(C, Key::S)]),
    (Cmd::SaveAs, "Сохранить как…", "Save as…", &[(CS, Key::S)]),
    (Cmd::CloseTab, "Закрыть вкладку", "Close the tab", &[(C, Key::W)]),
    (Cmd::NextTab, "Следующая вкладка", "Next tab", &[(C, Key::Tab), (C, Key::PageDown)]),
    (Cmd::PrevTab, "Предыдущая вкладка", "Previous tab", &[(CS, Key::Tab), (C, Key::PageUp)]),
    (Cmd::NextSpace, "Следующее пространство", "Next workspace", &[(CA, Key::PageDown)]),
    (Cmd::PrevSpace, "Предыдущее пространство", "Previous workspace", &[(CA, Key::PageUp)]),
    (Cmd::NewNotebook, "Новый блокнот", "New notebook", &[(CA, Key::N)]),
    (Cmd::RunCell, "Блокнот: выполнить блок", "Notebook: run the cell", &[]),
    (Cmd::RunCellNext, "Блокнот: выполнить блок и перейти к следующему", "Notebook: run the cell and go to the next", &[]),
    (Cmd::SidePanel, "Показать / скрыть боковую панель", "Show / hide the side panel", &[(C, Key::B)]),
    (Cmd::Files, "Файлы", "Files", &[(CS, Key::E)]),
    (Cmd::Search, "Поиск по проекту", "Search the project", &[(CS, Key::F)]),
    (Cmd::Find, "Найти", "Find", &[(C, Key::F)]),
    (Cmd::Replace, "Найти и заменить", "Find and replace", &[(C, Key::H)]),
    (Cmd::Bigger, "Шрифт крупнее", "Bigger font", &[(C, Key::Plus), (C, Key::Equals)]),
    (Cmd::Smaller, "Шрифт мельче", "Smaller font", &[(C, Key::Minus)]),
    (Cmd::NewProject, "Новый проект Django…", "New Django project…", &[(CS, Key::N)]),
    (Cmd::Django, "Проект: запуск и пакеты", "Project: running and packages", &[(CS, Key::D)]),
    (Cmd::Tests, "Тесты", "Tests", &[(CS, Key::T)]),
    (Cmd::TestHere, "Тесты: запустить тест у курсора", "Tests: run the test at the caret", &[(C, Key::F5)]),
    (Cmd::TestAgain, "Тесты: повторить последний запуск", "Tests: run the last ones again", &[(CS, Key::F5)]),
    (Cmd::TestFailed, "Тесты: запустить упавшие", "Tests: run those that failed", &[]),
    (Cmd::TestAll, "Тесты: запустить все", "Tests: run all", &[]),
    (Cmd::Run, "Запустить сайт (или перезапустить)", "Run the site (or restart)", &[(N, Key::F5)]),
    (Cmd::Stop, "Остановить сайт", "Stop the site", &[(Modifiers::SHIFT, Key::F5)]),
    (Cmd::Debug, "Отладка: запустить сайт под отладчиком", "Debug: run the site with the debugger", &[(N, Key::F7)]),
    (Cmd::DebugTest, "Отладка: тест у курсора", "Debug: the test at the caret", &[(C, Key::F7)]),
    (Cmd::Break, "Отладка: точка остановки (поставить / убрать)", "Debug: breakpoint (put / take away)", &[(N, Key::F9)]),
    (Cmd::Resume, "Отладка: продолжить", "Debug: continue", &[]),
    (Cmd::StepOver, "Отладка: следующая строка", "Debug: step over", &[(N, Key::F10)]),
    (Cmd::StepInto, "Отладка: войти в функцию", "Debug: step into", &[(N, Key::F11)]),
    (Cmd::StepOut, "Отладка: выйти из функции", "Debug: step out", &[(Modifiers::SHIFT, Key::F11)]),
    (Cmd::RunToHere, "Отладка: выполнить до курсора", "Debug: run to the caret", &[(C, Key::F10)]),
    (Cmd::Pause, "Отладка: приостановить", "Debug: pause", &[]),
    (Cmd::Watch, "Отладка: следить за выражением", "Debug: watch the expression", &[]),
    (Cmd::Site, "Открыть окно сайта", "Open the site's window", &[(N, Key::F6)]),
    (Cmd::Terminal, "Терминал", "Terminal", &[(C, Key::Backtick), (N, Key::F4)]),
    (Cmd::Models, "Модели и запросы (ORM)", "Models and queries (ORM)", &[(CS, Key::M)]),
    (Cmd::Release, "Собрать релиз…", "Build a release…", &[(CS, Key::R)]),
    (Cmd::Hints, "Код: подсказать", "Code: suggest", if cfg!(target_os = "macos") { &[(Modifiers::MAC_CMD.plus(A), Key::Space)] } else { &[(C, Key::Space)] }),
    (Cmd::Define, "Код: перейти к определению", "Code: go to the definition", &[(N, Key::F12)]),
    (Cmd::Back, "Код: вернуться, откуда перешли", "Code: back to where you were", &[(CA, Key::ArrowLeft)]),
    (Cmd::References, "Код: где используется", "Code: find where it's used", &[(Modifiers::SHIFT, Key::F12)]),
    (Cmd::Rename, "Код: переименовать везде…", "Code: rename everywhere…", &[(N, Key::F2)]),
    (Cmd::Fixes, "Код: исправления", "Code: fixes", &[(A, Key::Enter)]),
    (Cmd::Format, "Код: форматировать файл", "Code: format the file", &[(AS, Key::F)]),
    (Cmd::NextWrong, "Код: следующая ошибка", "Code: next problem", &[(N, Key::F8)]),
    (Cmd::PrevWrong, "Код: предыдущая ошибка", "Code: previous problem", &[(Modifiers::SHIFT, Key::F8)]),
    (Cmd::FormatOnSave, "Код: форматировать при сохранении (вкл / выкл)", "Code: format on save (on / off)", &[]),
    (Cmd::SetUpHints, "Код: установить подсказки и проверку", "Code: set up hints and checks", &[]),
    (Cmd::Git, "Git: изменения, коммит, история", "Git: changes, commit, history", &[(CS, Key::G)]),
    (Cmd::GitPull, "Git: получить с сервера (pull)", "Git: pull", &[]),
    (Cmd::GitPush, "Git: отправить на сервер (push)", "Git: push", &[]),
    (Cmd::GitClone, "Клонировать репозиторий…", "Clone a repository…", &[]),
    (Cmd::GitBranch, "Git: новая ветка…", "Git: new branch…", &[]),
    (Cmd::CompareFile, "Git: сравнить файл с последним коммитом", "Git: compare the file with the last commit", &[]),
    (Cmd::NextChange, "Git: следующее изменение", "Git: next change", &[(A, Key::F5)]),
    (Cmd::PrevChange, "Git: предыдущее изменение", "Git: previous change", &[(AS, Key::F5)]),
    (Cmd::Act(Act::Undo), "Отменить", "Undo", &[(C, Key::Z)]),
    (Cmd::Act(Act::Redo), "Вернуть", "Redo", &[(CS, Key::Z), (C, Key::Y)]),
    (Cmd::Act(Act::SelectAll), "Выделить всё", "Select all", &[(C, Key::A)]),
    (Cmd::Act(Act::SelectLine), "Выделить строку", "Select the line", &[(C, Key::L)]),
    (Cmd::Act(Act::Comment), "Закомментировать строки", "Comment the lines", &[(C, Key::Slash)]),
    (Cmd::Act(Act::Duplicate), "Повторить строку", "Duplicate the line", &[(C, Key::D)]),
    (Cmd::Act(Act::DeleteLine), "Удалить строку", "Delete the line", &[(CS, Key::K)]),
    (Cmd::Act(Act::LineBelow), "Новая строка ниже", "New line below", &[(C, Key::Enter)]),
    (Cmd::Act(Act::MoveUp), "Переместить строки вверх", "Move the lines up", &[(AS, Key::ArrowUp), (A, Key::ArrowUp)]),
    (Cmd::Act(Act::MoveDown), "Переместить строки вниз", "Move the lines down", &[(AS, Key::ArrowDown), (A, Key::ArrowDown)]),
    (Cmd::Act(Act::NextSame), "Курсоры: добавить следующее такое же", "Carets: add the next of the same", &[(A, Key::J)]),
    (Cmd::Act(Act::AllSame), "Курсоры: на все такие же", "Carets: on all of the same", &[(CAS, Key::J)]),
    (Cmd::Act(Act::CaretUp), "Курсоры: добавить строкой выше", "Carets: add a line up", &[(CA, Key::ArrowUp)]),
    (Cmd::Act(Act::CaretDown), "Курсоры: добавить строкой ниже", "Carets: add a line down", &[(CA, Key::ArrowDown)]),
    (Cmd::Act(Act::Grow), "Расширить выделение по смыслу", "Grow the selection by meaning", &[(AS, Key::ArrowRight)]),
    (Cmd::Act(Act::Upper), "ВЕРХНИЙ РЕГИСТР", "UPPER CASE", &[]),
    (Cmd::Act(Act::Lower), "нижний регистр", "lower case", &[]),
    (Cmd::Act(Act::Indent), "Сдвинуть строки вправо", "Indent the lines", &[(C, Key::CloseBracket)]),
    (Cmd::Act(Act::Outdent), "Сдвинуть строки влево", "Outdent the lines", &[(C, Key::OpenBracket)]),
];

pub fn name(r: &Row) -> &'static str {
    t(r.1, r.2)
}

pub fn keys(r: &Row) -> String {
    let s = r.3.first().map(|(m, k)| KeyboardShortcut::new(*m, *k).format(if cfg!(target_os = "macos") { &egui::ModifierNames::SYMBOLS } else { &egui::ModifierNames::NAMES }, cfg!(target_os = "macos"))).unwrap_or_default();
    // (Signs as they're on the keys.)
    [("Slash", "/"), ("CloseBracket", "]"), ("OpenBracket", "["), ("Backtick", "`"), ("Plus", "+"), ("Minus", "-")].iter().fold(s, |s, (name, sign)| s.strip_suffix(name).map(|p| format!("{p}{sign}")).unwrap_or(s))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Focus {
    Text,
    /// A notebook's cell: Ctrl+Enter and Shift+Enter run it.
    Cell,
    /// A field: Ctrl+Z there is its own.
    Field,
    /// Nearly every key is the shell's.
    Terminal,
}

/// The commands whose keys are pressed, by what has the focus.
pub fn pressed(ctx: &egui::Context, focus: Focus) -> Vec<Cmd> {
    ctx.input_mut(|i| {
        let mut v = Vec::new();
        i.events.retain(|e| {
            let egui::Event::Key { key, pressed: true, modifiers, .. } = e else { return true };
            if focus == Focus::Cell && *key == Key::Enter && (modifiers.matches_exact(C) || modifiers.matches_exact(Modifiers::SHIFT)) {
                v.push(if modifiers.shift { Cmd::RunCellNext } else { Cmd::RunCell });
                return false;
            }
            let hit = ALL.iter().find(|r| r.3.iter().any(|(m, k)| k == key && modifiers.matches_exact(*m))).filter(|r| match focus {
                Focus::Text | Focus::Cell => true,
                Focus::Field => !matches!(r.0, Cmd::Act(_) | Cmd::Hints | Cmd::Rename | Cmd::Fixes | Cmd::Format),
                Focus::Terminal => matches!(r.0, Cmd::Terminal | Cmd::Run | Cmd::Stop | Cmd::Site),
            });
            v.extend(hit.map(|r| r.0));
            hit.is_none()
        });
        v
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn no_key_twice() {
        let mut v: Vec<_> = super::ALL.iter().flat_map(|r| r.3.iter().map(|k| format!("{k:?}"))).collect();
        let n = v.len();
        v.sort();
        v.dedup();
        assert_eq!(v.len(), n);
    }
}
