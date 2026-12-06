use super::*;
use crate::bench::tests::{ctx, streamed};

#[test]
fn summaries_and_blocks_follow_the_old_records() {
    assert_eq!(
        summarize(&json!({ "command": "npm test", "path": "x" })),
        "npm test"
    );
    assert_eq!(summarize(&json!({ "pattern": "fn main" })), "fn main");
    assert_eq!(
        summarize(&json!({ "file_path": "/a/b.js", "offset": 10 })),
        "b.js [10+]"
    );
    assert_eq!(
        summarize(&json!({ "file_path": "/a/b.js", "limit": 5 })),
        "b.js [1+5]"
    );
    assert_eq!(
        summarize(&json!({ "file_path": "/", "path": "src" })),
        "src"
    );
    assert_eq!(
        summarize(&json!({ "command": "x".repeat(150) })),
        "x".repeat(100)
    );
    let mut calls = Vec::new();
    record_block(
        &mut calls,
        &json!({ "type": "tool_use", "name": "Read", "input": { "file_path": "a.js" } }),
    );
    record_block(
        &mut calls,
        &json!({ "type": "tool_result", "content": [{ "text": "ab" }, { "x": 1 }], "is_error": true }),
    );
    record_block(
        &mut calls,
        &json!({ "type": "tool_result", "content": "ignored" }),
    );
    record_block(&mut calls, &json!({ "type": "tool_use" }));
    record_block(&mut calls, &json!({ "type": "tool_result", "content": 5 }));
    assert_eq!(
        Value::Array(calls.into_iter().map(Value::Object).collect()),
        json!([{ "tool": "Read", "input": "a.js", "chars": 2, "error": true }, { "input": "", "chars": 0 }])
    );
}

#[test]
fn a_run_record_holds_totals_calls_and_prompts() {
    let norm = |v: &Value| serde_json::from_str::<Value>(&stringify(v, 0)).unwrap();
    let stream = [
        json!({ "type": "assistant", "message": { "id": "a", "usage": { "input_tokens": 1, "cache_read_input_tokens": 2 }, "content": [] } }),
        json!({ "type": "assistant", "message": { "id": "b", "usage": { "input_tokens": 5 } } }),
        json!({ "type": "assistant", "message": { "id": "a", "usage": { "input_tokens": 4 } } }),
        json!({ "type": "assistant", "message": { "id": {}, "usage": { "input_tokens": 1 } } }),
        json!({ "type": "assistant", "message": { "id": {}, "usage": { "input_tokens": 1 } } }),
        json!({ "type": "result", "result": " done ", "usage": { "output_tokens": 7, "input_tokens": 3 }, "total_cost_usd": 0.5, "num_turns": 2 }),
    ]
    .map(|v| v.to_string())
    .join("\n");
    let mut rec = Map::new();
    record_run(&mut rec, &format!("{stream}\nnot json"));
    assert_eq!(
        norm(&Value::Object(rec.clone())),
        json!({ "out_tokens": 7, "input_tokens": 3, "cost_usd": 0.5, "turns": 2, "answer": "done", "tool_calls": [], "request_prompts": [4, 5, 1, 1] })
    );
    assert!(!limit_hit(&rec));
    let mut rec = Map::new();
    record_run(&mut rec, r#"{"type":"result","usage":{}}"#);
    assert_eq!(
        norm(&Value::Object(rec.clone())),
        json!({ "input_tokens": 0, "cost_usd": 0, "turns": 0, "answer": "", "tool_calls": [], "request_prompts": [] })
    );
    assert!(limit_hit(&rec));
    let mut rec = Map::new();
    record_run(&mut rec, "");
    assert_eq!(rec["out_tokens"], json!(0));
}

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    crate::write(&d.join(".claude/.credentials.json"), "{}").unwrap();
    crate::write(
        &d.join("skills/puritanical/SKILL.md"),
        "---\nname: x\n---\nRules\n",
    )
    .unwrap();
    crate::write(&d.join("pony.md"), "---\nname: p\n---\nPony\n").unwrap();
    let hooks = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"node ${CLAUDE_PLUGIN_ROOT}/hooks/run.js"}]}],"PostToolUse":[]}}"#;
    crate::write(&d.join(".claude-plugin/plugin.json"), hooks).unwrap();
    let fx = d.join("benchmarks/agentic/fixtures/fx");
    crate::write(&fx.join("task.txt"), "Fix the bug.\n").unwrap();
    crate::write(
        &fx.join("test.js"),
        "if (require('./src/a.js') !== 2) { console.log('want 2'); process.exit(1); }\n",
    )
    .unwrap();
    crate::write(&fx.join("repo/src/a.js"), "module.exports = 1;\n\n").unwrap();
    crate::write(
        &fx.join("repo/package.json"),
        r#"{"dependencies":{"a":"1"},"devDependencies":{"b":"1","a":"2"}}"#,
    )
    .unwrap();
    crate::write(&fx.join("repo/node_modules/x.js"), "").unwrap();
    crate::write(&d.join("benchmarks/agentic/fixtures/notes/readme.txt"), "").unwrap();
    dir
}

#[test]
fn setup_failures_stop_the_run() {
    let dir = repo();
    let d = dir.path();
    let home = d.to_string_lossy().into_owned();
    let go = |env: &[(&str, &str)]| {
        let mut all = vec![("HOME", home.as_str())];
        all.extend_from_slice(env);
        streamed(run, &ctx(d, &all), &[]).stderr
    };
    assert!(
        go(&[("ARMS", "vanilla, nope")])
            .starts_with("unknown arm(s): nope; known: vanilla, chisle,")
    );
    assert_eq!(
        go(&[("ARMS", "ponytail")]),
        "ponytail SKILL.md not found; set PONYTAIL_SKILL\n"
    );
    assert_eq!(
        go(&[("FIXTURES", "fx,nope")]),
        "unknown fixture in FIXTURES=fx,nope\n"
    );
    assert!(go(&[("CHISLE_SKILL", "/none")]).starts_with("/none: "));
    assert!(go(&[("ARMS", "rtk"), ("PATH", "/none")]).starts_with("rtk arms need rtk on PATH"));
    assert!(go(&[("RAW_DIR", &d.join("pony.md/x").to_string_lossy())]).contains("pony.md"));
    std::fs::remove_file(d.join(".claude-plugin/plugin.json")).unwrap();
    assert!(go(&[]).ends_with("plugin.json: not readable JSON\n"));
    std::fs::remove_dir_all(d.join("benchmarks")).unwrap();
    crate::write(&d.join(".claude-plugin/plugin.json"), "{}").unwrap();
    assert!(go(&[]).contains("fixtures"));
    assert!(go(&[("HOME", "/none")]).starts_with("cannot copy"));
}

#[cfg(unix)]
mod runs {
    use super::*;
    use crate::bench::tests::{path_with, stub};
    use std::fs;

    /// Fixes the bug, adds a file, records its arguments and streams a transcript.
    const AGENT: &str = r#"echo "$*" > "$HOME/args"
case "$*" in *limit*) printf '{"type":"result","result":"usage limit","usage":{"output_tokens":1}}\n'; exit 0;; esac
[ -n "$STUB_FAIL" ] && { echo broken >&2; exit 1; }
printf 'module.exports = 2;\n' > src/a.js; printf 'x\n' > src/new.js
[ -f "$CLAUDE_CONFIG_DIR/.puritanical-active" ] && printf '{"savedChars":9,"events":2}' > "$CLAUDE_CONFIG_DIR/.puritanical-compress-stats.json"
printf '%s\n' '{"type":"assistant","message":{"id":"m1","usage":{"input_tokens":10},"content":[{"type":"tool_use","name":"Bash","input":{"command":"npm test"}}]}}' '{"type":"user","message":{"content":[{"type":"tool_result","content":"ok"}]}}' '{"type":"result","result":"Fixed.","usage":{"output_tokens":3,"input_tokens":10},"total_cost_usd":0.01,"num_turns":2}'"#;

    fn agentic(d: &Path, env: &[(&str, &str)], args: &[&str]) -> crate::Out {
        stub(&d.join("bin"), "claude", AGENT);
        stub(&d.join("bin"), "rtk", "echo rtk 9.9");
        let (home, path, raw, pony) = (
            d.to_string_lossy(),
            path_with(&d.join("bin")),
            d.join("raw"),
            d.join("pony.md"),
        );
        let (raw, pony) = (raw.to_string_lossy(), pony.to_string_lossy());
        let mut all = vec![
            ("HOME", &*home),
            ("PATH", &*path),
            ("RAW_DIR", &*raw),
            ("PONYTAIL_SKILL", &*pony),
        ];
        all.extend_from_slice(env);
        streamed(run, &ctx(d, &all), args)
    }

    #[test]
    fn each_arm_runs_the_agent_then_the_hidden_test() {
        let dir = repo();
        let d = dir.path();
        let arms = "vanilla,chisle,chisle-hook,chisle-trim,ponytail,rtk,rtk-chisle-hook";
        let out = agentic(d, &[("ARMS", arms), ("FIXTURES", "fx")], &["m", "1", "3"]);
        assert_eq!(out.code, 0, "{}", out.stderr);
        assert!(out.stdout.starts_with(&format!("ponytail skill: {}\nrtk: rtk 9.9\nmodel m | seeds 1 | parallel 3 | 7 of 7 cells to run\n", d.join("pony.md").display())));
        assert_eq!(out.stdout.matches(" PASS\n").count(), 7, "{}", out.stdout);
        let rec: Value = serde_json::from_str(
            &fs::read_to_string(d.join("raw/fx__chisle-hook__1.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(rec["compressed_chars"], json!(9));
        assert_eq!(rec["files_created"], json!(["src/new.js"]));
        assert_eq!(rec["files_touched"], json!(["src/a.js"]));
        assert_eq!(
            (
                rec["loc_before"].clone(),
                rec["loc_after"].clone(),
                rec["loc_delta"].clone()
            ),
            (json!(2), json!(3), json!(1))
        );
        assert_eq!(rec["deps_added"], json!(["a", "b"]));
        assert_eq!(
            rec["tool_calls"],
            json!([{ "tool": "Bash", "input": "npm test", "chars": 2 }])
        );
        let text = fs::read_to_string(d.join("raw/fx__vanilla__1.json")).unwrap();
        assert!(text.starts_with("{\n \"fixture\": \"fx\",\n \"arm\": \"vanilla\",\n \"seed\": 1,\n \"out_tokens\": 3,"), "{text}");
        assert!(!text.contains("compressed_chars"));
        let again = agentic(d, &[("ARMS", arms)], &[]);
        assert!(
            again
                .stdout
                .contains("| seeds 3 | parallel 5 | 14 of 21 cells to run"),
            "{}",
            again.stdout
        );
    }

    #[test]
    fn errors_failures_and_limits() {
        let dir = repo();
        let d = dir.path();
        let out = agentic(
            d,
            &[("STUB_FAIL", "1"), ("ARMS", "vanilla")],
            &["m", "1", "1"],
        );
        assert!(
            out.stdout.contains("  fx/vanilla/1 ERROR\n"),
            "{}",
            out.stdout
        );
        let rec: Value =
            serde_json::from_str(&fs::read_to_string(d.join("raw/fx__vanilla__1.json")).unwrap())
                .unwrap();
        assert!(
            rec["error"]
                .as_str()
                .unwrap()
                .starts_with("Command failed: claude -p Fix the bug. --model m")
        );
        fs::write(d.join("benchmarks/agentic/fixtures/fx/task.txt"), "limit").unwrap();
        let out = agentic(d, &[("ARMS", "chisle")], &["m", "1", "1"]);
        assert!(
            out.stdout
                .contains("  fx/chisle/1 LIMITED — not recorded\n\nSTOPPED: usage limit reached."),
            "{}",
            out.stdout
        );
        fs::write(d.join("benchmarks/agentic/fixtures/fx/task.txt"), "Fix it.").unwrap();
        fs::write(
            d.join("benchmarks/agentic/fixtures/fx/test.js"),
            "process.exit(1)",
        )
        .unwrap();
        let out = agentic(d, &[("ARMS", "chisle")], &["m", "1", "1"]);
        assert!(
            out.stdout.contains("  fx/chisle/1 FAIL\n"),
            "{}",
            out.stdout
        );
        fs::remove_dir_all(d.join("benchmarks/agentic/fixtures/fx/repo")).unwrap();
        let out = agentic(d, &[("ARMS", "chisle-trim")], &["m", "1", "1"]);
        assert!(out.stderr.contains("fx/chisle-trim/1: "), "{}", out.stderr);
    }
}
