// SPDX-License-Identifier: Apache-2.0

//! Runs the user's check and reads its libtest passed-test counts.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Passed tests per runner format (libtest, `cargo test`'s, is the only one
/// read whilst Rust is the only finder).
pub type Counts = BTreeMap<&'static str, u64>;

/// One run of the check.
#[derive(Debug)]
pub struct Run {
    pub ok: bool,
    /// The limit ended it: it was killed, so `ok` says nothing about the cut.
    pub timed_out: bool,
    pub counts: Counts,
    pub took: Duration,
    /// The last 20 lines of its output.
    pub tail: String,
}

/// The digits that end `text` before `word`, as in `12 passed`.
fn number_before(text: &str, word: &str) -> Option<u64> {
    let head = &text[..text.find(word)?];
    let digits = head.len() - head.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    head[head.len() - digits..].parse().ok()
}

/// The passed count a libtest summary line reports, if any.
fn count_line(line: &str) -> Option<(&'static str, u64)> {
    let rest = line.trim().strip_prefix("test result: ")?;
    Some(("libtest", number_before(rest, " passed")?))
}

/// Passed-test totals per format in a check's output.
#[must_use]
pub fn counts(output: &str) -> Counts {
    let mut c = Counts::new();
    for (format, n) in output.lines().filter_map(count_line) {
        *c.entry(format).or_default() += n;
    }
    c
}

/// Whether every format the baseline reported is still there and not lower.
#[must_use]
pub fn holds(baseline: &Counts, now: &Counts) -> bool {
    baseline
        .iter()
        .all(|(f, n)| now.get(f).is_some_and(|m| m >= n))
}

/// `libtest 12, node 3`, or `no test count`.
#[must_use]
pub fn describe(c: &Counts) -> String {
    if c.is_empty() {
        return "no test count".into();
    }
    c.iter()
        .map(|(f, n)| format!("{f} {n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Kills process `pid` and every process it started: on Unix its process
/// group (the check leads its own), on Windows its process tree.
fn kill_tree(pid: u32) {
    #[cfg(unix)]
    let _ = Command::new("kill")
        .args(["-s", "KILL", "--", &format!("-{pid}")])
        .output();
    #[cfg(windows)]
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .output();
}

#[cfg(windows)]
// Linux PR mutation testing cannot compile or execute Windows-only Win32 code.
#[cfg_attr(false, mutants::skip)]
mod job {
    use std::mem::size_of;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};
    use std::ptr;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
        QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        CREATE_SUSPENDED, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME,
    };

    /// A Windows job object configured to terminate every assigned process on close.
    pub(super) struct Job(HANDLE);

    impl Job {
        fn new() -> Option<Self> {
            let size = u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()).ok()?;
            // SAFETY: Null attributes and name create an anonymous job object.
            // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
            let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            if handle.is_null() {
                return None;
            }
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: `handle` is a live job object and `info` is valid for `size` bytes.
            // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
            let ok = unsafe {
                SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    size,
                )
            };
            if ok == 0 {
                // SAFETY: `handle` was returned by `CreateJobObjectW` and not yet closed.
                // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
                unsafe { CloseHandle(handle) };
                return None;
            }
            Some(Self(handle))
        }

        fn assign(&self, child: &Child) -> bool {
            // SAFETY: `self.0` is a live job handle and `child` owns a live process handle.
            // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
            unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle()) != 0 }
        }

        pub(super) fn terminate(&self) -> bool {
            // SAFETY: `self.0` is a live job handle owned by `self`.
            // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
            unsafe { TerminateJobObject(self.0, 1) != 0 }
        }

        fn wait_drained(&self) {
            let Ok(size) = u32::try_from(size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>())
            else {
                return;
            };
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
                // SAFETY: `self.0` is a live job handle and `info` is valid for `size` bytes.
                // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
                let ok = unsafe {
                    QueryInformationJobObject(
                        self.0,
                        JobObjectBasicAccountingInformation,
                        (&raw mut info).cast(),
                        size,
                        ptr::null_mut(),
                    )
                };
                if ok == 0 || info.ActiveProcesses == 0 || Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            if self.terminate() {
                self.wait_drained();
            }
            // SAFETY: `self.0` is closed exactly once on drop.
            // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    /// Resumes every thread of a `CREATE_SUSPENDED` child process.
    fn resume_threads(pid: u32) -> bool {
        let Ok(size) = u32::try_from(size_of::<THREADENTRY32>()) else {
            return false;
        };
        // SAFETY: `TH32CS_SNAPTHREAD` snapshots system threads with no pointer inputs.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return false;
        }
        let mut entry = THREADENTRY32 {
            dwSize: size,
            ..THREADENTRY32::default()
        };
        let mut resumed = false;
        // SAFETY: `snap` is valid and `entry.dwSize` is initialised to `size_of::<THREADENTRY32>()`.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        let mut more = unsafe { Thread32First(snap, &raw mut entry) };
        while more != 0 {
            if entry.th32OwnerProcessID == pid {
                // SAFETY: `entry.th32ThreadID` is a thread belonging to our suspended child.
                // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
                let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
                if !thread.is_null() {
                    // SAFETY: `thread` is a live handle with `THREAD_SUSPEND_RESUME` access.
                    // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
                    if unsafe { ResumeThread(thread) } != u32::MAX {
                        resumed = true;
                    }
                    // SAFETY: `thread` was returned by `OpenThread` and is closed once.
                    // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
                    unsafe { CloseHandle(thread) };
                }
            }
            // SAFETY: `snap` and `entry` remain valid for enumeration.
            // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
            more = unsafe { Thread32Next(snap, &raw mut entry) };
        }
        // SAFETY: `snap` was returned by `CreateToolhelp32Snapshot` and is closed once.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        unsafe { CloseHandle(snap) };
        resumed
    }

    /// Spawns `cmd` suspended, assigns it to a fresh job object before its first
    /// instruction runs, then resumes it. Falls back to spawning without a job if
    /// creating the job fails; if assignment fails, resumes and drops the job.
    pub(super) fn spawn(cmd: &mut Command, program: &str) -> Result<(Child, Option<Job>), String> {
        let Some(job) = Job::new() else {
            return Ok((cmd.spawn().map_err(super::super::cannot(program))?, None));
        };
        cmd.creation_flags(CREATE_SUSPENDED);
        let mut child = cmd.spawn().map_err(super::super::cannot(program))?;
        let job = job.assign(&child).then_some(job);
        if !resume_threads(child.id()) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("cannot resume {program}"));
        }
        Ok((child, job))
    }
}

fn wait_child(
    child: &mut std::process::Child,
    start: Instant,
    limit: Duration,
    on_timeout: impl FnOnce(&std::process::Child),
) -> Result<(std::process::ExitStatus, bool), String> {
    loop {
        if start.elapsed() >= limit {
            on_timeout(child);
            let _ = child.kill();
            return Ok((child.wait().map_err(|e| e.to_string())?, true));
        }
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return Ok((status, false));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Runs `argv` in `root` with exactly `env`, output to `log`. A run still
/// going after `limit` is killed, with every process it started, and counts
/// as failed.
///
/// # Errors
/// The command cannot start or its output cannot be read.
pub fn run(
    root: &Path,
    argv: &[String],
    env: &HashMap<String, String>,
    log: &Path,
    limit: Duration,
) -> Result<Run, String> {
    let (program, rest) = argv.split_first().ok_or("no check command")?;
    let out = File::create(log).map_err(super::io(log))?;
    let err = out.try_clone().map_err(super::io(log))?;
    let start = Instant::now();
    let mut cmd = Command::new(program);
    cmd.args(rest)
        .current_dir(root)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    #[cfg(not(windows))]
    let mut child = cmd.spawn().map_err(super::cannot(program))?;
    #[cfg(windows)]
    let (mut child, job) = job::spawn(&mut cmd, program)?;
    let (status, timed_out) = wait_child(&mut child, start, limit, |c| {
        #[cfg(windows)]
        if job.as_ref().is_some_and(job::Job::terminate) {
            return;
        }
        kill_tree(c.id());
    })?;
    // What the check left running would change files after prune looked: on
    // Unix its process group goes too; on Windows closing the job object
    // terminates every assigned descendant (best-effort wait up to 5 s).
    #[cfg(unix)]
    kill_tree(child.id());
    #[cfg(windows)]
    drop(job);
    let text = std::fs::read(log).map_err(super::io(log))?;
    let text = String::from_utf8_lossy(&text);
    let lines: Vec<&str> = text.lines().collect();
    Ok(Run {
        ok: status.success() && !timed_out,
        timed_out,
        counts: counts(&text),
        took: start.elapsed(),
        tail: lines[lines.len().saturating_sub(20)..].join("\n"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_libtest_summaries_and_reads_nothing_else() {
        let out = "test result: ok. 3 passed; 0 failed; finished in 0.01s\n\
                   \x20  test result: ok. 2 passed; 0 failed\n\
                   # pass 4\n\
                   ===== 5 passed in 0.12s =====\n\
                   test result: FAILED. no count\n";
        assert_eq!(describe(&counts(out)), "libtest 5");
        assert_eq!(describe(&Counts::new()), "no test count");
    }

    #[test]
    fn a_count_may_not_fall_or_go_missing() {
        let base = counts("test result: ok. 3 passed;\n");
        assert!(holds(&base, &counts("test result: ok. 3 passed;\n")));
        assert!(holds(&base, &counts("test result: ok. 4 passed;\n")));
        assert!(!holds(&base, &counts("test result: ok. 2 passed;\n")));
        assert!(!holds(&base, &counts("no summary\n")));
        assert_eq!(number_before("x passed", " passed"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_killed_check_takes_the_processes_it_started_with_it() {
        let d = tempfile::tempdir().expect("temp dir");
        let env: HashMap<String, String> = std::env::vars().collect();
        let script = "(sleep 2; touch late) & sleep 30";
        let sh = ["sh", "-c", script].map(str::to_string);
        let limit = Duration::from_millis(500);
        let r = run(d.path(), &sh, &env, &d.path().join("log"), limit).expect("run");
        assert!(!r.ok && r.took < Duration::from_secs(2));
        std::thread::sleep(Duration::from_secs(3));
        assert!(!d.path().join("late").exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_passing_windows_check_kills_leftover_background_processes() {
        let d = tempfile::tempdir().expect("temp dir");
        std::fs::write(
            d.path().join("bg.cmd"),
            "@ping -n 3 127.0.0.1 >nul\r\n@echo late > late\r\n",
        )
        .expect("bg");
        let run_cmd = d.path().join("run.cmd");
        std::fs::write(&run_cmd, "@start /B cmd /C bg.cmd\r\n").expect("run");
        let env: HashMap<String, String> = std::env::vars().collect();
        let argv = [
            "cmd".to_string(),
            "/C".to_string(),
            run_cmd.display().to_string(),
        ];
        let r = run(
            d.path(),
            &argv,
            &env,
            &d.path().join("log"),
            Duration::from_secs(30),
        )
        .expect("run");
        assert!(r.ok && !r.timed_out && r.tail.is_empty(), "{r:?}");
        std::thread::sleep(Duration::from_secs(3));
        assert!(
            !d.path().join("late").exists(),
            "background process wrote late after run returned"
        );
    }

    #[test]
    fn a_check_past_its_limit_is_killed_and_fails() {
        let d = tempfile::tempdir().expect("temp dir");
        let env: HashMap<String, String> = std::env::vars().collect();
        let log = d.path().join("log");
        let git = ["git".to_string(), "--version".to_string()];
        let r = run(d.path(), &git, &env, &log, Duration::ZERO).expect("run");
        // git --version passes unless it is killed.
        assert!(!r.ok && r.timed_out);
        let r = run(d.path(), &git, &env, &log, Duration::from_secs(60)).expect("run");
        assert!(r.ok && !r.timed_out && r.took < Duration::from_secs(60));
        let missing = run(
            d.path(),
            &["no-such-program-x".to_string()],
            &env,
            &log,
            Duration::ZERO,
        );
        assert!(
            missing
                .unwrap_err()
                .starts_with("cannot run no-such-program-x: ")
        );
    }
}
