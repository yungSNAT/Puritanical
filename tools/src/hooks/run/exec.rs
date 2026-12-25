// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Wrapped command runner for `puritanical-tools hook run -- <argv...>`.

use crate::hooks::compress::{Limits, limits_for, record_savings, spill, transform, utf16_len};
use crate::hooks::config::{Env, alias_old_env, claude_dir};
use crate::hooks::run::capture::{
    CapturedStream, MAX_CAPTURE_BYTES, StreamCapture, WINDOW_BYTES, overflow_saved,
};
use crate::hooks::run::shell::quote_posix;
use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};

#[cfg(unix)]
fn streams_merged() -> bool {
    use rustix::fs::fstat;
    use rustix::stdio::{stderr, stdout};
    fstat(stdout())
        .ok()
        .zip(fstat(stderr()).ok())
        .is_some_and(|(a, b)| a.st_dev == b.st_dev && a.st_ino == b.st_ino)
}

#[cfg(windows)]
fn streams_merged() -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::CompareObjectHandles;
    let out_h = io::stdout().as_raw_handle();
    let err_h = io::stderr().as_raw_handle();
    // SAFETY: `stdout` and `stderr` own live standard handles for the duration of this call.
    // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
    unsafe { CompareObjectHandles(out_h, err_h) != 0 }
}

#[cfg(unix)]
mod unix_signals {
    use std::sync::atomic::{AtomicI32, Ordering};

    const SIGNALS: [libc::c_int; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];
    static CHILD_PID: AtomicI32 = AtomicI32::new(0);

    extern "C" fn forward(sig: libc::c_int) {
        let pid = CHILD_PID.load(Ordering::SeqCst);
        if pid > 0 {
            // SAFETY: `kill` is async-signal-safe and `pid` is our active unreaped child.
            // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
            unsafe {
                libc::kill(pid, sig);
            }
        }
    }

    pub struct Guard {
        prev: [(libc::c_int, libc::sighandler_t); 3],
    }

    pub fn install(pid: u32) -> Guard {
        let raw = i32::try_from(pid).unwrap_or(0);
        CHILD_PID.store(raw, Ordering::SeqCst);
        let mut prev = [(0, 0); 3];
        // SAFETY: `forward` is a valid async-signal-safe `extern "C"` handler.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        unsafe {
            for (slot, sig) in prev.iter_mut().zip(SIGNALS) {
                let old = libc::signal(sig, forward as *const () as libc::sighandler_t);
                *slot = (sig, old);
            }
        }
        Guard { prev }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            CHILD_PID.store(0, Ordering::SeqCst);
            // SAFETY: restoring each signal's previously returned handler.
            // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
            unsafe {
                for &(sig, old) in &self.prev {
                    if old != libc::SIG_ERR {
                        libc::signal(sig, old);
                    }
                }
            }
        }
    }

    #[test]
    fn forwards_to_the_active_child_and_ignores_unregistered_signals() {
        use std::os::unix::process::ExitStatusExt;
        use std::process::{Command, Stdio};

        let mut child = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        CHILD_PID.store(i32::try_from(child.id()).unwrap(), Ordering::SeqCst);
        forward(libc::SIGTERM);
        drop(child.stdin.take());

        // Failed registrations have no previous handler to restore.
        drop(Guard {
            prev: SIGNALS.map(|sig| (sig, libc::SIG_ERR)),
        });
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGTERM));
        assert_eq!(CHILD_PID.load(Ordering::SeqCst), 0);
        forward(libc::SIGTERM);
    }
}

#[cfg(windows)]
mod win_signals {
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use std::sync::Mutex;
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, SetConsoleCtrlHandler,
    };
    use windows_sys::Win32::System::Threading::TerminateProcess;

    static CHILD_HANDLE: Mutex<isize> = Mutex::new(0);

    // SAFETY: invoked by Windows console control dispatcher on a dedicated Win32 thread.
    // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
    unsafe extern "system" fn handler(ctrl_type: u32) -> i32 {
        if !matches!(
            ctrl_type,
            CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT
        ) {
            return 0;
        }
        let guard = CHILD_HANDLE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let raw = *guard;
        if raw != 0 {
            // SAFETY: `CHILD_HANDLE` mutex prevents `Guard::drop` and child `CloseHandle` while held.
            // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
            unsafe {
                TerminateProcess(raw as *mut std::ffi::c_void, 0xC000_013A);
            }
            return 1;
        }
        0
    }

    pub struct Guard;

    pub fn install(child: &Child) -> Guard {
        *CHILD_HANDLE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = child.as_raw_handle() as isize;
        // SAFETY: `handler` is a valid Windows console control callback.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        unsafe {
            SetConsoleCtrlHandler(Some(handler), 1);
        }
        Guard
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            // Clear under lock first so any in-flight `handler` finishes before `child` closes its handle.
            *CHILD_HANDLE
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = 0;
            // SAFETY: unregisters the previously installed console control handler.
            // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
            unsafe {
                SetConsoleCtrlHandler(Some(handler), 0);
            }
        }
    }
}

fn attach_merged_pipe(cmd: &mut Command) -> io::Result<io::PipeReader> {
    let (rx, tx) = io::pipe()?;
    let tx2 = tx.try_clone()?;
    cmd.stdout(Stdio::from(tx)).stderr(Stdio::from(tx2));
    Ok(rx)
}

fn spawn_child<S: AsRef<OsStr>>(
    prog: &OsStr,
    rest: &[S],
    merged: bool,
) -> io::Result<(Child, Option<io::PipeReader>)> {
    let mut cmd = Command::new(prog);
    cmd.args(rest).stdin(Stdio::inherit());
    let merged_rx = if merged {
        attach_merged_pipe(&mut cmd).ok()
    } else {
        None
    };
    if merged_rx.is_none() {
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    }
    let child = cmd.spawn()?;
    Ok((child, merged_rx))
}

struct FilterCtx<'a> {
    command: &'a str,
    limits: Limits,
    dir: Option<&'a Path>,
    env: &'a Env,
}

fn filter_captured(captured: CapturedStream, ctx: &FilterCtx<'_>, saved: &mut usize) -> Vec<u8> {
    match captured {
        CapturedStream::Overflow { text, total_bytes } => {
            *saved = saved.saturating_add(overflow_saved(total_bytes, &text));
            text.into_bytes()
        }
        CapturedStream::Full(raw) => filter_stream(raw, ctx, saved),
    }
}

fn filter_stream(raw: Vec<u8>, ctx: &FilterCtx<'_>, saved: &mut usize) -> Vec<u8> {
    if raw.is_empty() {
        return raw;
    }
    let text = String::from_utf8_lossy(&raw);
    let Some(mut t) = transform(
        &text,
        ctx.limits,
        Some("Bash"),
        ctx.dir,
        Some(ctx.command),
        ctx.env,
    ) else {
        return raw;
    };
    *saved = saved.saturating_add(utf16_len(&text).saturating_sub(utf16_len(&t)));
    if !t.ends_with('\n') && text.ends_with('\n') {
        t.push('\n');
    }
    t.into_bytes()
}

fn spawn_or_report<S: AsRef<OsStr>>(
    prog_os: &OsStr,
    rest: &[S],
    merged: bool,
    stderr: &mut impl Write,
) -> Result<(Child, Option<io::PipeReader>), i32> {
    spawn_child(prog_os, rest, merged).map_err(|e| {
        let name = prog_os.to_string_lossy();
        if e.kind() == io::ErrorKind::NotFound {
            let _ = writeln!(stderr, "{name}: command not found");
            return 127;
        }
        let _ = writeln!(stderr, "{name}: {e}");
        126
    })
}

/// Runs `argv` without a shell, filtering stdout/stderr and preserving exit code.
pub fn run_wrapped<S: AsRef<OsStr>>(
    argv: &[S],
    state_dir: Option<&Path>,
    raw_env: &Env,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> i32 {
    let Some((prog, rest)) = argv.split_first() else {
        return 2;
    };
    let command = argv
        .iter()
        .map(|a| quote_posix(&a.as_ref().to_string_lossy()))
        .collect::<Vec<_>>()
        .join(" ");
    let (mut child, merged_rx) =
        match spawn_or_report(prog.as_ref(), rest, streams_merged(), stderr) {
            Ok(pair) => pair,
            Err(code) => return code,
        };
    #[cfg(unix)]
    let sig_guard = unix_signals::install(child.id());
    #[cfg(windows)]
    let sig_guard = win_signals::install(&child);

    let env = alias_old_env(raw_env.clone());
    let dir = state_dir
        .map(Path::to_path_buf)
        .or_else(|| claude_dir(&env));
    let ctx = FilterCtx {
        command: &command,
        limits: limits_for(&env),
        dir: dir.as_deref(),
        env: &env,
    };
    let raw = collect_streams(child.stdout.take(), child.stderr.take(), merged_rx, &ctx);
    let status = child.wait();
    drop(sig_guard);

    emit_filtered(raw, &ctx, stdout, stderr);
    exit_code_from_status(status.ok())
}

fn emit_filtered(
    (raw_out, raw_err): (CapturedStream, CapturedStream),
    ctx: &FilterCtx<'_>,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) {
    let mut saved = 0usize;
    let out_bytes = filter_captured(raw_out, ctx, &mut saved);
    let err_bytes = filter_captured(raw_err, ctx, &mut saved);
    if saved > 0
        && let Some(d) = ctx.dir
    {
        record_savings(saved, d);
    }
    let _ = stdout.write_all(&out_bytes).and_then(|()| stdout.flush());
    let _ = stderr.write_all(&err_bytes).and_then(|()| stderr.flush());
}

fn collect_streams(
    child_out: Option<std::process::ChildStdout>,
    child_err: Option<std::process::ChildStderr>,
    merged_rx: Option<io::PipeReader>,
    ctx: &FilterCtx<'_>,
) -> (CapturedStream, CapturedStream) {
    if let Some(rx) = merged_rx {
        return (
            read_bounded_pipe(Some(rx), ctx),
            CapturedStream::Full(Vec::new()),
        );
    }
    std::thread::scope(|scope| {
        let h_out = scope.spawn(move || read_bounded_pipe(child_out, ctx));
        let h_err = scope.spawn(move || read_bounded_pipe(child_err, ctx));
        (
            h_out.join().unwrap_or_default(),
            h_err.join().unwrap_or_default(),
        )
    })
}

fn spill_prefix(prefix: &[u8], dir: Option<&Path>, env: &Env) -> Option<String> {
    let d = dir?;
    let text = String::from_utf8_lossy(prefix);
    let u16_text: Vec<u16> = text.encode_utf16().collect();
    spill(&text, &u16_text, "Bash", d, env).map(|p| p.to_string_lossy().into_owned())
}

fn read_bounded_pipe(reader: Option<impl Read>, ctx: &FilterCtx<'_>) -> CapturedStream {
    let mut cap = StreamCapture::new(
        MAX_CAPTURE_BYTES,
        WINDOW_BYTES,
        ctx.limits.head_lines,
        |p| spill_prefix(p, ctx.dir, ctx.env),
    );
    if let Some(r) = reader {
        cap.read_all(r);
    }
    cap.finish(ctx.limits)
}

#[cfg(unix)]
fn signal_code(st: ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;
    st.signal().map(|sig| 128 + sig)
}

#[cfg(not(unix))]
fn signal_code(_st: ExitStatus) -> Option<i32> {
    None
}

fn exit_code_from_status(status: Option<ExitStatus>) -> i32 {
    let Some(st) = status else {
        return 1;
    };
    st.code().or_else(|| signal_code(st)).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn pipe_and_exit_code_helpers() {
        let env = Env::new();
        let limits = Limits::default();
        let tmp = tempfile::tempdir().unwrap();
        let ctx_none = FilterCtx {
            command: "git status",
            limits,
            dir: None,
            env: &env,
        };
        assert_eq!(
            read_bounded_pipe(None::<Cursor<&[u8]>>, &ctx_none),
            CapturedStream::Full(Vec::new())
        );
        let ctx_dir = FilterCtx {
            command: "cargo test",
            limits,
            dir: Some(tmp.path()),
            env: &env,
        };
        let big = vec![b'a'; MAX_CAPTURE_BYTES + 64];
        let (ov_text, ov_total) = read_bounded_pipe(Some(Cursor::new(big)), &ctx_dir)
            .into_overflow()
            .unwrap();
        assert_eq!(ov_total, MAX_CAPTURE_BYTES + 64);
        assert!(ov_text.contains("First 4,194,304 bytes saved to "));
        assert_eq!(exit_code_from_status(None), 1);

        let raw = b"On branch main\nChanges not staged for commit:\n\tmodified:   a.rs\n\nno changes added to commit\n".to_vec();
        let mut saved = 0;
        let out = filter_stream(raw, &ctx_none, &mut saved);
        assert!(saved > 0 && out.ends_with(b"\n"));
        let mut ov_saved = 0;
        let ov = filter_captured(
            CapturedStream::Overflow {
                text: "short\n".to_string(),
                total_bytes: 100,
            },
            &ctx_dir,
            &mut ov_saved,
        );
        assert_eq!(ov, b"short\n");
        assert_eq!(ov_saved, 94);
        assert_eq!(spill_prefix(b"hello", None, &env), None);
    }

    #[test]
    fn emit_filtered_records_savings_only_when_positive() {
        let env = Env::new();
        let limits = Limits::default();
        let tmp = tempfile::tempdir().unwrap();
        let stats_path = tmp.path().join(".puritanical-compress-stats.json");
        let ctx = FilterCtx {
            command: "cargo test",
            limits,
            dir: Some(tmp.path()),
            env: &env,
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        emit_filtered(
            (
                CapturedStream::Full(b"hi\n".to_vec()),
                CapturedStream::Full(Vec::new()),
            ),
            &ctx,
            &mut out,
            &mut err,
        );
        assert_eq!(out, b"hi\n");
        assert!(!stats_path.exists());

        emit_filtered(
            (
                CapturedStream::Overflow {
                    text: "short\n".to_string(),
                    total_bytes: 100,
                },
                CapturedStream::Full(Vec::new()),
            ),
            &ctx,
            &mut out,
            &mut err,
        );
        assert!(stats_path.exists());
    }
}
