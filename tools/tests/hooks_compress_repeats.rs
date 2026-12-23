// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Which results the `compress-output` hook reports as repeats, and what ends one.

use puritanical_core::compress::duplicate_marker;
use puritanical_tools::hooks::compress::{OpenCodeInput, compress_for_opencode, process_payload};
use puritanical_tools::hooks::config::Env;
use serde_json::json;

fn env_in(dir: &str) -> Env {
    ["CLAUDE_CONFIG_DIR", "COPILOT_HOME"]
        .into_iter()
        .map(|k| (k.to_string(), dir.to_string()))
        .collect()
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
    let long = (0..300)
        .map(|i| format!("line {i} {}", "x".repeat(80)))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(run(&short, "c1"), None);
    assert!(run(&short, "c2").unwrap().contains("byte-identical"));
    for call_id in ["c3", "c4"] {
        let cut = run(&long, call_id).unwrap();
        assert!(cut.contains("Full output: "), "{cut}");
    }
    assert_eq!(run(&short, "c5"), None);
}

#[test]
fn only_complete_plain_results_in_one_context_can_repeat() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().to_str().unwrap();
    let env = env_in(dir);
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
        // Too short to be compared, so it does not end the repeat either.
        ("tool_response", json!({"stdout": "short", "stderr": ""})),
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
    let env = env_in(dir);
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
    let mut shortest = claude.clone();
    shortest["tool_response"] = json!({"stdout": "o".repeat(2048), "stderr": ""});
    let mut other_copilot = copilot.clone();
    other_copilot["toolResult"]["textResultForLlm"] = large;
    for (plain, mut between) in [
        (&claude, other),
        (&claude, partial),
        (&claude, shortest),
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
fn a_repeat_marker_replaces_only_a_longer_result() {
    // The marker cuts the lines it quotes, so only a very long tool name can make it longer.
    let text = "x".repeat(2048);
    let units: Vec<u16> = text.encode_utf16().collect();
    let equal = units.len() - duplicate_marker(&[], &units, false).len();
    for (name_len, repeats) in [(equal, false), (equal - 1, true)] {
        let root = tempfile::tempdir().unwrap();
        let name = "t".repeat(name_len);
        let mut env = env_in(root.path().to_str().unwrap());
        env.insert("PURITANICAL_COMPRESS_TOOLS".to_string(), name.clone());
        for payload in [
            json!({"tool_name":name, "session_id":"s", "tool_response":text}),
            json!({"toolName":name, "sessionId":"c", "toolResult":{"textResultForLlm":text}}),
        ] {
            assert_eq!(process_payload(&payload, Some("on"), &env), None);
            let again = process_payload(&payload, Some("on"), &env);
            assert_eq!(again.is_some(), repeats, "{payload}");
        }
    }
}
