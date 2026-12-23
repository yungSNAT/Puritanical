// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Tests for `puritanical_tools::hooks::compress` and `puritanical-tools hook compress-output`.

use puritanical_tools::hooks::compress::{
    DEFAULT_HEAD_LINES, DEFAULT_MAX_CHARS, DEFAULT_TAIL_LINES, Limits, OpenCodeInput, command_of,
    compress_for_opencode, copilot_tool_allowed, dedup_check, env_tool_list, extract_text,
    handle_hook_stdin, is_copilot_payload, limits_for, opencode_tool_allowed, powershell_command,
    process_payload, rebuild_response, record_savings, sha256_hex, spill, tool_allowed, transform,
    unsafe_tool_name, utf16_len,
};
use puritanical_tools::hooks::config::Env;
use serde_json::json;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn make_env(pairs: &[(&str, &str)]) -> Env {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

fn big_lines(n: usize) -> String {
    (0..n)
        .map(|i| format!("line {i} {}", "x".repeat(80)))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn allowlists_and_limits() {
    let empty = Env::new();
    assert_eq!(
        (utf16_len("a😀"), sha256_hex("").len(), DEFAULT_MAX_CHARS),
        (3, 64, 8000)
    );
    assert_eq!(env_tool_list(&empty), None);
    assert!(tool_allowed("Bash", &empty) && tool_allowed("mcp__gh__list", &empty));
    assert!(!tool_allowed("", &empty) && !tool_allowed("Read", &empty));
    assert!(unsafe_tool_name("mcp__fs__read_file"));
    assert!(copilot_tool_allowed("bash", &empty) && !copilot_tool_allowed("", &empty));
    assert!(!copilot_tool_allowed("view", &empty) && opencode_tool_allowed("bash", &empty));
    assert!(!opencode_tool_allowed("", &empty) && !opencode_tool_allowed("read", &empty));

    let custom = make_env(&[("PURITANICAL_COMPRESS_TOOLS", "CustomTool, Bash")]);
    assert!(tool_allowed("CustomTool", &custom) && copilot_tool_allowed("CustomTool", &custom));
    assert!(opencode_tool_allowed("CustomTool", &custom) && !tool_allowed("Read", &custom));
    assert_eq!(limits_for(&empty), Limits::default());
    let lenv = make_env(&[
        ("PURITANICAL_COMPRESS_MAX_CHARS", "+500"),
        ("PURITANICAL_COMPRESS_HEAD_LINES", "bad"),
        ("PURITANICAL_COMPRESS_TAIL_LINES", "0"),
    ]);
    assert_eq!(
        limits_for(&lenv),
        Limits {
            max_chars: 500,
            head_lines: DEFAULT_HEAD_LINES,
            tail_lines: DEFAULT_TAIL_LINES,
        }
    );
}

#[test]
fn extract_and_rebuild_shapes() {
    assert_eq!(extract_text(&json!(null)), None);
    assert_eq!(extract_text(&json!("hi")).as_deref(), Some("hi"));
    assert_eq!(extract_text(&json!(true)).as_deref(), Some("true"));
    assert_eq!(extract_text(&json!(42)).as_deref(), Some("42"));
    let arr = json!([{"text": "a"}, {"content": {"text": "b"}}, {"text": ""}]);
    assert_eq!(extract_text(&arr).as_deref(), Some("a\nb"));
    let obj = json!({"stdout": "out", "stderr": "err", "content": {"text": "c"}});
    assert_eq!(extract_text(&obj).as_deref(), Some("out\nerr\nc"));
    assert_eq!(
        extract_text(&json!({"content": []})).as_deref(),
        Some("{\"content\":[]}")
    );
    assert_eq!(
        extract_text(&json!({"other": 1})).as_deref(),
        Some("{\"other\":1}")
    );
    assert_eq!(rebuild_response(&json!("x"), "y"), Some(json!("y")));
    assert_eq!(
        rebuild_response(&json!({"stdout": "a", "stderr": "b"}), "y"),
        Some(json!({"stdout": "y", "stderr": ""}))
    );
    assert_eq!(
        rebuild_response(&json!({"output": "a"}), "y"),
        Some(json!({"output": "y"}))
    );
    assert_eq!(rebuild_response(&json!({"other": 1}), "y"), None);
    assert_eq!(rebuild_response(&json!([1]), "y"), None);
}

#[test]
fn command_of_and_powershell_filter_safety() {
    assert_eq!(command_of(None), None);
    let obj = json!({"command": "git status"});
    assert_eq!(command_of(Some(&obj)).as_deref(), Some("git status"));
    let str_json = json!("{\"command\":\"npm test\"}");
    assert_eq!(command_of(Some(&str_json)).as_deref(), Some("npm test"));
    assert_eq!(command_of(Some(&json!("{bad"))), None);
    for bad in [
        "git status\nfoo",
        "echo `n",
        "echo \\\"",
        "cmd --% arg",
        "a | b",
        "cd . >||& git status",
        "cd . >&& git status",
        "FOO=1 git status",
        "env git status",
        "ls -la",
    ] {
        assert_eq!(powershell_command(bad), None, "{bad}");
    }
    assert_eq!(powershell_command("git status;"), Some("git status;"));
    assert_eq!(
        powershell_command("echo ok && git status"),
        Some("echo ok && git status")
    );
}

#[test]
fn dedup_single_session_and_legacy_formats() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new();
    let big = "a".repeat(3000);
    let off = make_env(&[("PURITANICAL_COMPRESS_DEDUP", "0")]);
    let check = |txt: &str, sid: Option<&str>, cid: Option<&str>, e: &Env| {
        dedup_check("Bash", txt, sid, cid, dir.path(), false, e)
    };
    assert_eq!(check(&big, Some("s1"), None, &off), None);
    assert_eq!(check(&big, None, None, &env), None);
    assert_eq!(check("short", Some("s1"), None, &env), None);
    assert_eq!(check(&big, Some("s1"), Some("c1"), &env), None);
    assert_eq!(check(&big, Some("s1"), Some("c1"), &env), None);
    assert!(check(&big, Some("s1"), Some("c2"), &env).is_some());

    let last = dir.path().join(".puritanical-compress-last.json");
    let old = format!(
        r#"{{"session":"s1","tools":{{"Bash":"{}"}}}}"#,
        sha256_hex(&big)
    );
    fs::write(&last, old).unwrap();
    assert!(check(&big, Some("s1"), None, &env).is_some());
    fs::write(&last, r#"{"session":"s1","tools":[]}"#).unwrap();
    assert_eq!(check(&big, Some("s1"), None, &env), None);
}

#[cfg(unix)]
#[test]
fn dedup_keeps_the_previous_record_if_the_update_fails() {
    use std::os::unix::fs::PermissionsExt;

    if rustix::process::geteuid().is_root() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let text = "x".repeat(3000);
    let env = Env::new();
    let check =
        |text: &str| dedup_check("Bash", text, Some("session"), None, dir.path(), false, &env);
    assert_eq!(check(&text), None);
    let record = dir.path().join(".puritanical-compress-last.json");
    let before = fs::read(&record).unwrap();

    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500)).unwrap();
    let result = check(&"y".repeat(3000));
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();

    assert_eq!(result, None);
    assert_eq!(fs::read(&record).unwrap(), before);
    assert!(check(&text).is_some());
}

#[test]
fn dedup_per_session_pruning_and_unsafe_paths() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new();
    let big = "a".repeat(3000);
    let bad = dir.path().join("not-a-dir");
    fs::write(&bad, "x").unwrap();
    assert_eq!(
        dedup_check("Bash", &big, Some("s1"), None, &bad, true, &env),
        None
    );
    assert_eq!(
        dedup_check("Bash", &big, Some("s1"), None, &bad, false, &env),
        None
    );

    let unsafe_dir = dir.path().join("unsafe-dedup");
    fs::create_dir_all(unsafe_dir.join(".puritanical-compress-last.json")).unwrap();
    assert_eq!(
        dedup_check("Bash", &big, Some("s1"), None, &unsafe_dir, false, &env),
        None
    );

    let dedup_folder = dir.path().join("puritanical-dedup");
    fs::create_dir_all(&dedup_folder).unwrap();
    fs::write(dedup_folder.join("ignore.txt"), "x").unwrap();
    fs::write(dedup_folder.join(format!("{}.json", "z".repeat(64))), "x").unwrap();
    for i in 0..22 {
        let sid = format!("sess-{i}");
        let _ = dedup_check("Bash", &big, Some(&sid), None, dir.path(), true, &env);
    }
    let n = fs::read_dir(&dedup_folder)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".json"))
        .count();
    assert_eq!(n, 21);
}

#[test]
fn spill_and_pruning() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new();
    let big = "a".repeat(3000);
    let u16_big: Vec<u16> = big.encode_utf16().collect();
    let bad = dir.path().join("not-a-dir");
    fs::write(&bad, "x").unwrap();

    let off = make_env(&[("PURITANICAL_COMPRESS_SPILL", "0")]);
    assert_eq!(spill(&big, &u16_big, "Bash", dir.path(), &off), None);
    let cred = format!("{big}\n{}{}{}\n", "AK", "IA", "Q".repeat(16));
    let cred_u16: Vec<u16> = cred.encode_utf16().collect();
    assert_eq!(spill(&cred, &cred_u16, "Bash", dir.path(), &env), None);
    assert_eq!(spill(&big, &u16_big, "Bash", &bad, &env), None);

    let p1 = spill(&big, &u16_big, "!!!", dir.path(), &env).unwrap();
    assert!(
        p1.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("tool-")
    );
    assert_eq!(spill(&big, &u16_big, "!!!", dir.path(), &env).unwrap(), p1);

    let blocked = dir.path().join("blocked");
    let target = blocked
        .join("puritanical-spill")
        .join(format!("Bash-{}.txt", &sha256_hex(&big)[..12]));
    fs::create_dir_all(target).unwrap();
    assert_eq!(spill(&big, &u16_big, "Bash", &blocked, &env), None);

    let spill_folder = dir.path().join("puritanical-spill");
    fs::write(spill_folder.join("note.md"), "skip").unwrap();
    for i in 0..42 {
        fs::write(spill_folder.join(format!("old-{i}.txt")), "x").unwrap();
    }
    let kept = spill(&big, &u16_big, "Bash", dir.path(), &env).unwrap();
    assert!(kept.is_file());
    let txt_count = fs::read_dir(&spill_folder)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".txt"))
        .count();
    assert_eq!(txt_count, 40);
    let reused = spill(&big, &u16_big, "Bash", dir.path(), &env).unwrap();
    assert_eq!(reused, kept);
    assert!(reused.is_file());
}

#[test]
fn savings_ledger_handles_unsafe_and_corrupt_files() {
    let dir = tempfile::tempdir().unwrap();
    let bad_root = dir.path().join("not-a-dir");
    fs::write(&bad_root, "x").unwrap();
    record_savings(10, &bad_root);

    let bad_stats = dir.path().join("bad-stats");
    fs::create_dir_all(bad_stats.join(".puritanical-compress-stats.json")).unwrap();
    record_savings(10, &bad_stats);

    let stats_path = dir.path().join(".puritanical-compress-stats.json");
    fs::write(&stats_path, "{bad").unwrap();
    record_savings(100, dir.path());
    record_savings(50, dir.path());
    let stats: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(stats_path).unwrap()).unwrap();
    assert_eq!(
        (stats["savedChars"].as_u64(), stats["events"].as_u64()),
        (Some(150), Some(2))
    );
}

#[test]
fn transform_cases() {
    let dir = tempfile::tempdir().unwrap();
    let env = make_env(&[("XDG_CONFIG_HOME", dir.path().join("xdg").to_str().unwrap())]);
    let no_filt = make_env(&[("PURITANICAL_COMPRESS_FILTERS", "0")]);
    let big = big_lines(300);
    let lim = Limits::default();
    let run_t = |s: &str, t: Option<&str>, d: Option<&Path>, c: Option<&str>, e: &Env| {
        transform(s, lim, t, d, c, e)
    };
    assert_eq!(run_t("", None, None, None, &env), None);
    let git_out = "On branch main\nChanges not staged for commit:\n\tmodified:   a.rs\n\nno changes added to commit\n";
    assert!(run_t(git_out, Some("Bash"), None, Some("git status"), &env).is_some());
    assert_eq!(
        run_t("tiny", Some("PowerShell"), None, Some("git status"), &env),
        None
    );
    assert_eq!(run_t("tiny", Some("Bash"), None, Some("   "), &env), None);
    assert_eq!(
        run_t(
            &"z".repeat(2000),
            Some("Bash"),
            Some(dir.path()),
            None,
            &env
        ),
        None
    );
    assert!(run_t(&big, None, None, None, &env).is_some());
    assert!(run_t(&big, Some("Bash"), Some(dir.path()), Some("   "), &no_filt).is_some());
    let no_scrub = make_env(&[("PURITANICAL_COMPRESS_SCRUB", "0")]);
    assert!(run_t(&big, Some("Bash"), Some(dir.path()), None, &no_scrub).is_some());
    let tiny_lim = Limits {
        max_chars: 10,
        head_lines: 60,
        tail_lines: 40,
    };
    assert_eq!(
        transform(&"x".repeat(12), tiny_lim, Some("Bash"), None, None, &env),
        None
    );
}

#[test]
fn opencode_compression_pipeline() {
    let dir = tempfile::tempdir().unwrap();
    let env = make_env(&[("XDG_CONFIG_HOME", dir.path().join("xdg").to_str().unwrap())]);
    let big = big_lines(300);
    let run_oc = |txt: &str, mode: &str, sid: Option<&str>, cid: Option<&str>| {
        let req = OpenCodeInput {
            tool_name: "bash",
            text: txt,
            mode,
            session_id: sid,
            call_id: cid,
            command: None,
            state_dir_override: Some(dir.path()),
        };
        compress_for_opencode(&req, &env)
    };
    assert_eq!(run_oc(&big, "off", None, None), None);
    assert_eq!(run_oc("tiny", "on", None, None), None);
    assert_eq!(run_oc(&"z".repeat(2000), "on", None, None), None);
    let oc = run_oc(&big, "on", Some("oc1"), Some("c1")).unwrap();
    assert!(utf16_len(&oc) <= DEFAULT_MAX_CHARS);
    let oc_dup = run_oc(&big, "on", Some("oc1"), Some("c2")).unwrap();
    assert!(oc_dup.len() < big.len());
    let scrub_only = format!("{}\n{}", "\x1b[32m".repeat(50), "ok\n".repeat(400));
    assert!(run_oc(&scrub_only, "on", None, None).is_some());
    let no_scrub = make_env(&[
        ("PURITANICAL_COMPRESS_SCRUB", "0"),
        ("PURITANICAL_STATE_DIR", dir.path().to_str().unwrap()),
    ]);
    let req_no_scrub = OpenCodeInput {
        tool_name: "bash",
        text: &big,
        mode: "on",
        session_id: None,
        call_id: None,
        command: None,
        state_dir_override: None,
    };
    assert!(compress_for_opencode(&req_no_scrub, &no_scrub).is_some());
    let huge_lim = make_env(&[
        ("PURITANICAL_COMPRESS_HEAD_LINES", &usize::MAX.to_string()),
        ("PURITANICAL_COMPRESS_TAIL_LINES", &usize::MAX.to_string()),
    ]);
    let req_huge = OpenCodeInput {
        state_dir_override: Some(dir.path()),
        ..req_no_scrub
    };
    let bounded = compress_for_opencode(&req_huge, &huge_lim).unwrap();
    assert!(utf16_len(&bounded) <= DEFAULT_MAX_CHARS);
}

#[test]
fn every_opencode_cut_keeps_its_recovery_path_and_ends_a_repeat() {
    let dir = tempfile::tempdir().unwrap();
    let run = |text: &str, call_id: &str| {
        let req = OpenCodeInput {
            tool_name: "bash",
            text,
            mode: "on",
            session_id: Some("cuts"),
            call_id: Some(call_id),
            command: None,
            state_dir_override: Some(dir.path()),
        };
        compress_for_opencode(&req, &Env::new())
    };
    let short = "item ".repeat(600);
    assert_eq!(run(&short, "c1"), None);
    assert!(run(&short, "c2").unwrap().contains("byte-identical"));
    for call_id in ["c3", "c4"] {
        let cut = run(&big_lines(300), call_id).unwrap();
        assert!(cut.contains("Full output: "), "{cut}");
    }
    assert_eq!(run(&short, "c5"), None);
}

#[test]
fn opencode_dedup_oversized_marker_falls_through() {
    let dir = tempfile::tempdir().unwrap();
    let long_tool = "t".repeat(2200);
    let env = make_env(&[("PURITANICAL_COMPRESS_TOOLS", &long_tool)]);
    let med = "m".repeat(2100);
    let run = |cid: &str| {
        let req = OpenCodeInput {
            tool_name: &long_tool,
            text: &med,
            mode: "on",
            session_id: Some("lt"),
            call_id: Some(cid),
            command: None,
            state_dir_override: Some(dir.path()),
        };
        compress_for_opencode(&req, &env)
    };
    assert_eq!(run("c1"), None);
    assert_eq!(run("c2"), None);
}

#[test]
fn only_complete_plain_results_in_one_context_can_repeat() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().to_str().unwrap();
    let env = make_env(&[("CLAUDE_CONFIG_DIR", dir), ("COPILOT_HOME", dir)]);
    let run = |payload: &serde_json::Value| process_payload(payload, Some("on"), &env);
    let text = "item ".repeat(600);
    let plain = json!({"tool_name":"Bash", "session_id":"s", "tool_response": text});
    assert_eq!(run(&plain), None);
    for (field, value) in [
        ("agent_id", json!("worker")),
        ("truncated", json!(true)),
        ("stashed", json!(true)),
        ("persistedOutputPath", json!("saved.log")),
        ("tool_response", json!({"stdout": text, "stderr": ""})),
    ] {
        let mut other = plain.clone();
        other[field] = value;
        assert_eq!(run(&other), None, "{field}");
    }
    assert!(run(&plain).unwrap().contains("byte-identical"));
    let cut = json!({"tool_name":"Bash", "session_id":"s", "tool_response":"data ".repeat(6000)});
    for _ in 0..2 {
        assert!(run(&cut).unwrap().contains("Full output: "));
    }
    let mut copilot = json!({"toolName":"bash", "sessionId":"cp", "toolResult":{"resultType":"success","textResultForLlm":text}});
    assert_eq!(run(&copilot), None);
    copilot["agentId"] = json!("other");
    assert_eq!(run(&copilot), None);
    copilot["agentId"] = json!(null);
    copilot["toolResult"]["truncated"] = json!(true);
    assert_eq!(run(&copilot), None);
    copilot["toolResult"]["truncated"] = json!(false);
    assert!(run(&copilot).unwrap().contains("byte-identical"));
}

#[test]
fn a_large_or_partial_result_in_between_ends_a_repeat() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().to_str().unwrap();
    let env = make_env(&[("CLAUDE_CONFIG_DIR", dir), ("COPILOT_HOME", dir)]);
    let run = |payload: &serde_json::Value| process_payload(payload, Some("on"), &env);
    let is_repeat = |payload| run(payload).is_some_and(|out| out.contains("byte-identical"));
    let text = "item ".repeat(600);
    let claude = json!({"tool_name":"Bash", "session_id":"s", "tool_response":text});
    let copilot =
        json!({"toolName":"bash", "sessionId":"s", "toolResult":{"textResultForLlm":text}});
    let large = json!("data ".repeat(6000));
    let mut other = claude.clone();
    other["tool_response"] = large.clone();
    let mut partial = claude.clone();
    partial["tool_response"] = json!({"stdout": "other ".repeat(600), "stderr": ""});
    let mut other_copilot = copilot.clone();
    other_copilot["toolResult"]["textResultForLlm"] = large;
    for (plain, mut between) in [
        (&claude, other),
        (&claude, partial),
        (&copilot, other_copilot),
    ] {
        is_repeat(plain);
        assert!(is_repeat(plain));
        run(&between);
        assert!(!is_repeat(plain), "{between}");
        // A subagent's result is not in this context.
        between["agent_id"] = json!("worker");
        run(&between);
        assert!(is_repeat(plain), "{between}");
    }
}

#[test]
fn claude_and_copilot_payload_handling() {
    let dir = tempfile::tempdir().unwrap();
    let (claude, copilot, xdg) = (
        dir.path().join("claude"),
        dir.path().join("copilot"),
        dir.path().join("xdg"),
    );
    fs::create_dir_all(&claude).unwrap();
    fs::write(claude.join(".puritanical-active"), "on").unwrap();
    let env = make_env(&[
        ("CLAUDE_CONFIG_DIR", claude.to_str().unwrap()),
        ("COPILOT_HOME", copilot.to_str().unwrap()),
        ("XDG_CONFIG_HOME", xdg.to_str().unwrap()),
    ]);
    let big = big_lines(300);
    assert_eq!(process_payload(&json!(1), Some("on"), &env), None);
    assert_eq!(process_payload(&json!({}), Some("off"), &env), None);

    let c1 = json!({"tool_name": "Bash", "tool_input": {"command": "echo hi"}, "tool_response": {"stdout": big, "stderr": ""}, "session_id": "s1", "tool_use_id": "u1"});
    assert!(
        handle_hook_stdin(&c1.to_string(), &env)
            .unwrap()
            .contains("updatedToolOutput")
    );
    let c2 =
        json!({"tool_name": "Bash", "tool_output": big, "session_id": "s1", "tool_use_id": "u2"});
    assert!(handle_hook_stdin(&c2.to_string(), &env).is_some());
    let lone_in = format!(
        r#"{{"tool_name":"Bash","meta":"\\u0000\ud800","tool_response":"\ud800{}\n{}"}}"#,
        "x".repeat(5000),
        "y".repeat(5000)
    );
    let lone_out = handle_hook_stdin(&lone_in, &env).unwrap();
    assert!(lone_out.contains("updatedToolOutput") && lone_out.contains("\\ud800"));

    let cp = json!({"toolName": "bash", "toolArgs": "{\"command\":\"echo hi\"}", "sessionId": "cp1", "toolResult": {"resultType": "failure", "textResultForLlm": big}});
    assert!(is_copilot_payload(&cp));
    let cp_out = handle_hook_stdin(&cp.to_string(), &env).unwrap();
    assert!(cp_out.contains("modifiedResult") && cp_out.contains("failure"));
    assert!(handle_hook_stdin(&cp.to_string(), &env).is_some());
    for skip in [
        json!({"toolName": "view", "toolResult": {"textResultForLlm": big}}),
        json!({"toolName": "bash", "toolResult": {"textResultForLlm": ""}}),
        json!({"tool_name": "Read", "tool_response": big}),
        json!({"tool_name": "Bash", "tool_response": ""}),
    ] {
        assert_eq!(process_payload(&skip, Some("on"), &env), None);
    }
}

#[test]
fn cli_compress_output_subprocess_smoke() {
    let dir = tempfile::tempdir().unwrap();
    let claude = dir.path().join("claude");
    fs::create_dir_all(&claude).unwrap();
    fs::write(claude.join(".puritanical-active"), "on").unwrap();
    let payload =
        json!({"tool_name": "Bash", "tool_response": {"stdout": big_lines(300), "stderr": ""}});
    let mut child = Command::new(env!("CARGO_BIN_EXE_puritanical-tools"))
        .args(["hook", "compress-output"])
        .env("CLAUDE_CONFIG_DIR", &claude)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    let res = child.wait_with_output().unwrap();
    assert_eq!(res.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&res.stdout).contains("updatedToolOutput"));
}
