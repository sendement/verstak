//! A terminal: the system's shell with the project's venv switched on.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, Event, EventFilter, FontId, Id, Key, Modifiers, Rect, Sense, Ui, pos2, vec2};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::themes::{Scheme, c, mix};

pub struct Term {
    screen: Arc<Mutex<vt100::Parser>>,
    master: Box<dyn MasterPty + Send>,
    out: Arc<Mutex<Box<dyn Write + Send>>>,
    child: Box<dyn Child + Send + Sync>,
    size: (u16, u16),
    back: usize,
    pub focus: bool,
}

fn nz(n: u16) -> std::num::NonZeroU16 {
    std::num::NonZeroU16::new(n).unwrap_or(std::num::NonZeroU16::MIN)
}

fn shell() -> String {
    // (Tests stay away from the user's own shell, its setup and history.)
    if cfg!(test) {
        "/bin/sh".into()
    } else if cfg!(windows) { "powershell.exe".into() } else { std::env::var("SHELL").unwrap_or("/bin/sh".into()) }
}

/// A path as the shell takes it.
pub fn quote(p: &Path) -> String {
    let p = p.to_string_lossy();
    if cfg!(windows) {
        format!("'{}'", p.replace('\'', "''"))
    } else if shell().ends_with("fish") {
        format!("'{}'", p.replace('\\', "\\\\").replace('\'', "\\'"))
    } else {
        format!("'{}'", p.replace('\'', "'\\''"))
    }
}

pub fn id() -> Id {
    Id::new("terminal")
}

impl Term {
    pub fn start(dir: &Path, venv: Option<&Path>, ctx: &egui::Context) -> Result<Self, String> {
        let e = |e: anyhow::Error| e.to_string();
        let size = (24, 100);
        let pair = native_pty_system().openpty(PtySize { rows: size.0, cols: size.1, pixel_width: 0, pixel_height: 0 }).map_err(e)?;
        let shell = shell();
        let mut cmd = CommandBuilder::new(&shell);
        cmd.cwd(dir);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env_remove("VIRTUAL_ENV");
        if cfg!(windows) {
            // (The venv's own script may run, whatever the system's rule.)
            cmd.args(["-NoLogo", "-ExecutionPolicy", "Bypass"]);
        }
        let mut first = String::new();
        if let Some(v) = venv {
            if shell.ends_with("fish") {
                cmd.args(["-C", &format!("source {}", quote(&v.join("bin/activate.fish")))]);
            } else if cfg!(windows) {
                first = format!("& {}\r", quote(&v.join("Scripts\\Activate.ps1")));
            } else {
                first = format!(". {}\r", quote(&v.join("bin/activate")));
            }
        }
        let child = pair.slave.spawn_command(cmd).map_err(e)?;
        drop(pair.slave);
        let mut read = pair.master.try_clone_reader().map_err(e)?;
        let mut out = pair.master.take_writer().map_err(e)?;
        let _ = out.write_all(first.as_bytes());
        let out = Arc::new(Mutex::new(out));
        let screen = Arc::new(Mutex::new(vt100::Parser::new(nz(size.0), nz(size.1), 5000)));
        let (s, ctx, back) = (screen.clone(), ctx.clone(), out.clone());
        std::thread::spawn(move || {
            let mut b = [0u8; 16384];
            while let Ok(n) = read.read(&mut b) {
                if n == 0 {
                    break;
                }
                let at = {
                    let mut p = s.lock().unwrap();
                    p.process(&b[..n]);
                    p.screen().cursor_position()
                };
                // (Programs ask what the terminal is and where the cursor
                // is; fish waits seconds for the answer.)
                let has = |q: &[u8]| b[..n].windows(q.len()).any(|w| w == q);
                let mut answer = String::new();
                if has(b"\x1b[6n") {
                    answer += &format!("\x1b[{};{}R", at.0 + 1, at.1 + 1);
                }
                if has(b"\x1b[c") || has(b"\x1b[0c") {
                    answer += "\x1b[?62;22c";
                }
                if !answer.is_empty() {
                    let mut o = back.lock().unwrap();
                    let _ = o.write_all(answer.as_bytes()).and_then(|_| o.flush());
                }
                ctx.request_repaint();
            }
            ctx.request_repaint();
        });
        Ok(Term { screen, master: pair.master, out, child, size, back: 0, focus: true })
    }

    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub fn send(&mut self, s: &str) {
        self.back = 0;
        let mut o = self.out.lock().unwrap();
        let _ = o.write_all(s.as_bytes()).and_then(|_| o.flush());
    }

    #[cfg(test)]
    pub fn text(&self) -> String {
        self.screen.lock().unwrap().screen().contents()
    }

    pub fn show(&mut self, ui: &mut Ui, scheme: &Scheme, size: f32) {
        let font = FontId::monospace(size);
        let (cw, row) = ui.fonts_mut(|f| (f.glyph_width(&font, '0'), f.row_height(&font)));
        let area = ui.available_rect_before_wrap();
        let resp = ui.interact(area, id(), Sense::click());
        ui.painter().rect_filled(area, 0.0, c(scheme.field));
        let inner = area.shrink2(vec2(6.0, 3.0));
        let want = (((inner.height() / row) as u16).clamp(2, 300), ((inner.width() / cw) as u16).clamp(10, 500));
        if want != self.size {
            self.size = want;
            let _ = self.master.resize(PtySize { rows: want.0, cols: want.1, pixel_width: 0, pixel_height: 0 });
            self.screen.lock().unwrap().screen_mut().set_size(nz(want.0), nz(want.1));
        }
        if resp.clicked() || std::mem::take(&mut self.focus) {
            resp.request_focus();
        }
        if resp.hovered() {
            let d = ui.input(|i| i.smooth_scroll_delta.y);
            if d != 0.0 {
                self.back = (self.back as f32 + d / row).round().max(0.0) as usize;
            }
        }
        let focused = resp.has_focus();
        if focused {
            ui.memory_mut(|m| m.set_focus_lock_filter(id(), EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true }));
            self.keys(ui);
            // (Letters of input methods and other layouts come only so.)
            ui.output_mut(|o| o.ime = Some(egui::output::IMEOutput { purpose: Default::default(), rect: area, cursor_rect: area, should_interrupt_composition: false }));
        }
        let mut p = self.screen.lock().unwrap();
        p.screen_mut().set_scrollback(self.back);
        self.back = p.screen().scrollback();
        let s = p.screen();
        let (fg, bg) = (c(scheme.text), c(scheme.field));
        for r in 0..self.size.0 {
            let mut job = LayoutJob::default();
            job.wrap.max_width = f32::INFINITY;
            let (mut run, mut last) = (String::new(), None);
            let mut put = |run: &mut String, f: Option<(Color32, Color32, bool)>| {
                if let Some((fg, bg, under)) = f.filter(|_| !run.is_empty()) {
                    let line = egui::Stroke::new(if under { 1.0 } else { 0.0 }, fg);
                    job.append(run, 0.0, TextFormat { font_id: font.clone(), color: fg, background: bg, underline: line, ..Default::default() });
                    run.clear();
                }
            };
            for col in 0..self.size.1 {
                let Some(cell) = s.cell(r, col) else { continue };
                if cell.is_wide_continuation() {
                    continue;
                }
                let mut f = colour(cell.fgcolor(), fg, scheme);
                let mut b = if cell.bgcolor() == vt100::Color::Default { Color32::TRANSPARENT } else { colour(cell.bgcolor(), bg, scheme) };
                if cell.inverse() {
                    (f, b) = (if b == Color32::TRANSPARENT { bg } else { b }, f);
                }
                if cell.dim() {
                    f = mix(f, bg, 0.45);
                }
                let look = Some((f, b, cell.underline()));
                if look != last {
                    put(&mut run, last);
                    last = look;
                }
                run.push_str(if cell.has_contents() { cell.contents() } else { " " });
            }
            put(&mut run, last);
            let g = ui.fonts_mut(|f| f.layout_job(job));
            ui.painter().with_clip_rect(area).galley(pos2(inner.left(), inner.top() + r as f32 * row), g, fg);
        }
        if self.back == 0 && !s.hide_cursor() {
            let (r, col) = s.cursor_position();
            let at = Rect::from_min_size(pos2(inner.left() + col as f32 * cw, inner.top() + r as f32 * row), vec2(cw, row));
            if focused {
                ui.painter().rect_filled(at, 1.0, c(scheme.accent).gamma_multiply(0.6));
            } else {
                ui.painter().rect_stroke(at, 1.0, egui::Stroke::new(1.0, c(scheme.weak)), egui::StrokeKind::Inside);
            }
        }
        drop(p);
        ui.advance_cursor_after_rect(area);
    }

    fn keys(&mut self, ui: &Ui) {
        let (events, mods) = ui.input(|i| (i.filtered_events(&EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true }), i.modifiers));
        let (app, paste) = {
            let p = self.screen.lock().unwrap();
            (p.screen().application_cursor(), p.screen().bracketed_paste())
        };
        for e in events {
            match e {
                Event::Text(t) | Event::Ime(egui::ImeEvent::Commit(t)) => self.send(&if mods.alt { format!("\x1b{t}") } else { t }),
                Event::Paste(t) => {
                    let t = t.replace("\r\n", "\r").replace('\n', "\r").replace("\x1b[201~", "");
                    self.send(&if paste { format!("\x1b[200~{t}\x1b[201~") } else { t });
                }
                // (Ctrl+C stops what's running; with Shift it copies.)
                Event::Copy if mods.shift => {
                    let t = self.screen.lock().unwrap().screen().contents();
                    ui.ctx().copy_text(t);
                }
                Event::Copy => self.send("\x03"),
                Event::Cut => self.send("\x18"),
                Event::Key { key, pressed: true, modifiers, .. } => {
                    if let Some(s) = code(key, modifiers, app) {
                        self.send(&s);
                    }
                }
                _ => {}
            }
        }
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What a key sends.
fn code(key: Key, m: Modifiers, app: bool) -> Option<String> {
    let arrow = |l: char| match (m.ctrl, m.alt, m.shift) {
        (false, false, false) => format!("\x1b{}{l}", if app { 'O' } else { '[' }),
        (ctrl, alt, shift) => format!("\x1b[1;{}{l}", 1 + shift as u8 + 2 * alt as u8 + 4 * ctrl as u8),
    };
    Some(match key {
        Key::Enter => "\r".into(),
        Key::Tab if m.shift => "\x1b[Z".into(),
        Key::Tab => "\t".into(),
        Key::Backspace if m.ctrl => "\x17".into(),
        Key::Backspace => "\x7f".into(),
        Key::Escape => "\x1b".into(),
        Key::ArrowUp => arrow('A'),
        Key::ArrowDown => arrow('B'),
        Key::ArrowRight => arrow('C'),
        Key::ArrowLeft => arrow('D'),
        Key::Home => arrow('H'),
        Key::End => arrow('F'),
        Key::Delete => "\x1b[3~".into(),
        Key::PageUp => "\x1b[5~".into(),
        Key::PageDown => "\x1b[6~".into(),
        k if m.ctrl && !m.alt => {
            let n = k.name();
            let ch = n.bytes().next().filter(|b| n.len() == 1 && b.is_ascii_uppercase())?;
            ((ch - b'A' + 1) as char).to_string()
        }
        _ => return None,
    })
}

fn colour(col: vt100::Color, usual: Color32, s: &Scheme) -> Color32 {
    let base = |i: u8| {
        let dark: [[u8; 3]; 16] = [[70, 74, 82], [224, 92, 92], [120, 190, 100], [222, 178, 80], [90, 150, 230], [190, 120, 210], [70, 185, 190], [200, 204, 210], [120, 126, 136], [245, 120, 115], [150, 215, 125], [240, 205, 110], [125, 180, 250], [215, 150, 235], [110, 215, 215], [240, 242, 245]];
        let c0 = c(dark[i as usize]);
        if s.dark || matches!(i, 0 | 8) { c0 } else { mix(c0, Color32::BLACK, 0.35) }
    };
    match col {
        vt100::Color::Default => usual,
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
        vt100::Color::Idx(i @ 0..16) => base(i),
        vt100::Color::Idx(i @ 16..232) => {
            let n = i - 16;
            let v = |x: u8| if x == 0 { 0 } else { 55 + x * 40 };
            Color32::from_rgb(v(n / 36), v(n / 6 % 6), v(n % 6))
        }
        vt100::Color::Idx(i) => Color32::from_gray(8 + (i - 232) * 10),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_shell_answers() {
        let mut t = Term::start(Path::new("/"), None, &Default::default()).unwrap();
        t.send("printf 'a%sb\\n' \"$((40 + 2))\" || echo\r");
        for _ in 0..1000 {
            if t.text().contains("a42b") {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("{}", t.text());
    }

    #[test]
    fn keys_as_sent() {
        assert_eq!(code(Key::D, Modifiers::CTRL, false).unwrap(), "\x04");
        assert_eq!(code(Key::ArrowUp, Modifiers::NONE, true).unwrap(), "\x1bOA");
        assert_eq!(code(Key::ArrowRight, Modifiers::CTRL, false).unwrap(), "\x1b[1;5C");
        assert_eq!(code(Key::A, Modifiers::NONE, false), None);
    }
}
