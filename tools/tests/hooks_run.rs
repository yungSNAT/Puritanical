// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Tests for `puritanical_tools::hooks::run`, `hooks::dispatch`, and `puritanical-tools hook run`.

use puritanical_tools::hooks::config::Env;
use puritanical_tools::hooks::run::{
    added_packages, antigravity_answer, antigravity_guarded, claude_hook, guard_denial,
    guard_words, guarded_programs, quote_posix, rewrite_command, run_wrapped, segments,
};
use puritanical_tools::hooks::{dispatch, resolve_launcher};
use serde_json::json;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;

fn clear_puritanical_env(cmd: &mut Command, state_dir: &Path) {
    for (k, _) in std::env::vars_os() {
        let upper = k.to_string_lossy().to_ascii_uppercase();
        if upper.starts_with("PURITANICAL_") || upper.starts_with("CHISLE_") {
            cmd.env_remove(k);
        }
    }
    cmd.env("HOME", state_dir)
        .env("USERPROFILE", state_dir)
        .env("CLAUDE_CONFIG_DIR", state_dir);
}

fn isolated_cmd(program: &str, state_dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    clear_puritanical_env(&mut cmd, state_dir);
    cmd
}

fn make_env(pairs: &[(&str, &str)]) -> Env {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

#[test]
fn quoting_and_segments() {
    assert_eq!(quote_posix("a/b-c_1.txt"), "a/b-c_1.txt");
    assert_eq!(quote_posix("a 'b'"), "'a '\\''b'\\'''");

    assert_eq!(
        segments("echo 'a && b' && npm test"),
        Some(vec![(0, 14), (16, 25)])
    );
    assert_eq!(
        segments("echo \"a;b\" || echo \\; && echo ${X}"),
        Some(vec![(0, 11), (13, 22), (24, 34)])
    );
    assert_eq!(
        segments("cmd 2>&1; cmd2\ncmd3"),
        Some(vec![(0, 8), (9, 14), (15, 19)])
    );
    for bad in [
        "echo ${UNCLOSED",
        "echo `id`",
        "echo $(id)",
        "(npm test)",
        "cat <<EOF",
        "npm test # c",
        "npm test &",
        "npm test |& cat",
        "echo 'unclosed",
    ] {
        assert_eq!(segments(bad), None, "{bad}");
    }
}

#[test]
fn rewrite_command_cases() {
    assert_eq!(
        guard_words("FOO=1 \"npm\" | tee"),
        vec!["FOO=1", "npm", "tee"]
    );
    let empty = BTreeSet::new();
    let pfx = "/bin/pt hook run -- ";
    let rw = |c: &str, g: &BTreeSet<String>| rewrite_command(c, pfx, g);
    assert_eq!(
        rw("cd app && npm test", &empty).as_deref(),
        Some("cd app && /bin/pt hook run -- npm test")
    );
    assert_eq!(rw("FOO=1", &empty), None);
    assert_eq!(
        rw("FOO=1 npm test", &empty).as_deref(),
        Some("FOO=1 /bin/pt hook run -- npm test")
    );
    for skip in [
        "   ",
        "/bin/pt hook run -- npm test",
        "echo $'hi' && npm test",
        "sudo npm test",
    ] {
        assert_eq!(rw(skip, &empty), None, "{skip}");
    }
    assert_eq!(rw("npm test", &BTreeSet::from(["*".into()])), None);
    assert_eq!(rw("npm test", &BTreeSet::from(["npm".into()])), None);
    assert_eq!(rw("\"npm\" test", &BTreeSet::from(["git".into()])), None);
}

#[test]
fn guarded_programs_and_antigravity_rules() {
    let dir = tempfile::tempdir().unwrap();
    let (claude, proj) = (dir.path().join("claude"), dir.path().join("proj"));
    fs::create_dir_all(&claude).unwrap();
    fs::create_dir_all(proj.join(".claude")).unwrap();
    let rules = r#"{"permissions":{"deny":["Bash(rm:*)","Read(*)"],"ask":"Bash(git push)"}}"#;
    fs::write(claude.join("settings.json"), rules).unwrap();
    fs::write(proj.join(".claude").join("settings.json"), "{bad").unwrap();
    fs::write(
        proj.join(".claude").join("settings.local.json"),
        r#"{"other":1}"#,
    )
    .unwrap();
    assert!(guarded_programs(Some(&proj), &claude).contains("*"));
    let base_g = guarded_programs(None, &claude);
    assert!(base_g.contains("rm") && base_g.contains("git") && !base_g.contains("*"));
    assert!(guarded_programs(Some(&dir.path().join("no-such-cwd")), &claude).contains("rm"));
    fs::write(
        proj.join(".claude").join("settings.json"),
        format!(
            r#"{{"permissions":{{"deny":["Bash(cargo:*)"]}},"pad":"{}"}}"#,
            "x".repeat(4 * 1024 * 1024 + 64)
        ),
    )
    .unwrap();
    assert!(guarded_programs(Some(&proj), &claude).contains("*"));
    fs::write(proj.join(".claude").join("settings.json"), "{}").unwrap();
    fs::write(
        proj.join(".claude").join("settings.local.json"),
        r#"{"permissions":{"deny":["Bash"]}}"#,
    )
    .unwrap();
    let g = guarded_programs(Some(&proj), &claude);
    assert!(g.contains("rm") && g.contains("git") && g.contains("*"));

    assert!(antigravity_guarded(None).is_empty());
    for v in [
        json!(null),
        json!({"deny": "bad"}),
        json!({"deny": [123]}),
        json!({"deny": ["Unknown(x)"]}),
        json!({"deny": ["command(regex:^npm)"]}),
    ] {
        assert!(antigravity_guarded(Some(&v)).contains("*"));
    }
    assert!(antigravity_guarded(Some(&json!({"deny": ["read_file(/etc)"]}))).is_empty());
    let ag = antigravity_guarded(Some(&json!({"ask": ["unsandboxed(cargo test)"]})));
    assert!(ag.contains("cargo") && ag.contains("test"));
}

#[test]
fn dep_guard_detection_and_denial() {
    assert_eq!(
        added_packages("FOO=1 npm install lod\\ash@^4.0 --prefix dir &>err.log /abs/path"),
        vec!["lodash"]
    );
    assert_eq!(
        added_packages("npm install -g typescript"),
        Vec::<String>::new()
    );
    assert_eq!(
        added_packages(
            "yarn add -C pkg-y && pnpm add -w pkg-a && cargo add serde --features derive"
        ),
        vec!["pkg-y", "pkg-a", "serde"]
    );
    assert_eq!(
        added_packages("uv add --editable ./local && go get -t example.com/a"),
        vec!["example.com/a"]
    );
    assert_eq!(
        added_packages("pip3 install 'requests>=2' \\\n flask"),
        vec!["requests", "flask"]
    );
    assert_eq!(added_packages("echo 'unclosed"), Vec::<String>::new());

    let allow = make_env(&[("PURITANICAL_GUARD_DEPS_ALLOW", "lodash")]);
    assert_eq!(guard_denial("npm install lodash", &allow), None);
    let denied = guard_denial("npm install lodash axios", &allow).unwrap();
    assert!(denied.contains("axios") && !denied.contains("lodash"));
}

#[test]
fn claude_hook_cases() {
    let dir = tempfile::tempdir().unwrap();
    let claude = dir.path().join("claude");
    fs::create_dir_all(&claude).unwrap();
    fs::write(claude.join(".puritanical-active"), "on").unwrap();
    let env = make_env(&[
        ("CLAUDE_CONFIG_DIR", claude.to_str().unwrap()),
        ("PURITANICAL_GUARD_DEPS", "1"),
    ]);
    let exe = Path::new("/usr/local/bin/puritanical-tools");

    let deny_in =
        json!({"tool_name": "Bash", "tool_input": {"command": "npm install left-pad"}}).to_string();
    assert!(
        claude_hook(&deny_in, Some(exe), &env, false)
            .unwrap()
            .contains("deny")
    );
    let wrap_in = json!({"tool_name": "Bash", "permission_mode": "bypassPermissions", "cwd": dir.path(), "tool_input": {"command": "npm test"}}).to_string();
    assert!(
        claude_hook(&wrap_in, Some(exe), &env, false)
            .unwrap()
            .contains("hook run -- npm test")
    );
    assert_eq!(claude_hook(&wrap_in, None, &env, false), None);
    assert_eq!(
        claude_hook(&wrap_in, Some(Path::new("puritanical-tools")), &env, false),
        None
    );
    assert_eq!(claude_hook(&wrap_in, Some(exe), &env, true), None);
    let plain = json!({"tool_name": "Bash", "tool_input": {"command": "npm test"}}).to_string();
    assert_eq!(claude_hook(&plain, Some(exe), &env, false), None);
    fs::write(claude.join(".puritanical-active"), "off").unwrap();
    assert_eq!(claude_hook(&wrap_in, Some(exe), &env, false), None);
}

#[test]
fn resolve_launcher_requires_absolute_utf8_paths() {
    let abs = PathBuf::from(if cfg!(windows) {
        r"C:\bin\puritanical-tools.exe"
    } else {
        "/usr/local/bin/puritanical-tools"
    });
    assert_eq!(resolve_launcher(Some(abs.clone()), None), Some(abs.clone()));
    assert_eq!(
        resolve_launcher(None, Some(abs.as_os_str().to_os_string())),
        Some(abs)
    );
    assert_eq!(
        resolve_launcher(None, Some(OsString::from("puritanical-tools"))),
        None
    );
    assert_eq!(resolve_launcher(None, None), None);
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let bad = PathBuf::from(OsString::from_vec(vec![b'/', b'a', 0xff, b'b']));
        assert_eq!(resolve_launcher(Some(bad), None), None);
    }
}

#[test]
fn hook_dispatch_exit_codes() {
    let env = make_env(&[("PURITANICAL_GUARD_DEPS", "1")]);
    let exe = Path::new("/usr/local/bin/puritanical-tools");
    let deny_in =
        json!({"tool_name": "Bash", "tool_input": {"command": "npm install left-pad"}}).to_string();
    let run_d = |args: &[&str], input: &[u8]| {
        let a: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        dispatch(&a, Some(exe), &env, Cursor::new(input), &mut out, &mut err)
    };
    assert_eq!(run_d(&[], b""), 2);
    assert_eq!(run_d(&["bogus"], b""), 2);
    assert_eq!(run_d(&["compress-output"], b"{}"), 0);
    assert_eq!(run_d(&["run", "--antigravity"], b"{}"), 0);
    assert_eq!(run_d(&["run"], b"{}"), 0);
    assert_eq!(run_d(&["run"], deny_in.as_bytes()), 0);
}

#[test]
fn antigravity_hook_opt_in_and_settings_cases() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    fs::create_dir_all(home.join(".gemini").join("antigravity-cli")).unwrap();
    let exe = Path::new("/usr/local/bin/puritanical-tools");
    let allow = r#"{"decision":"allow"}"#;
    let t_rel = "~/.gemini/antigravity-cli/brain/conv-1/.system_generated/logs/transcript.jsonl";
    let ag_in = json!({"conversationId": "conv-1", "transcriptPath": t_rel, "toolCall": {"name": "run_command", "args": {"CommandLine": "npm test", "IsDaemon": false}}}).to_string();
    let chisle = make_env(&[("CHISLE_ANTIGRAVITY_WRAP", "1")]);
    assert_eq!(antigravity_answer(&ag_in, Some(exe), &chisle, false), allow);

    let ag_env = make_env(&[
        ("HOME", home.to_str().unwrap()),
        ("USERPROFILE", home.to_str().unwrap()),
        ("XDG_CONFIG_HOME", dir.path().join("xdg").to_str().unwrap()),
        ("PURITANICAL_ANTIGRAVITY_WRAP", "1"),
    ]);
    assert!(antigravity_answer(&ag_in, Some(exe), &ag_env, false).contains("--state-dir"));
    assert_eq!(antigravity_answer(&ag_in, None, &ag_env, false), allow);
    let t_abs = format!(
        "{}/.gemini/antigravity-cli/brain/conv-2/.system_generated/logs/transcript.jsonl",
        home.to_string_lossy()
    );
    let abs_ag = json!({"conversationId": "conv-2", "transcriptPath": t_abs, "toolCall": {"name": "run_command", "args": {"CommandLine": "npm test"}}}).to_string();
    assert!(antigravity_answer(&abs_ag, Some(exe), &ag_env, false).contains("overwrite"));
    let mut slash_env = ag_env.clone();
    slash_env.insert("HOME".into(), format!("{}/", home.to_string_lossy()));
    slash_env.insert("USERPROFILE".into(), format!("{}/", home.to_string_lossy()));
    assert!(antigravity_answer(&ag_in, Some(exe), &slash_env, false).contains("overwrite"));

    for raw in [
        json!({"conversationId": "other", "transcriptPath": t_rel, "toolCall": {"name": "run_command", "args": {"CommandLine": "npm test"}}}).to_string(),
        json!({"toolCall": {"name": "run_command", "args": {"CommandLine": "npm test", "IsDaemon": true}}}).to_string(),
        json!({"toolCall": {"name": "read_file", "args": {}}}).to_string(),
    ] {
        assert_eq!(antigravity_answer(&raw, Some(exe), &ag_env, false), allow);
    }
    let settings = home
        .join(".gemini")
        .join("antigravity-cli")
        .join("settings.json");
    fs::write(&settings, "{bad").unwrap();
    assert_eq!(antigravity_answer(&ag_in, Some(exe), &ag_env, false), allow);
    fs::write(&settings, r#"{"permissions":{"deny":["command(npm)"]}}"#).unwrap();
    assert_eq!(antigravity_answer(&ag_in, Some(exe), &ag_env, false), allow);
    fs::remove_file(&settings).unwrap();
    fs::create_dir(&settings).unwrap();
    assert_eq!(antigravity_answer(&ag_in, Some(exe), &ag_env, false), allow);
}

#[test]
fn run_wrapped_executes_filters_and_reports_errors() {
    let dir = tempfile::tempdir().unwrap();
    let dstr = dir.path().to_str().unwrap();
    let env = make_env(&[("CLAUDE_CONFIG_DIR", dstr)]);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let empty: [&str; 0] = [];
    assert_eq!(
        run_wrapped(&empty, Some(dir.path()), &env, &mut out, &mut err),
        2
    );
    let missing = ["definitely-not-a-real-binary-xyz".to_string()];
    assert_eq!(
        run_wrapped(&missing, Some(dir.path()), &env, &mut out, &mut err),
        127
    );
    assert!(String::from_utf8_lossy(&err).contains("command not found"));

    let bin = env!("CARGO_BIN_EXE_puritanical-tools");
    let res = isolated_cmd(bin, dir.path())
        .args(["hook", "run", "--", bin, "--version"])
        .output()
        .unwrap();
    assert_eq!(res.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&res.stdout).starts_with("puritanical-tools "));

    let res = isolated_cmd(bin, dir.path())
        .args(["hook", "run", "--state-dir", dstr, "--", bin, "--help"])
        .env("PURITANICAL_COMPRESS_MAX_CHARS", "200")
        .env("PURITANICAL_COMPRESS_HEAD_LINES", "2")
        .env("PURITANICAL_COMPRESS_TAIL_LINES", "2")
        .output()
        .unwrap();
    assert_eq!(res.status.code(), Some(0));
    assert!(res.stdout.len() < 1200 && res.stdout.ends_with(b"\n"));
    assert!(
        dir.path()
            .join(".puritanical-compress-stats.json")
            .is_file()
    );
}

#[cfg(unix)]
#[test]
fn run_wrapped_unix_merged_streams_and_nonexec() {
    let dir = tempfile::tempdir().unwrap();
    let dstr = dir.path().to_str().unwrap();
    let bin = env!("CARGO_BIN_EXE_puritanical-tools");
    let nonexec = dir.path().join("noexec.sh");
    fs::write(&nonexec, "#!/bin/sh\necho hi\n").unwrap();
    let r1 = isolated_cmd(bin, dir.path())
        .args([
            "hook",
            "run",
            "--state-dir",
            dstr,
            "--",
            nonexec.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(r1.status.code(), Some(126));

    let inner = "printf 'first\\n'; printf 'second\\n' >&2; printf 'third\\n'";
    let cmd = format!(
        "{} hook run --state-dir {} -- sh -c {} 2>&1",
        quote_posix(bin),
        quote_posix(dstr),
        quote_posix(inner)
    );
    let r2 = isolated_cmd("sh", dir.path())
        .args(["-c", &cmd])
        .output()
        .unwrap();
    assert_eq!(r2.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&r2.stdout),
        "first\nsecond\nthird\n"
    );

    let r3 = isolated_cmd(bin, dir.path())
        .args([
            "hook",
            "run",
            "--state-dir",
            dstr,
            "--",
            "sh",
            "-c",
            "kill -TERM $$",
        ])
        .output()
        .unwrap();
    assert_eq!(r3.status.code(), Some(128 + 15));
}

#[cfg(unix)]
#[test]
fn run_wrapped_unix_preserves_non_utf8_args() {
    use std::os::unix::ffi::OsStringExt;

    let dir = tempfile::tempdir().unwrap();
    let raw_name = OsString::from_vec(vec![b'f', 0xff, b'o']);
    let target = dir.path().join(&raw_name);
    fs::write(&target, "raw-bytes-ok").unwrap();

    let bin = env!("CARGO_BIN_EXE_puritanical-tools");
    let res = isolated_cmd(bin, dir.path())
        .args(["hook", "run", "--state-dir"])
        .arg(dir.path())
        .args(["--", "cat"])
        .arg(&target)
        .output()
        .unwrap();
    assert_eq!(res.status.code(), Some(0));
    assert_eq!(res.stdout, b"raw-bytes-ok");
}

#[cfg(unix)]
#[test]
fn run_wrapped_unix_signals_and_logical_cwd() {
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    let dstr = dir.path().to_str().unwrap();
    let bin = env!("CARGO_BIN_EXE_puritanical-tools");
    let ready = dir.path().join("ready");
    let mut child = isolated_cmd(bin, dir.path())
        .args([
            "hook",
            "run",
            "--state-dir",
            dstr,
            "--",
            "sh",
            "-c",
            "touch \"$1\"; exec sleep 30",
            "_",
            ready.to_str().unwrap(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    for _ in 0..200 {
        if ready.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(ready.exists());
    let _ = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status();
    assert_eq!(child.wait().unwrap().code(), Some(128 + 15));

    let logical = dir.path().join("logical");
    let target = dir.path().join("target");
    fs::create_dir_all(logical.join(".claude")).unwrap();
    fs::create_dir_all(&target).unwrap();
    fs::write(
        logical.join(".claude").join("settings.json"),
        r#"{"permissions":{"deny":["Bash(cargo:*)"]}}"#,
    )
    .unwrap();
    let link_cwd = logical.join("sub");
    std::os::unix::fs::symlink(&target, &link_cwd).unwrap();
    assert!(guarded_programs(Some(&link_cwd), &dir.path().join("empty-cc")).contains("cargo"));
}

#[cfg(windows)]
#[test]
fn run_wrapped_windows_exit_256_and_merged_pipe() {
    let dir = tempfile::tempdir().unwrap();
    let dstr = dir.path().to_str().unwrap();
    let bin = env!("CARGO_BIN_EXE_puritanical-tools");
    let res = isolated_cmd(bin, dir.path())
        .args([
            "hook",
            "run",
            "--state-dir",
            dstr,
            "--",
            "cmd",
            "/c",
            "exit 256",
        ])
        .output()
        .unwrap();
    assert_eq!(res.status.code(), Some(256));

    let (mut rx, tx) = std::io::pipe().unwrap();
    let tx2 = tx.try_clone().unwrap();
    let mut child = isolated_cmd(bin, dir.path())
        .args([
            "hook",
            "run",
            "--state-dir",
            dstr,
            "--",
            "cmd",
            "/c",
            "echo first& echo second 1>&2& echo third",
        ])
        .stdout(std::process::Stdio::from(tx))
        .stderr(std::process::Stdio::from(tx2))
        .spawn()
        .unwrap();
    let mut merged_out = String::new();
    std::io::Read::read_to_string(&mut rx, &mut merged_out).unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(0));
    let lines: Vec<&str> = merged_out.lines().map(str::trim).collect();
    assert_eq!(lines, vec!["first", "second", "third"]);
}
