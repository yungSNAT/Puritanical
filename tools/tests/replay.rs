// SPDX-License-Identifier: Apache-2.0

//! `replay` over synthetic sessions. The retired script's snapshots remain
//! in `fixtures/replay-golden`. The Claude fixture repeats only oversized
//! results, so the current reports must match the output without deduplication.

mod support;

use puritanical_tools::Out;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use support::{cmd, ok, repo, write};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// `text` with every path separator a slash and the fixture root as `{ROOT}`.
fn portable(text: &str) -> String {
    let root = fixtures()
        .join("replay")
        .to_string_lossy()
        .replace('\\', "/");
    text.replace('\\', "/").replace(&root, "{ROOT}")
}

fn replay(env: &[(&str, &str)], args: &[&str]) -> Out {
    cmd(&repo(), env, &[&["replay"], args].concat())
}

fn root(sub: &str) -> String {
    fixtures().join("replay").join(sub).display().to_string()
}

/// A golden's name, its arguments (the last a fixture directory) and its environment.
type Case = (
    &'static str,
    &'static [&'static str],
    &'static [(&'static str, &'static str)],
);

const LIMITS: &[(&str, &str)] = &[
    ("PURITANICAL_COMPRESS_MAX_CHARS", "4000"),
    ("PURITANICAL_COMPRESS_HEAD_LINES", "10"),
    ("PURITANICAL_COMPRESS_TAIL_LINES", "5"),
];
const BAD_LIMITS: &[(&str, &str)] = &[
    ("PURITANICAL_COMPRESS_MAX_CHARS", "abc"),
    ("PURITANICAL_COMPRESS_HEAD_LINES", "-5"),
    ("PURITANICAL_COMPRESS_TAIL_LINES", "7x"),
];
const NO_FILTERS: &[(&str, &str)] = &[
    ("PURITANICAL_COMPRESS_SCRUB", "0"),
    ("PURITANICAL_COMPRESS_FILTERS", "0"),
];
const CASES: [Case; 13] = [
    ("claude-nodedup", &["claude", "claude"], &[]),
    ("claude-nodedup", &["claude"], &[]),
    ("claude-limits-uncut", &["claude", "claude"], LIMITS),
    ("claude-bad-limits-uncut", &["claude", "claude"], BAD_LIMITS),
    (
        "claude-tools-uncut",
        &["claude", "claude"],
        &[("PURITANICAL_COMPRESS_TOOLS", " Bash, Read ,Grep")],
    ),
    (
        "claude-nodedup",
        &["claude", "claude"],
        &[("PURITANICAL_COMPRESS_DEDUP", "0")],
    ),
    ("claude-plain-uncut", &["claude", "claude"], NO_FILTERS),
    ("pi-default", &["pi", "pi"], &[]),
    (
        "pi-tools",
        &["pi", "pi"],
        &[("PURITANICAL_COMPRESS_TOOLS", "bash,Find")],
    ),
    ("missing-root", &["pi", "missing"], &[]),
    // One raw reserved code point costs its line, not the transcript.
    ("reserved-raw", &["claude", "reserved-raw"], &[]),
    // Results that differ only in a lone surrogate repeat, as in UTF-8.
    ("surrogate-dedup", &["claude", "surrogate-dedup"], &[]),
    // A repeated `tool_use` id without a name replaces the earlier name.
    ("reused-id", &["claude", "reused-id"], &[]),
];

#[test]
fn replay_matches_the_full_reports() {
    for (name, args, env) in CASES {
        let (last, lead) = args.split_last().expect("a root");
        let mut args: Vec<String> = lead.iter().map(|a| (*a).to_string()).collect();
        args.push(root(last));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = replay(env, &args);
        let want = fs::read_to_string(fixtures().join(format!("replay-golden/{name}.txt")))
            .expect("golden")
            .replace("\r\n", "\n");
        assert_eq!(portable(ok(&out)), want, "{name}");
    }
}

fn output(lines: usize) -> String {
    let mut text = String::new();
    for i in 0..lines {
        if i > 0 {
            text.push('\n');
        }
        write!(text, "line {i} {}", "x".repeat(80)).expect("write");
    }
    text
}

fn jsonl(entries: &[serde_json::Value]) -> String {
    entries
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().expect("tempdir")
}

#[test]
fn pi_replay_reads_tool_results_and_reports_marginal_savings() {
    use serde_json::json;
    let dir = tmp();
    let tool = |name: &str| {
        json!({"type": "message", "message": {
            "role": "toolResult", "toolName": name,
            "content": [{"type": "text", "text": output(500)}]}})
    };
    write(
        &dir.path().join("session.jsonl"),
        &jsonl(&[json!({"type": "session"}), tool("bash"), tool("read")]),
    );
    let out = replay(&[], &["pi", &dir.path().display().to_string()]);
    let text = ok(&out);
    assert!(text.contains("replay (pi)"));
    assert!(text.contains("marginal savings"));
    assert!(text.contains("tool_results scanned:        2 "));
    let breakdown = text
        .split("per-tool breakdown (incl. dedup):\n")
        .nth(1)
        .and_then(|t| t.split("\n\nbig outputs NOT touched").next())
        .expect("breakdown");
    assert!(
        breakdown
            .lines()
            .all(|l| l.trim_start().starts_with("bash"))
    );
    assert!(text.contains("  read                 "));
    assert!(!text.contains("saved:                       0 chars"));
}

#[test]
fn claude_replay_never_counts_a_failed_call_as_compressible() {
    use serde_json::json;
    let dir = tmp();
    let used = |id| {
        json!({"message": {"role": "assistant", "content": [
        {"type": "tool_use", "id": id, "name": "Bash", "input": {}}]}})
    };
    let result = |id, error| {
        json!({"message": {"role": "user", "content": [
        {"type": "tool_result", "tool_use_id": id, "is_error": error, "content": output(500)}]}})
    };
    write(
        &dir.path().join("session.jsonl"),
        &jsonl(&[
            used("ok"),
            result("ok", false),
            used("bad"),
            result("bad", true),
        ]),
    );
    let out = replay(&[], &["claude", &dir.path().display().to_string()]);
    let text = ok(&out);
    assert!(text.contains("tool_results scanned:        2 "));
    assert!(text.contains("scrubbed/elided outputs:     1 "));
    assert!(text.contains("big failed outputs, unreachable: 1 "));
}

#[test]
fn claude_replay_applies_the_hooks_powershell_gate() {
    use serde_json::json;
    let dir = tmp();
    let status = "On branch main\nChanges not staged for commit:\n\tmodified:   x.js\n";
    let path = dir.path().display().to_string();
    for (name, command, result, expected) in [
        ("PowerShell", "git status", status, true),
        ("PowerShell", "git status # note", status, false),
        ("PowerShell", "git status # note", &output(500), true),
        ("powershell", "git status", status, false),
    ] {
        let lines = jsonl(&[
            json!({"message":{"role":"assistant","content":[
                {"type":"tool_use","id":"x","name":name,"input":{"command":command}}
            ]}}),
            json!({"message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":"x","content":result}
            ]}}),
        ]);
        write(&dir.path().join("session.jsonl"), &lines);
        let saved = |env: &[(&str, &str)]| {
            let out = replay(env, &["claude", &path]);
            ok(&out).contains("scrubbed/elided outputs:     1 ")
        };
        assert_eq!(saved(&[]), expected, "{name} {command}");
        assert!(!saved(&[("PURITANICAL_COMPRESS_TOOLS", "Bash")]));
    }
}

#[test]
fn claude_replay_reports_per_tool_savings_with_dedup() {
    use serde_json::json;
    let dir = tmp();
    let used = |id, name| {
        json!({"message": {"role": "assistant", "content": [
        {"type": "tool_use", "id": id, "name": name, "input": {}}]}})
    };
    let result = |id| {
        json!({"message": {"role": "user", "content": [
        {"type": "tool_result", "tool_use_id": id, "is_error": false, "content": output(500)}]}})
    };
    let short = |id| {
        json!({"message": {"role": "user", "content": [
        {"type": "tool_result", "tool_use_id": id, "content": output(35)}]}})
    };
    let mut sibling = short("s2");
    sibling["agentId"] = json!("worker");
    write(
        &dir.path().join("session.jsonl"),
        &jsonl(&[
            used("b1", "Bash"),
            result("b1"),
            used("b2", "Bash"),
            result("b2"),
            used("g1", "Grep"),
            result("g1"),
            used("s1", "Glob"),
            short("s1"),
            used("s2", "Glob"),
            sibling,
            json!({"type":"system","subtype":"compact_boundary"}),
            used("s3", "Glob"),
            short("s3"),
            used("s4", "Glob"),
            short("s4"),
        ]),
    );
    let out = replay(
        &[("PURITANICAL_COMPRESS_DEDUP", "1")],
        &["claude", &dir.path().display().to_string()],
    );
    let text = ok(&out);
    assert!(text.contains("deduped repeat outputs:      1 "));
    assert!(text.contains("  Bash                 2 outputs  "));
    assert!(text.contains("  Grep                 1 outputs  "));
    assert!(
        text.contains("  Glob                 1 outputs  "),
        "{text}"
    );
}

/// The replay report for a session of these Bash results in turn.
fn replay_results(results: &[serde_json::Value]) -> String {
    use serde_json::json;
    let dir = tmp();
    let mut entries = Vec::new();
    for (id, content) in results.iter().enumerate() {
        entries.push(json!({"message": {"role": "assistant", "content": [
            {"type": "tool_use", "id": id, "name": "Bash", "input": {}}]}}));
        entries.push(json!({"message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": id, "content": content}]}}));
    }
    write(&dir.path().join("session.jsonl"), &jsonl(&entries));
    let out = replay(&[], &["claude", &dir.path().display().to_string()]);
    ok(&out).to_string()
}

#[test]
fn a_large_or_structured_result_ends_a_repeat() {
    use serde_json::json;
    let short = json!(output(35));
    let blocks = json!([{"type": "text", "text": output(36)}]);
    let same_blocks = json!([{"type": "text", "text": output(35)}]);
    for (between, repeats) in [
        (short.clone(), 2),
        (json!(output(500)), 0),
        (blocks, 0),
        (same_blocks, 1),
    ] {
        let text = replay_results(&[short.clone(), between, short.clone()]);
        assert!(
            text.contains(&format!("deduped repeat outputs:      {repeats} ")),
            "{text}"
        );
    }
}

#[test]
fn an_output_at_the_size_limit_can_repeat_and_a_longer_one_cannot() {
    for (size, repeats) in [(8000, 1), (8001, 0)] {
        let same = serde_json::json!("x".repeat(size));
        let text = replay_results(&[same.clone(), same]);
        assert!(
            text.contains(&format!("deduped repeat outputs:      {repeats} ")),
            "{size}: {text}"
        );
    }
}

#[test]
fn an_output_that_reaches_the_error_limit_counts_as_salvaged() {
    for errors in [11, 12, 20] {
        let lines: Vec<String> = (0..500)
            .map(|i| {
                let kind = if (100..100 + errors).contains(&i) {
                    "error"
                } else {
                    "step"
                };
                format!("{kind} {i} of the build output")
            })
            .collect();
        let text = replay_results(&[lines.join("\n").into()]);
        assert!(
            text.contains("salvaged from the cut: 1\n"),
            "{errors}: {text}"
        );
    }
}

/// A Pi session of every persisted content shape, under `<home>/agent/sessions`.
fn pi_home(home: &Path, tool_text: &str) {
    use serde_json::json;
    let message = |m: serde_json::Value| json!({"type": "message", "message": m});
    write(
        &home.join("agent").join("sessions").join("session.jsonl"),
        &jsonl(&[
            json!({"type": "custom_message", "content": "abc"}),
            json!({"type": "custom_message", "content": {"ignored": true}}),
            json!({"type": "custom_message", "content": [
                {"type": "text", "text": "four"}, {"type": "text"}, null,
                {"type": "image", "data": "ignored"}]}),
            json!({"type": "compaction", "summary": "sum"}),
            json!({"type": "branch_summary", "summary": 123}),
            message(json!({"role": "user", "content": "hello"})),
            message(json!({"role": "user", "content": {"ignored": true}})),
            message(json!({"role": "assistant", "content": [
                {"type": "text", "text": "xy"}, {"type": "text"}, {"type": "image", "data": "ignored"}]})),
            message(json!({"role": "toolResult", "toolName": "bash",
                "content": [{"type": "text", "text": tool_text}]})),
        ]),
    );
}

#[test]
fn pi_replay_counts_every_persisted_content_shape() {
    let home = tmp();
    let tool_text = output(500);
    pi_home(home.path(), &tool_text);
    let agent = home.path().join("agent").display().to_string();
    let out = replay(&[("PI_CODING_AGENT_DIR", &agent)], &["pi"]);
    let text = ok(&out);
    let sessions = home.path().join("agent").join("sessions");
    assert!(text.contains(&format!("transcript root: {}", sessions.display())));
    assert!(text.contains("tool_results scanned:        1 "));
    assert!(text.contains("baseline: persisted Pi output"));
    let saved: usize = text
        .lines()
        .find_map(|l| l.strip_prefix("saved:"))
        .and_then(|l| l.split_whitespace().next())
        .and_then(|n| n.replace(',', "").parse().ok())
        .expect("saved line");
    assert!(saved > 0);
    let ancillary = 3 + 4 + 3 + 3 + 5 + 2;
    #[allow(clippy::cast_precision_loss)]
    let percent = format!(
        "{:.1}",
        100.0 * saved as f64 / (tool_text.len() + ancillary) as f64
    );
    assert!(
        text.contains(&format!("{percent}% of all session content")),
        "{text}"
    );
}

#[test]
fn default_roots_follow_the_harness_environment() {
    let home = tmp();
    let h = home.path().display().to_string();
    let root_of = |env: &[(&str, &str)], args: &[&str]| {
        let out = replay(env, args);
        let text = ok(&out);
        text.lines()
            .find_map(|l| l.strip_prefix("transcript root: "))
            .expect("root line")
            .to_string()
    };
    let direct = home.path().join("direct").display().to_string();
    assert_eq!(
        root_of(&[("PI_CODING_AGENT_SESSION_DIR", &direct)], &["pi"]),
        direct
    );
    let pi = home.path().join(".pi").join("agent").join("sessions");
    let both = [("HOME", h.as_str()), ("USERPROFILE", h.as_str())];
    assert_eq!(root_of(&both, &["pi"]), pi.display().to_string());
    let projects = home
        .path()
        .join("cfg")
        .join("projects")
        .display()
        .to_string();
    let cfg = home.path().join("cfg").display().to_string();
    assert_eq!(root_of(&[("CLAUDE_CONFIG_DIR", &cfg)], &[]), projects);
    let claude = home.path().join(".claude").join("projects");
    assert_eq!(root_of(&both, &["claude"]), claude.display().to_string());
}

#[test]
fn rare_shapes_are_counted_and_big_ones_left_alone_are_summed() {
    use serde_json::json;
    let dir = tmp();
    let used = |id: &str, name: Option<&str>| {
        json!({"message": {"role": "assistant", "content": [
            {"type": "tool_use", "id": id, "name": name, "input": {"command": 7}}]}})
    };
    let result = |id: &str, content: serde_json::Value| {
        json!({"message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": id, "content": content}]}})
    };
    write(
        &dir.path().join("session.jsonl"),
        &jsonl(&[
            used("unnamed", None),
            result("unnamed", json!(12345)),
            used("r1", Some("Read")),
            result("r1", json!("small")),
            result("r1", json!(output(150))),
            result("r1", json!(output(150))),
            json!({"message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "r1", "is_error": true,
                 "content": output(150)}]}}),
        ]),
    );
    let out = replay(
        &[("USER", "someone")],
        &["claude", &dir.path().display().to_string()],
    );
    let text = ok(&out);
    assert!(
        text.contains("tool_results scanned:        5  (40,177 chars)"),
        "{text}"
    );
    let left: Vec<&str> = text
        .lines()
        .skip_while(|l| !l.starts_with("big outputs"))
        .collect();
    assert_eq!(left.len(), 2, "{text}");
    assert!(left[1].starts_with("  Read "), "{text}");
}

#[test]
fn the_home_is_the_platforms_own_variable() {
    let a = tmp();
    let b = tmp();
    let (home, profile) = (
        a.path().display().to_string(),
        b.path().display().to_string(),
    );
    let out = replay(&[("HOME", &home), ("USERPROFILE", &profile)], &[]);
    let want = if cfg!(windows) { &b } else { &a };
    let want = want.path().join(".claude").join("projects");
    assert!(ok(&out).contains(&format!("transcript root: {}", want.display())));
}
