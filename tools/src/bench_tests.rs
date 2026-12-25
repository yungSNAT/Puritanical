use super::*;
use std::collections::HashMap;

pub fn ctx(root: &Path, env: &[(&str, &str)]) -> Ctx {
    Ctx {
        root: root.to_path_buf(),
        env: env
            .iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect::<HashMap<_, _>>(),
    }
}

/// A test PATH where the requested tool cannot run.
pub fn unavailable_tool(dir: &Path, name: &str) -> String {
    // Windows also searches the parent's PATH. Stop at an empty file first.
    if cfg!(windows) {
        std::fs::write(dir.join(format!("{name}.exe")), []).unwrap();
    }
    dir.to_string_lossy().into_owned()
}

#[test]
fn limit_hits_match_the_old_pattern() {
    assert!(limit_hit("Usage LIMIT"));
    assert!(limit_hit("5-hour limit reached"));
    assert!(limit_hit("Session limit"));
    assert!(limit_hit("rate_limit_error"));
    assert!(limit_hit("You hit your weekly limit"));
    assert!(limit_hit("hit your limit"));
    assert!(limit_hit(&format!("hit your {}limit", "x".repeat(20))));
    assert!(!limit_hit(&format!("hit your {}limit", "x".repeat(21))));
    assert!(!limit_hit("hit your weekly\nlimit"));
    assert!(!limit_hit("hit your 😀😀😀😀😀😀😀😀😀😀😀 limit"));
    assert!(!limit_hit("hit your"));
    assert!(!limit_hit("You hit your weekly"));
    assert!(!limit_hit("rate limiting with a token bucket"));
    assert!(refusal("usage limit"));
    assert!(!refusal(&format!("usage limit {}", "x".repeat(300))));
}

#[test]
fn skill_bodies_split_on_rule_lines() {
    assert_eq!(skill_body("---\nname: x\n---\n\nBody\n"), "Body");
    assert_eq!(skill_body("---\nname: x\n---  \nA\n---\nB"), "A\n---\nB");
    assert_eq!(skill_body("---\na\n---\n\n\nB"), "B");
    assert_eq!(skill_body("---\r\na\r\n---\r\nB\r\n"), "B");
    assert_eq!(skill_body("no frontmatter"), "");
    assert_eq!(skill_body("x---\n---\n---\nB"), "B");
    assert_eq!(skill_body("---\na\n---"), "");
    assert!(has_rule("---"));
    assert!(has_rule("---  "));
    assert!(has_rule("a\r---"));
    assert!(!has_rule("--- x"));
    assert!(!has_rule("----x"));
}

#[test]
fn numbers_follow_javascript() {
    for (s, want) in [
        ("3", 3.0),
        (" 4 ", 4.0),
        ("", 0.0),
        ("0x10", 16.0),
        ("0o7", 7.0),
        ("0b11", 3.0),
        ("1e1", 10.0),
        ("+5", 5.0),
    ] {
        assert!((number(s) - want).abs() < f64::EPSILON, "{s}");
    }
    assert_eq!(number("Infinity"), f64::INFINITY);
    assert_eq!(number("-Infinity"), f64::NEG_INFINITY);
    for s in ["abc", "0x", "inf", "1e", "."] {
        assert!(number(s).is_nan(), "{s}");
    }
    assert_eq!(
        (count(2.7), count(0.5), count(f64::NAN), count(-1.0)),
        (2, 0, 0, 0)
    );
    let args = [String::new(), "2".to_owned()];
    assert_eq!(counts(&args, "4"), ("claude-haiku-4-5-20251001", 2.0, 4.0));
}

#[test]
fn paths_and_environment() {
    let c = ctx(
        Path::new("/no/such/root/x/.."),
        &[("TMPDIR", "/t/"), ("HOME", "/h")],
    );
    assert_eq!(tmpdir(&c), PathBuf::from("/t"));
    assert_eq!(home(&c), PathBuf::from("/h"));
    assert_eq!(root(&c), resolve(Path::new("/no/such/root")));
    let c = ctx(Path::new("."), &[("TMP", "/"), ("USERPROFILE", "/u")]);
    assert_eq!(tmpdir(&c), PathBuf::from("/"));
    assert_eq!(home(&c), PathBuf::from("/u"));
    let c = ctx(Path::new("."), &[]);
    assert_eq!(tmpdir(&c), std::env::temp_dir());
    assert_eq!(home(&c), PathBuf::new());
    assert_eq!(
        resolve(Path::new("a/./b/../c")),
        std::env::current_dir().unwrap().join("a/c")
    );
    assert_eq!(
        (
            basename("a/b.js"),
            basename("a/"),
            basename("/"),
            basename("b")
        ),
        ("b.js", "a", "", "b")
    );
}

#[test]
fn temp_dirs_copies_and_prompts() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let c = ctx(d, &[("TMPDIR", &d.to_string_lossy())]);
    let t = temp(&c, "x-").unwrap();
    assert!(t.path().starts_with(d));
    let missing = ctx(d, &[("TMPDIR", &d.join("none").to_string_lossy())]);
    assert!(temp(&missing, "x-").is_err());
    std::fs::create_dir_all(d.join("src/sub")).unwrap();
    std::fs::write(d.join("src/sub/a.txt"), "a").unwrap();
    std::fs::write(d.join("src/b.txt"), "b").unwrap();
    copy_dir(&d.join("src"), &d.join("dst")).unwrap();
    assert_eq!(
        std::fs::read_to_string(d.join("dst/sub/a.txt")).unwrap(),
        "a"
    );
    assert!(copy_dir(&d.join("none"), &d.join("dst2")).is_err());
    copy_into(&d.join("src/b.txt"), t.path()).unwrap();
    assert!(t.path().join("b.txt").exists());
    assert!(
        copy_into(&d.join("none.txt"), t.path())
            .unwrap_err()
            .starts_with("cannot copy")
    );
    std::fs::write(d.join("skill.md"), "---\nname: x\n---\nRules\n").unwrap();
    assert_eq!(prompt(&d.join("skill.md"), "chisle").unwrap(), "Rules\n");
    std::fs::write(d.join("empty.md"), "---\n---\n").unwrap();
    assert_eq!(
        prompt(&d.join("empty.md"), "x").unwrap_err(),
        "empty x system prompt"
    );
    assert!(prompt(&d.join("none.md"), "x").is_err());
}

#[test]
fn console_and_pool() {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    {
        let con = Console::new(&mut out, &mut err);
        con.say("a");
        con.err("b");
        let seen = Mutex::new(Vec::new());
        let stop = AtomicBool::new(false);
        pool(2.0, (1..=5).collect(), &stop, |n| {
            seen.lock().unwrap().push(n);
        });
        assert_eq!(seen.lock().unwrap().len(), 5);
        stop.store(true, Ordering::SeqCst);
        pool(2.0, (1..=5).collect(), &stop, |n| {
            seen.lock().unwrap().push(n);
        });
        assert_eq!(seen.lock().unwrap().len(), 5);
    }
    assert_eq!((out, err), (b"a\n".to_vec(), b"b\n".to_vec()));
}

fn limits(ms: u64, max: usize, kill: bool) -> Limits {
    Limits {
        timeout: Duration::from_millis(ms),
        max_buffer: max,
        kill,
    }
}

#[test]
fn exec_reports_spawn_errors_like_node() {
    let r = exec(
        &mut Command::new("/no/such/program"),
        b"",
        limits(1000, 10, false),
    );
    assert_eq!(r.spawn_error.as_deref(), Some("ENOENT"));
    assert!(!r.ok());
    assert_eq!(
        r.sync_error(Path::new("/b")).unwrap(),
        "spawnSync /b ENOENT"
    );
    assert_eq!(r.exec_error("claude", &[]).unwrap(), "spawn claude ENOENT");
    #[cfg(unix)]
    {
        let dir = tempfile::tempdir().unwrap();
        let r = exec(&mut Command::new(dir.path()), b"", limits(1000, 10, false));
        assert_eq!(r.spawn_error.as_deref(), Some("EACCES"));
    }
    assert_eq!(errno(&std::io::Error::other("odd")), "odd");
    assert_eq!(Done::default().signal(), None);
}

#[cfg(unix)]
fn sh(script: &str) -> Command {
    let mut c = Command::new("sh");
    c.args(["-c", script]);
    c
}

#[cfg(unix)]
#[test]
fn exec_runs_children_with_node_limits() {
    let r = exec(
        &mut sh("cat; echo err >&2; exit 3"),
        b"in",
        limits(5000, 100, false),
    );
    assert_eq!((r.stdout.as_str(), r.stderr.as_str()), ("in", "err\n"));
    assert!(!r.ok() && r.sync_error(Path::new("x")).is_none() && r.signal().is_none());
    let args = ["-c".to_owned(), String::new()];
    assert_eq!(
        r.exec_error("sh", &args).unwrap(),
        "Command failed: sh -c \nerr\n"
    );
    assert_eq!(
        r.exec_error("sh", &[]).unwrap(),
        "Command failed: sh\nerr\n"
    );
    let r = exec(&mut sh("printf ok"), b"", limits(5000, 100, false));
    assert!(r.ok() && r.exec_error("sh", &[]).is_none());
}

#[cfg(unix)]
#[test]
fn exec_stops_children_like_node() {
    let r = exec(&mut sh("exec sleep 5"), b"", limits(50, 100, false));
    assert!(r.timed_out);
    assert_eq!(r.signal().as_deref(), Some("SIGTERM"));
    assert_eq!(
        r.sync_error(Path::new("/b")).unwrap(),
        "spawnSync /b ETIMEDOUT"
    );
    let r = exec(
        &mut sh("trap '' TERM; exec sleep 5"),
        b"",
        limits(50, 100, true),
    );
    assert_eq!(r.signal().as_deref(), Some("SIGKILL"));

    let r = exec(
        &mut sh("yes | head -c 100000; exec sleep 5"),
        b"",
        limits(5000, 10, false),
    );
    assert!(r.overflow && !r.timed_out);
    assert_eq!(r.stdout, "y\ny\ny\ny\ny\n");
    assert_eq!(
        r.sync_error(Path::new("/b")).unwrap(),
        "spawnSync /b ENOBUFS"
    );
    assert_eq!(
        r.exec_error("sh", &[]).unwrap(),
        "stdout maxBuffer length exceeded"
    );

    for (script, name) in [
        ("kill -ABRT $$", "SIGABRT"),
        ("kill -SEGV $$", "SIGSEGV"),
        ("kill -HUP $$", "SIG1"),
    ] {
        assert_eq!(
            exec(&mut sh(script), b"", limits(5000, 100, false))
                .signal()
                .as_deref(),
            Some(name)
        );
    }
    let kept = Mutex::new(Vec::new());
    capped(None::<&[u8]>, 1, &AtomicBool::new(false), &kept);
    assert!(kept.lock().unwrap().is_empty());
}

/// A grandchild that keeps the pipes open does not hold the call past its
/// deadline, whether the child was killed or exited on its own.
#[cfg(unix)]
#[test]
fn exec_returns_at_the_deadline_whatever_descendants_hold() {
    let started = Instant::now();
    let r = exec(
        &mut sh("sleep 5 & echo started; exec sleep 5"),
        b"",
        limits(300, 100, false),
    );
    assert!(r.timed_out);
    assert_eq!(
        r.stdout,
        "started
"
    );
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    let started = Instant::now();
    let r = exec(&mut sh("echo hi; sleep 5 &"), b"", limits(300, 100, false));
    assert!(r.ok() && !r.timed_out);
    assert_eq!(
        r.stdout,
        "hi
"
    );
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
}

/// Output still in the pipes when a child exits on its own is read before
/// the result is fixed: its overflow counts, and it gets a grace past the
/// deadline. A grandchild writing late stands in for a slow reader.
#[cfg(unix)]
#[test]
fn exec_reads_what_a_child_left_in_the_pipes() {
    let r = exec(&mut sh("printf 01234567890"), b"", limits(5000, 10, false));
    assert!(r.overflow && !r.ok());
    assert_eq!(r.stdout, "0123456789");
    let r = exec(
        &mut sh("printf 0123456789; (sleep 0.2; printf x) &"),
        b"",
        limits(5000, 10, false),
    );
    assert!(r.overflow && !r.timed_out && !r.ok());
    assert_eq!(r.stdout, "0123456789");
    let r = exec(
        &mut sh("sleep 0.9; printf a; (sleep 0.25; printf b) &"),
        b"",
        limits(1000, 100, false),
    );
    assert!(r.ok(), "timed out: {}", r.timed_out);
    assert_eq!(r.stdout, "ab");
}

/// An executable shell script named `name` in `dir`.
#[cfg(unix)]
pub fn stub(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
    p
}

/// `PATH` with `bin` first, then the system's.
#[cfg(unix)]
pub fn path_with(bin: &Path) -> String {
    format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    )
}

/// Runs a streaming command, returning its output.
pub fn streamed(run: fn(&Ctx, &[String], &Console) -> u8, c: &Ctx, args: &[&str]) -> crate::Out {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    let code = run(c, &args, &Console::new(&mut out, &mut err));
    crate::Out {
        stdout: String::from_utf8(out).unwrap(),
        stderr: String::from_utf8(err).unwrap(),
        code,
    }
}

#[test]
fn windows_shim_resolution_follows_path_and_extension_precedence() {
    let dir = tempfile::tempdir().unwrap();
    let (d1, d2) = (dir.path().join("first"), dir.path().join("second"));
    for sub in ["sub", "pi", "dir_only.cmd"] {
        std::fs::create_dir_all(d1.join(sub)).unwrap();
    }
    std::fs::create_dir_all(&d2).unwrap();
    for f in [
        d1.join("both.exe"),
        d1.join("both.cmd"),
        d1.join("pi.cmd"),
        d1.join("pi.cmd.exe"),
        d1.join("sub/pi.exe"),
        d1.join("pi/.exe"),
        d2.join("dir_only.cmd"),
        d2.join("legacy.bat"),
        d2.join("pi.exe"),
    ] {
        std::fs::write(f, "").unwrap();
    }

    let path = std::env::join_paths([Path::new(""), &d1, &d2]).unwrap();
    let os = std::ffi::OsStr::new;
    for (prog, want) in [
        ("both", Some(d1.join("both.exe"))),
        ("pi", Some(d1.join("pi.cmd"))),
        ("dir_only", Some(d2.join("dir_only.cmd"))),
        ("legacy", Some(d2.join("legacy.bat"))),
        ("missing", None),
        ("pi.cmd", None),
        ("sub/pi", None),
        ("pi/", None),
        (".", None),
    ] {
        assert_eq!(path::resolve_in_path(os(prog), &path), want, "{prog}");
    }
}

#[test]
fn find_path_env_prefers_extra_case_insensitively() {
    let dir = tempfile::tempdir().unwrap();
    let (d1, d2) = (dir.path().join("first"), dir.path().join("second"));
    let os = std::ffi::OsStr::new;
    let c = ctx(dir.path(), &[("Path", &d1.to_string_lossy())]);
    assert_eq!(path::find_path_env(&c, &[]), Some(d1.as_os_str()));
    assert_eq!(
        path::find_path_env(&c, &[("PATH", &d1), ("Path", &d2)]),
        Some(d2.as_os_str())
    );
    assert_eq!(
        path::find_path_env(&c, &[("PATH", Path::new(""))]),
        Some(os(""))
    );
    assert_eq!(path::find_path_env(&ctx(dir.path(), &[]), &[]), None);
}
