// SPDX-License-Identifier: Apache-2.0 AND MIT

//! What the benchmark runners share: the console they print progress to,
//! child processes with Node's deadline and buffer rules, and the few
//! JavaScript patterns the runners matched on model output and rule files.

#[path = "bench_path.rs"]
mod path;

use crate::{Ctx, js};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

/// Where a runner prints, line by line, from any of its workers.
pub struct Console<'a> {
    out: Mutex<&'a mut (dyn Write + Send)>,
    err: Mutex<&'a mut (dyn Write + Send)>,
}

impl<'a> Console<'a> {
    pub fn new(out: &'a mut (dyn Write + Send), err: &'a mut (dyn Write + Send)) -> Self {
        Self {
            out: Mutex::new(out),
            err: Mutex::new(err),
        }
    }

    /// `console.log(line)`. A closed pipe does not stop the run.
    pub fn say(&self, line: &str) {
        put(&self.out, line);
    }

    /// `console.error(line)`.
    pub fn err(&self, line: &str) {
        put(&self.err, line);
    }
}

fn put(w: &Mutex<&mut (dyn Write + Send)>, line: &str) {
    let mut w = w.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = writeln!(w, "{}", js::lossy(line)).and_then(|()| w.flush());
}

/// What a finished child left: Node's `spawnSync` and `execFile` results.
#[derive(Debug, Default)]
pub struct Done {
    pub stdout: String,
    pub stderr: String,
    pub status: Option<ExitStatus>,
    /// The deadline passed and the child was killed.
    pub timed_out: bool,
    /// Output passed the buffer limit; it is cut at the limit and the child killed.
    pub overflow: bool,
    /// The child could not start: Node's error code, such as `ENOENT`.
    pub spawn_error: Option<String>,
}

impl Done {
    /// Exit status 0, with no kill.
    #[must_use]
    pub fn ok(&self) -> bool {
        !self.timed_out && !self.overflow && self.status.is_some_and(|s| s.success())
    }

    /// The signal that ended the child, by name, as Node reports it.
    #[must_use]
    pub fn signal(&self) -> Option<String> {
        self.status.and_then(signal_name)
    }

    /// `spawnSync`'s `r.error.message`, when it set one.
    #[must_use]
    pub fn sync_error(&self, file: &Path) -> Option<String> {
        let code = self.spawn_error.clone().or_else(|| {
            if self.timed_out {
                Some("ETIMEDOUT".into())
            } else {
                self.overflow.then(|| "ENOBUFS".into())
            }
        })?;
        Some(format!("spawnSync {} {code}", file.display()))
    }

    /// `execFile`'s `err.message`, when it called back with an error.
    #[must_use]
    pub fn exec_error(&self, file: &str, args: &[String]) -> Option<String> {
        if let Some(code) = &self.spawn_error {
            return Some(format!("spawn {file} {code}"));
        }
        if self.overflow {
            return Some("stdout maxBuffer length exceeded".into());
        }
        (!self.ok()).then(|| {
            let mut cmd = file.to_owned();
            if !args.is_empty() {
                cmd = format!("{cmd} {}", args.join(" "));
            }
            format!("Command failed: {cmd}\n{}", self.stderr)
        })
    }
}

#[cfg(unix)]
fn signal_name(status: ExitStatus) -> Option<String> {
    use std::os::unix::process::ExitStatusExt;
    status.signal().map(|n| match n {
        6 => "SIGABRT".into(),
        9 => "SIGKILL".into(),
        11 => "SIGSEGV".into(),
        15 => "SIGTERM".into(),
        n => format!("SIG{n}"),
    })
}

/// Windows has no signals in an exit status.
#[cfg(not(unix))]
fn signal_name(_: ExitStatus) -> Option<String> {
    None
}

/// How long a child may run, how much it may print and how it is stopped.
#[derive(Clone, Copy)]
pub struct Limits {
    pub timeout: Duration,
    pub max_buffer: usize,
    /// SIGKILL, where Node was told to use it; SIGTERM otherwise.
    pub kill: bool,
}

/// How long the pipes may still drain once a killed child has exited.
const DRAIN: Duration = Duration::from_millis(100);

/// How long past the deadline the pipes may still drain once a child has
/// exited on its own.
const GRACE: Duration = Duration::from_millis(500);

/// Runs `cmd` with `input` on stdin and both outputs captured.
///
/// Like Node, it stops reading at a kill. A child that exits on its own has
/// its pipes read to their end, but not past the later of the deadline and
/// a short grace, so a descendant still holding them cannot hold the call.
pub fn exec(cmd: &mut Command, input: &[u8], limits: Limits) -> Done {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let deadline = Instant::now() + limits.timeout;
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            return Done {
                spawn_error: Some(errno(&e)),
                ..Done::default()
            };
        }
    };
    let over = Arc::new(AtomicBool::new(false));
    let (stdin, input) = (child.stdin.take(), input.to_vec());
    std::thread::spawn(move || stdin.map(|mut w| w.write_all(&input)));
    let out = read_off(child.stdout.take(), limits.max_buffer, &over);
    let err = read_off(child.stderr.take(), limits.max_buffer, &over);
    let (status, timed_out) = wait(&mut child, limits, &over);
    let now = Instant::now();
    let until = if timed_out || over.load(Ordering::SeqCst) {
        now + DRAIN
    } else {
        deadline.max(now + GRACE)
    };
    // The readers may still find an overflow, so it is read after them.
    let (stdout, stderr) = (out.taken(until), err.taken(until));
    Done {
        stdout,
        stderr,
        status: Some(status),
        timed_out,
        overflow: over.load(Ordering::SeqCst),
        spawn_error: None,
    }
}

/// A pipe being read on its own thread.
struct Reading {
    kept: Arc<Mutex<Vec<u8>>>,
    done: mpsc::Receiver<()>,
}

impl Reading {
    /// What was read by the end of the pipe or by `until`, whichever is first.
    fn taken(&self, until: Instant) -> String {
        let _ = self
            .done
            .recv_timeout(until.saturating_duration_since(Instant::now()));
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(&kept).into_owned()
    }
}

fn read_off(
    pipe: Option<impl Read + Send + 'static>,
    max: usize,
    over: &Arc<AtomicBool>,
) -> Reading {
    let kept = Arc::new(Mutex::new(Vec::new()));
    let (tx, done) = mpsc::channel();
    let (into, over) = (Arc::clone(&kept), Arc::clone(over));
    std::thread::spawn(move || {
        capped(pipe, max, &over, &into);
        let _ = tx.send(());
    });
    Reading { kept, done }
}

/// Node's error code for a failed spawn.
fn errno(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => "ENOENT".into(),
        std::io::ErrorKind::PermissionDenied => "EACCES".into(),
        _ => e.to_string(),
    }
}

/// A pipe read to its end into `kept`, which keeps at most `max` bytes.
fn capped(pipe: Option<impl Read>, max: usize, over: &AtomicBool, kept: &Mutex<Vec<u8>>) {
    let mut buf = [0; 8192];
    let Some(mut pipe) = pipe else {
        return;
    };
    while let Ok(n @ 1..) = pipe.read(&mut buf) {
        let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.extend_from_slice(&buf[..n]);
        if kept.len() > max {
            kept.truncate(max);
            over.store(true, Ordering::SeqCst);
        }
    }
}

/// Waits for `child`, stopping it at the deadline or when `stop` is set.
/// Returns its status and whether the deadline stopped it.
///
/// # Panics
/// The child cannot be waited for, which a child this process started never does.
pub fn wait(child: &mut Child, limits: Limits, stop: &AtomicBool) -> (ExitStatus, bool) {
    let deadline = Instant::now() + limits.timeout;
    let mut timed_out = false;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return (status, timed_out);
        }
        if !timed_out && (Instant::now() >= deadline || stop.load(Ordering::SeqCst)) {
            timed_out = !stop.load(Ordering::SeqCst);
            kill(child, limits.kill);
            return (child.wait().expect("wait for a child"), timed_out);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn kill(child: &mut Child, hard: bool) {
    #[cfg(unix)]
    if !hard {
        use rustix::process::{Pid, Signal, kill_process};
        // The child is not yet reaped, so its pid is still its own.
        let _ = kill_process(Pid::from_child(child), Signal::TERM);
        return;
    }
    let _ = hard;
    let _ = child.kill();
}

/// `/limit reached|hit your .{0,20}limit|usage limit|session limit|rate_limit_error/i`.
#[must_use]
pub fn limit_hit(text: &str) -> bool {
    let low = text.to_ascii_lowercase();
    if [
        "limit reached",
        "usage limit",
        "session limit",
        "rate_limit_error",
    ]
    .iter()
    .any(|w| low.contains(w))
    {
        return true;
    }
    low.match_indices("hit your ").any(|(i, w)| {
        let rest = &low[i + w.len()..];
        let mut units = 0;
        for (j, c) in rest.char_indices() {
            if rest[j..].starts_with("limit") {
                return true;
            }
            units += c.len_utf16();
            if is_line_end(c) || units > 20 {
                return false;
            }
        }
        false
    })
}

/// A result short and error-shaped enough to be a usage-limit refusal.
#[must_use]
pub fn refusal(text: &str) -> bool {
    js::len(text) < 300 && limit_hit(text)
}

/// JavaScript's line terminators: what `.` and `$` stop at.
#[must_use]
pub fn is_line_end(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// The end of a `/^---\s*$/m` match at byte `p` of `text`, if one starts there.
fn rule_at(text: &str, p: usize) -> Option<usize> {
    let line_start = text[..p].chars().next_back().is_none_or(is_line_end);
    if !line_start || !text[p..].starts_with("---") {
        return None;
    }
    let q = p + 3;
    let run = text[q..]
        .find(|c| !js::is_space(c))
        .map_or(text.len(), |n| q + n);
    if run == text.len() {
        return Some(run);
    }
    text[q..run].rfind(is_line_end).map(|n| q + n)
}

/// `text.split(/^---\s*$/m)`.
fn split_rules(text: &str) -> Vec<&str> {
    let (mut parts, mut from, mut p) = (Vec::new(), 0, 0);
    while p < text.len() {
        if let Some(end) = rule_at(text, p) {
            parts.push(&text[from..p]);
            (from, p) = (end, end);
        } else {
            p += text[p..].chars().next().map_or(1, char::len_utf8);
        }
    }
    parts.push(&text[from..]);
    parts
}

/// `/^---\s*$/m.test(text)`.
#[must_use]
pub fn has_rule(text: &str) -> bool {
    split_rules(text).len() > 1
}

/// A SKILL.md body: `text.split(/^---\s*$/m).slice(2).join('---').trim()`.
#[must_use]
pub fn skill_body(text: &str) -> String {
    let parts = split_rules(text);
    js::trim(&parts.get(2..).unwrap_or_default().join("---")).to_owned()
}

/// `Number(s)` for a command-line count: decimal, `0x`, `0o` and `0b`
/// integers, `Infinity`; NaN otherwise.
#[must_use]
pub fn number(s: &str) -> f64 {
    let t = js::trim(s);
    let radix = [
        ("0x", 16),
        ("0X", 16),
        ("0o", 8),
        ("0O", 8),
        ("0b", 2),
        ("0B", 2),
    ]
    .iter()
    .find_map(|(p, r)| t.strip_prefix(p).map(|d| (d, *r)));
    if let Some((digits, radix)) = radix {
        return u64::from_str_radix(digits, radix).map_or(f64::NAN, |n| n as f64);
    }
    match t {
        "" => 0.0,
        "Infinity" | "+Infinity" => f64::INFINITY,
        "-Infinity" => f64::NEG_INFINITY,
        t if t
            .bytes()
            .all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b)) =>
        {
            t.parse().unwrap_or(f64::NAN)
        }
        _ => f64::NAN,
    }
}

/// How many times `for (i = 1; i <= n; i++)` runs, or `Array.from({ length: n })` has.
#[must_use]
pub fn count(n: f64) -> usize {
    if n >= 1.0 { n.floor() as usize } else { 0 }
}

/// `os.tmpdir()`.
#[must_use]
pub fn tmpdir(ctx: &Ctx) -> PathBuf {
    ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .find_map(|k| ctx.var(k))
        .map_or_else(std::env::temp_dir, |d| {
            PathBuf::from(if d.len() > 1 {
                d.trim_end_matches('/')
            } else {
                d
            })
        })
}

/// `os.homedir()`.
#[must_use]
pub fn home(ctx: &Ctx) -> PathBuf {
    ctx.var("HOME")
        .or_else(|| ctx.var("USERPROFILE"))
        .map_or_default(PathBuf::from)
}

/// A new private directory under `os.tmpdir()`, removed when dropped.
///
/// # Errors
/// The directory cannot be made.
pub fn temp(ctx: &Ctx, prefix: &str) -> Result<tempfile::TempDir, String> {
    let base = tmpdir(ctx);
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(&base)
        .map_err(|e| format!("{}: {e}", base.display()))
}

/// `path.resolve(p)`: absolute, with `.` and `..` folded (`absolute` drops `.`).
#[must_use]
pub fn resolve(p: &Path) -> PathBuf {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// The repository root as Node's `__dirname` saw it: the real path.
#[must_use]
pub fn root(ctx: &Ctx) -> PathBuf {
    std::fs::canonicalize(&ctx.root).unwrap_or_else(|_| resolve(&ctx.root))
}

/// A child with the runner's environment, as `{ ...process.env, ...extra }`.
#[must_use]
pub fn command(
    ctx: &Ctx,
    program: impl AsRef<std::ffi::OsStr>,
    extra: &[(&str, &Path)],
) -> Command {
    let mut cmd = Command::new(path::program_for_os(ctx, program.as_ref(), extra));
    cmd.env_clear().envs(&ctx.env);
    for (k, v) in extra {
        cmd.env(k, v);
    }
    cmd
}

/// Copies `src` into `dir` under its own name.
///
/// # Errors
/// The file cannot be copied.
pub fn copy_into(src: &Path, dir: &Path) -> Result<(), String> {
    let name = src.file_name().unwrap_or_default();
    std::fs::copy(src, dir.join(name))
        .map(drop)
        .map_err(|e| format!("cannot copy {}: {e}", src.display()))
}

/// `fs.cpSync(src, dst, { recursive: true })`.
///
/// # Errors
/// A directory or file cannot be copied.
pub fn copy_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for name in js::read_dir(src)? {
        let (from, to) = (src.join(&name), dst.join(&name));
        if std::fs::symlink_metadata(&from)?.is_dir() {
            copy_dir(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// `path.basename(p)` for a POSIX path.
#[must_use]
pub fn basename(p: &str) -> &str {
    p.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
}

/// A runner's model, seed count and parallelism: `[model] [seeds] [parallel]`.
#[must_use]
pub fn counts<'a>(args: &'a [String], par: &str) -> (&'a str, f64, f64) {
    let arg = |i: usize| args.get(i).filter(|a| !a.is_empty()).map(String::as_str);
    (
        arg(0).unwrap_or("claude-haiku-4-5-20251001"),
        number(arg(1).unwrap_or("3")),
        number(arg(2).unwrap_or(par)),
    )
}

/// A SKILL.md's body, which must not be empty: `what` names it in the error.
///
/// # Errors
/// The file cannot be read, or its body is empty.
pub fn prompt(path: &Path, what: &str) -> Result<String, String> {
    let text = js::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let body = skill_body(&text);
    if body.is_empty() {
        return Err(format!("empty {what} system prompt"));
    }
    Ok(body + "\n")
}

/// Runs `work` on each queued item with `par` workers, until the queue is
/// empty or `stop` is set.
///
/// # Panics
/// A worker panicked whilst holding the queue.
pub fn pool<T: Send>(
    par: f64,
    todo: std::collections::VecDeque<T>,
    stop: &AtomicBool,
    work: impl Fn(T) + Sync,
) {
    let queue = Mutex::new(todo);
    std::thread::scope(|s| {
        for _ in 0..count(par) {
            s.spawn(|| {
                while !stop.load(Ordering::SeqCst) {
                    let Some(item) = queue.lock().expect("queue").pop_front() else {
                        break;
                    };
                    work(item);
                }
            });
        }
    });
}

#[cfg(test)]
#[path = "bench_tests.rs"]
pub(crate) mod tests;
