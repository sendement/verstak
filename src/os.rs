//! What differs between Linux, macOS and Windows, in one place.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The path with links followed. (On Windows without `\\?\`, which other
/// programs don't take.)
pub fn real(p: &Path) -> PathBuf {
    match p.canonicalize() {
        Ok(p) => simple(p),
        Err(_) => p.to_path_buf(),
    }
}

fn simple(p: PathBuf) -> PathBuf {
    if !cfg!(windows) {
        return p;
    }
    let s = p.to_string_lossy();
    if let Some(net) = s.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{net}").into();
    }
    match s.strip_prefix(r"\\?\") {
        Some(r) if r.as_bytes().get(1) == Some(&b':') => r.into(),
        _ => p,
    }
}

/// A program run aside: no console window of its own flashes up on Windows.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
    c
}

/// Programs of our own.
pub fn own_bin() -> PathBuf {
    std::env::var_os("VERSTAK_BIN").map(PathBuf::from).unwrap_or_else(|| dirs::data_local_dir().unwrap_or_default().join("verstak").join("bin"))
}

/// Where programs are besides PATH. (A program started from macOS's Dock
/// gets a bare PATH, without Homebrew's and the user's own.)
fn more() -> Vec<PathBuf> {
    let home = dirs::home_dir().unwrap_or_default();
    let mut v = vec![home.join(".local/bin"), home.join(".cargo/bin")];
    if cfg!(target_os = "macos") {
        v.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    if cfg!(windows) {
        v.extend(["ProgramFiles", "LOCALAPPDATA"].iter().filter_map(std::env::var_os).map(|d| PathBuf::from(d).join("nodejs")));
        v.extend(std::env::var_os("ProgramFiles").map(|d| PathBuf::from(d).join("Git/cmd")));
        // (winget and scoop. One started before an installation has the old PATH.)
        v.extend(std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Microsoft/WinGet/Links")));
        v.push(home.join("scoop/shims"));
    }
    v.push(own_bin());
    v
}

pub fn path() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
    for d in more() {
        if !v.contains(&d) && d.is_dir() {
            v.push(d);
        }
    }
    v
}

/// At the start, while there's one thread: the programs started from here
/// find each other too.
pub fn widen_path() {
    if let Ok(p) = std::env::join_paths(path()) {
        unsafe { std::env::set_var("PATH", p) };
    }
}

pub fn find(name: &str) -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) { [".exe", ".cmd"].iter().map(|e| format!("{name}{e}")).collect() } else { vec![name.into()] };
    path().iter().flat_map(|d| names.iter().map(|n| d.join(n))).find(|p| p.is_file())
}

/// A browser that can show a page in a window without its bars.
pub fn browser() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        return ["Vivaldi", "Google Chrome", "Chromium", "Brave Browser", "Microsoft Edge"].iter().map(|n| PathBuf::from(format!("/Applications/{n}.app/Contents/MacOS/{n}"))).find(|p| p.is_file());
    }
    let named = ["vivaldi-stable", "vivaldi", "chromium", "chromium-browser", "google-chrome-stable", "google-chrome", "brave", "brave-browser", "microsoft-edge-stable", "msedge", "chrome"].iter().find_map(|b| find(b));
    if named.is_some() || !cfg!(windows) {
        return named;
    }
    // (Not on PATH there. Edge comes with Windows.)
    let roots: Vec<PathBuf> = ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"].iter().filter_map(std::env::var_os).map(PathBuf::from).collect();
    ["Vivaldi/Application/vivaldi.exe", "Google/Chrome/Application/chrome.exe", "BraveSoftware/Brave-Browser/Application/brave.exe", "Microsoft/Edge/Application/msedge.exe"].iter().flat_map(|p| roots.iter().map(move |r| r.join(p))).find(|p| p.is_file())
}

/// The system's language is Russian.
pub fn russian() -> bool {
    // (A variable set by hand goes first everywhere.)
    let named = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|k| std::env::var(k).ok()).find(|v| !v.is_empty());
    #[cfg(any(windows, target_os = "macos"))]
    let named = named.or_else(sys_locale::get_locale);
    named.is_some_and(|v| v.starts_with("ru"))
}

/// Keys written as the system writes them: ⌘⇧P on macOS.
pub fn keys(s: &str) -> String {
    if cfg!(target_os = "macos") { mac_keys(s) } else { s.to_string() }
}

fn mac_keys(s: &str) -> String {
    s.replace("Ctrl+", "⌘").replace("Shift+", "⇧").replace("Alt+", "⌥")
}

/// Ended, with what it has started.
pub fn kill(pid: u32, hard: bool) {
    if pid == 0 {
        return;
    }
    #[cfg(unix)]
    unsafe {
        libc::kill(-(pid as i32), if hard { libc::SIGKILL } else { libc::SIGTERM });
    }
    #[cfg(windows)]
    {
        let _ = hard;
        let _ = command("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).stdin(Stdio::null()).output();
    }
}

/// A group of its own, for `kill` to end the whole of it.
pub fn group(c: &mut Command) {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(c, 0);
    #[cfg(not(unix))]
    let _ = c;
}

pub fn show_name() -> &'static str {
    use crate::t;
    if cfg!(windows) { t("Показать в проводнике", "Show in Explorer") } else if cfg!(target_os = "macos") { t("Показать в Finder", "Show in Finder") } else { t("Показать в файловом менеджере", "Show in the file manager") }
}

/// Shown in the system's file manager, picked there.
pub fn show(p: &Path) {
    #[cfg(windows)]
    {
        // (Explorer has quoting of its own: the quotes go inside the argument.)
        let mut c = command("explorer.exe");
        std::os::windows::process::CommandExt::raw_arg(&mut c, format!("/select,\"{}\"", p.display()));
        let _ = c.spawn();
    }
    #[cfg(target_os = "macos")]
    launch(Path::new("open"), &["-R".into(), p.to_string_lossy().into_owned()]);
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let p = p.to_path_buf();
        std::thread::spawn(move || {
            let item = format!("array:string:{}", url(&p));
            let shown = command("dbus-send").args(["--session", "--print-reply", "--dest=org.freedesktop.FileManager1", "/org/freedesktop/FileManager1", "org.freedesktop.FileManager1.ShowItems", &item, "string:"]).stdin(Stdio::null()).output();
            if !shown.is_ok_and(|o| o.status.success()) {
                launch(Path::new("xdg-open"), &[p.parent().unwrap_or(&p).to_string_lossy().into_owned()]);
            }
        });
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn url(p: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let s: String = p.as_os_str().as_bytes().iter().map(|&b| if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    format!("file://{s}")
}

/// Started and left to itself.
pub fn launch(program: &Path, args: &[String]) -> bool {
    match command(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        Ok(mut c) => {
            std::thread::spawn(move || c.wait());
            true
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_keys() {
        let d = real(&std::env::temp_dir());
        assert!(d.is_absolute() && !d.to_string_lossy().starts_with(r"\\?\"), "{d:?}");
        assert_eq!(real(Path::new("no/such")), Path::new("no/such"));
        assert_eq!(mac_keys("Файлы   Ctrl+Shift+E"), "Файлы   ⌘⇧E");
        #[cfg(all(unix, not(target_os = "macos")))]
        assert_eq!(url(Path::new("/a b/я,1.py")), "file:///a%20b/%D1%8F%2C1.py");
        assert!(find("no-such-program").is_none());
        assert!(find(if cfg!(windows) { "cmd" } else { "sh" }).is_some());
    }
}
