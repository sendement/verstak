//! Programs run in the background, their output line by line; a run is a
//! list of steps, and one that failed can go on from the failed step.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::Arc;

use crate::os;
pub use crate::os::{find, kill};

#[derive(Clone)]
pub enum What {
    Run { program: PathBuf, args: Vec<String>, env: Vec<(String, String)> },
    Do(Arc<dyn Fn() -> Result<(), String> + Send + Sync>),
}

#[derive(Clone)]
pub struct Step {
    pub title: String,
    pub dir: PathBuf,
    pub what: What,
}

impl Step {
    pub fn run(title: impl Into<String>, dir: &Path, program: impl Into<PathBuf>, args: &[&str]) -> Self {
        Step { title: title.into(), dir: dir.into(), what: What::Run { program: program.into(), args: args.iter().map(|a| a.to_string()).collect(), env: Vec::new() } }
    }
    /// (Not shown in the output: for passwords.)
    pub fn env(mut self, k: &str, v: &str) -> Self {
        if let What::Run { env, .. } = &mut self.what {
            env.push((k.into(), v.into()));
        }
        self
    }
    pub fn make(title: impl Into<String>, f: impl Fn() -> Result<(), String> + Send + Sync + 'static) -> Self {
        Step { title: title.into(), dir: PathBuf::new(), what: What::Do(Arc::new(f)) }
    }
}

enum Msg {
    Step(usize),
    Line(String),
    /// The last line written over (a progress in percents).
    Over(String),
    End(bool),
}

pub struct Job {
    pub title: String,
    pub steps: Vec<Step>,
    pub lines: Vec<String>,
    /// The step running, or the one that failed.
    pub at: usize,
    /// How it ended.
    pub done: Option<bool>,
    rx: Receiver<Msg>,
    pid: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    /// What ends it instead of a signal: containers don't go with `compose`.
    pub end: Option<Step>,
    /// Ended at once and whole: stopped by the debugger, a program can't
    /// answer when it's asked to end.
    pub hard: bool,
}

const KEEP: usize = 20_000;

/// Without colours and other terminal signs.
pub fn plain(s: &str) -> String {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"\x1b\[[0-9;?]*[A-Za-z]|\x1b\][^\x07]*\x07|[\x00-\x08\x0b-\x1f]").unwrap());
    let s = s.trim_end_matches(['\r', '\n']);
    re.replace_all(s.rsplit('\r').next().unwrap_or(s), "").replace('\t', "    ")
}

/// What's read, by lines; `true`: the line takes the place of the last one
/// (which ended with a lone `\r`).
fn lines(mut r: impl BufRead, mut f: impl FnMut(&[u8], bool)) {
    let mut line: Vec<u8> = Vec::new();
    // (A `\r` is seen, what's after it isn't yet.)
    let (mut cr, mut over, mut told) = (false, false, false);
    loop {
        let b = match r.fill_buf() {
            Ok(b) if !b.is_empty() => b.to_vec(),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            _ => break,
        };
        r.consume(b.len());
        for ch in b {
            if cr && ch != b'\r' {
                cr = false;
                if ch != b'\n' && !line.is_empty() {
                    f(&line, std::mem::replace(&mut over, true));
                    line.clear();
                }
            }
            match ch {
                b'\r' => cr = true,
                // (Its text has been told already.)
                b'\n' if std::mem::take(&mut told) => over = false,
                b'\n' => {
                    f(&line, std::mem::take(&mut over));
                    line.clear();
                }
                _ => {
                    told = false;
                    line.push(ch);
                }
            }
        }
        // (Percents are seen at once, not with the next ones.)
        if cr && !line.is_empty() {
            f(&line, std::mem::replace(&mut over, true));
            line.clear();
            told = true;
        }
    }
    if !line.is_empty() {
        f(&line, over);
    }
}

/// A command as the project's programs need it.
pub fn command(program: &Path, dir: &Path) -> Command {
    let mut c = os::command(program);
    c.current_dir(dir).env("PYTHONUNBUFFERED", "1").env("PYTHONIOENCODING", "utf-8").env("NO_COLOR", "1").env_remove("PYTHONHOME").env_remove("VIRTUAL_ENV").env_remove("DJANGO_SETTINGS_MODULE").stdin(Stdio::null());
    c
}

fn run(s: &Step, tx: &Sender<Msg>, pid: &AtomicU32, stop: &AtomicBool, ctx: &egui::Context) -> bool {
    let line = |l: String| {
        let _ = tx.send(Msg::Line(l));
        ctx.request_repaint();
    };
    let (program, args, env) = match &s.what {
        What::Do(f) => {
            return match f() {
                Ok(()) => true,
                Err(e) => {
                    line(e);
                    false
                }
            };
        }
        What::Run { program, args, env } => (program, args, env),
    };
    // (Of a script passed whole, its first line: what it's for.)
    let shown = args.join(" ");
    line(format!("$ {} {}", program.file_name().unwrap_or_default().to_string_lossy(), shown.lines().next().unwrap_or("")));
    let mut c = command(program, &s.dir);
    c.args(args).envs(env.iter().map(|(k, v)| (k, v))).stdout(Stdio::piped()).stderr(Stdio::piped());
    // (A group of its own: runserver's second process goes with it.)
    os::group(&mut c);
    let mut child = match c.spawn() {
        Ok(c) => c,
        Err(e) => {
            line(format!("{}: {e}", program.display()));
            return false;
        }
    };
    pid.store(child.id(), Ordering::SeqCst);
    if stop.load(Ordering::SeqCst) {
        kill(child.id(), false);
    }
    let read = |r: Box<dyn Read + Send>| {
        let (tx, ctx) = (tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            lines(BufReader::new(r), |b, over| {
                let l = plain(&String::from_utf8_lossy(b));
                let _ = tx.send(if over { Msg::Over(l) } else { Msg::Line(l) });
                ctx.request_repaint();
            });
        })
    };
    let out = [read(Box::new(child.stdout.take().unwrap())), read(Box::new(child.stderr.take().unwrap()))];
    let ok = child.wait().is_ok_and(|s| s.success());
    // (Those it has started may still be there, in the same group.)
    for t in out {
        let _ = t.join();
    }
    pid.store(0, Ordering::SeqCst);
    ok
}

impl Job {
    pub fn start(title: impl Into<String>, steps: Vec<Step>, ctx: &egui::Context) -> Self {
        Self::from(title.into(), steps, 0, Vec::new(), ctx)
    }

    fn from(title: String, steps: Vec<Step>, first: usize, lines: Vec<String>, ctx: &egui::Context) -> Self {
        let (tx, rx) = channel();
        let (pid, stop) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicBool::new(false)));
        let job = Job { title, steps: steps.clone(), lines, at: first, done: None, rx, pid: pid.clone(), stop: stop.clone(), end: None, hard: false };
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut ok = true;
            for (i, s) in steps.iter().enumerate().skip(first) {
                let _ = tx.send(Msg::Step(i));
                ok = !stop.load(Ordering::SeqCst) && run(s, &tx, &pid, &stop, &ctx);
                if !ok {
                    break;
                }
            }
            let _ = tx.send(Msg::End(ok));
            ctx.request_repaint();
        });
        job
    }

    /// Goes on from the step that failed.
    pub fn again(self, ctx: &egui::Context) -> Self {
        let lines = self.lines.clone();
        Self::from(self.title.clone(), self.steps.clone(), self.at, lines, ctx)
    }

    /// Takes the news in; true when it has just ended.
    pub fn poll(&mut self) -> bool {
        let mut ended = false;
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Step(i) => self.at = i,
                Msg::Line(l) => self.lines.push(l),
                Msg::Over(l) => match self.lines.last_mut() {
                    Some(x) => *x = l,
                    None => self.lines.push(l),
                },
                Msg::End(ok) => {
                    self.done = Some(ok);
                    ended = true;
                }
            }
        }
        if self.lines.len() > KEEP {
            self.lines.drain(..KEEP / 4);
        }
        ended
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let pid = self.pid.clone();
        let was = pid.load(Ordering::SeqCst);
        let wait = if self.ended_by_step() { 30 } else { 3 };
        if wait == 3 {
            kill(was, self.hard);
        }
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(wait));
            if was != 0 && pid.load(Ordering::SeqCst) == was {
                kill(was, true);
            }
        });
    }
}

impl Job {
    /// Asked to end in its own way.
    fn ended_by_step(&self) -> bool {
        let Some(Step { dir, what: What::Run { program, args, env }, .. }) = &self.end else { return false };
        let mut c = command(program, dir);
        c.args(args).envs(env.iter().map(|(k, v)| (k, v))).stdout(Stdio::null()).stderr(Stdio::null());
        // (It outlives this window, when that's what's closing.)
        os::group(&mut c);
        c.spawn().map(|mut c| std::thread::spawn(move || c.wait())).is_ok()
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let pid = self.pid.load(Ordering::SeqCst);
        if pid == 0 || !self.ended_by_step() {
            kill(pid, self.hard);
        }
    }
}

/// Runs to the end; its output, or what it said was wrong.
pub fn output(mut c: Command) -> Result<String, String> {
    let o = c.output().map_err(|e| e.to_string())?;
    if o.status.success() { Ok(String::from_utf8_lossy(&o.stdout).into_owned()) } else { Err(plain(String::from_utf8_lossy(&o.stderr).trim())) }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn end(j: &mut Job) {
        for _ in 0..1000 {
            if j.poll() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("never ended: {:?}", j.lines);
    }

    #[test]
    fn steps_stop_and_go_on() {
        let d = std::env::temp_dir().join(format!("verstak-proc-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let sh = |s: &str| Step::run("t", &d, "sh", &["-c", s]);
        let ctx = egui::Context::default();
        let mut j = Job::start("x", vec![sh("echo one >> log"), sh("test -e go || { echo no >&2; exit 1; }"), sh("echo \"$SECRET\" >> log").env("SECRET", "s3")], &ctx);
        end(&mut j);
        assert_eq!((j.done, j.at), (Some(false), 1));
        assert!(j.lines.contains(&"no".to_string()));
        std::fs::write(d.join("go"), "").unwrap();
        let mut j = j.again(&ctx);
        end(&mut j);
        assert_eq!(j.done, Some(true));
        assert_eq!(std::fs::read_to_string(d.join("log")).unwrap(), "one\ns3\n");
        assert!(!j.lines.iter().any(|l| l.contains("s3")), "a secret isn't shown");
        // Stopped with what it has started.
        let mut j = Job::start("x", vec![sh("sleep 77 & echo $!; wait")], &ctx);
        let child = loop {
            j.poll();
            if let Some(l) = j.lines.get(1) {
                break l.clone();
            }
        };
        j.stop();
        end(&mut j);
        std::thread::sleep(std::time::Duration::from_millis(50));
        let left = std::fs::read_to_string(format!("/proc/{child}/stat")).unwrap_or_default();
        assert!(left.is_empty() || left.contains(") Z"), "{left}");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn lines_and_lines_over_them() {
        // By as many bytes at a time: the same is left in the end.
        let left = |s: &str, n: usize| {
            let mut v: Vec<String> = Vec::new();
            lines(BufReader::with_capacity(n, s.as_bytes()), |b, over| {
                if over {
                    v.pop();
                }
                v.push(String::from_utf8_lossy(b).into_owned());
            });
            v
        };
        for n in [1, 2, 3, 5, 100] {
            assert_eq!(left("one\r\n\r\ntwo\n\nthree", n), ["one", "", "two", "", "three"], "{n}");
            assert_eq!(left("a\n1%\r2%\r33%\r\nb\n", n), ["a", "33%", "b"], "{n}");
            assert_eq!(left("1%\r2%\r100%, done.\nnext\r", n), ["100%, done.", "next"], "{n}");
        }
    }

    #[test]
    fn plain_text() {
        assert_eq!(plain("\x1b[31mred\x1b[0m\r\n"), "red");
        assert_eq!(plain("10%\r20%\n"), "20%");
    }
}
