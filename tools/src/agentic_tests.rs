use super::*;
use crate::bench::tests::{ctx, streamed, unavailable_tool};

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
    let path = unavailable_tool(d, "rtk");
    assert!(go(&[("ARMS", "rtk"), ("PATH", &path)]).starts_with("rtk arms need rtk on PATH"));
    assert!(go(&[("RAW_DIR", &d.join("pony.md/x").to_string_lossy())]).contains("pony.md"));
    std::fs::remove_file(d.join(".claude-plugin/plugin.json")).unwrap();
    assert!(go(&[]).ends_with("plugin.json: not readable JSON\n"));
    std::fs::remove_dir_all(d.join("benchmarks")).unwrap();
    crate::write(&d.join(".claude-plugin/plugin.json"), "{}").unwrap();
    assert!(go(&[]).contains("fixtures"));
    assert!(go(&[("HOME", "/none")]).starts_with("cannot copy"));
}

#[test]
fn the_ponytail_skill_is_found_in_the_plugin_cache() {
    let dir = repo();
    let d = dir.path();
    let home = d.to_string_lossy().into_owned();
    let cache = d.join(".claude/plugins/cache/ponytail/ponytail");
    std::fs::create_dir_all(cache.join("0.9")).unwrap();
    // Joined part by part, as the runner joins it.
    let skill = cache
        .join("1.0")
        .join("skills")
        .join("ponytail")
        .join("SKILL.md");
    crate::write(&skill, "---\nname: p\n---\nPony\n").unwrap();
    let env = [
        ("HOME", home.as_str()),
        ("ARMS", "ponytail"),
        ("FIXTURES", "nope"),
    ];
    let out = streamed(run, &ctx(d, &env), &[]);
    assert_eq!(
        (out.stdout, out.stderr),
        (
            format!("ponytail skill: {}\n", skill.display()),
            "unknown fixture in FIXTURES=nope\n".into()
        )
    );
}

#[test]
fn a_ponytail_prompt_that_cannot_be_saved_says_where() {
    let dir = repo();
    let d = dir.path();
    let pony = d.join("pony.md");
    let iso = pony.join("iso");
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let con = Console::new(&mut out, &mut err);
    let c = ctx(d, &[("PONYTAIL_SKILL", &pony.to_string_lossy())]);
    let e = ponytail(&c, &iso, &con).unwrap_err();
    let want = format!("{}: ", iso.join("ponytail.txt").display());
    assert!(e.starts_with(&want), "{e}");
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
[ -n "$STUB_DROP" ] && rm "$CLAUDE_CONFIG_DIR/.credentials.json"
[ -n "$STUB_TMP" ] && { rm -rf "$TMPDIR"; : > "$TMPDIR"; }
[ -n "$STUB_RAW" ] && { rm -rf "$RAW_DIR"; : > "$RAW_DIR"; }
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

    #[test]
    fn a_cell_that_cannot_start_or_be_saved_says_why() {
        // The first cell's agent takes the hook arm's credentials.
        let dir = repo();
        let d = dir.path();
        let env = [("ARMS", "vanilla,chisle-hook"), ("STUB_DROP", "1")];
        let out = agentic(d, &env, &["m", "1", "1"]);
        assert!(
            out.stdout.contains("  fx/vanilla/1 PASS\n"),
            "{}",
            out.stdout
        );
        assert!(
            out.stderr
                .starts_with("  fx/chisle-hook/1: No such file or directory"),
            "{}",
            out.stderr
        );
        assert!(!d.join("raw/fx__chisle-hook__1.json").exists());
        // The first cell's agent leaves no temporary directory for the second.
        let dir = repo();
        let d = dir.path();
        let tmp = d.join("tmp");
        fs::create_dir(&tmp).unwrap();
        let tmp = tmp.to_string_lossy();
        let env = [("ARMS", "vanilla"), ("STUB_TMP", "1"), ("TMPDIR", &*tmp)];
        let out = agentic(d, &env, &["m", "2", "1"]);
        assert_eq!(out.stderr.lines().count(), 1, "{}", out.stderr);
        assert!(
            out.stderr.starts_with("  fx/vanilla/2: ") && out.stderr.contains("Not a directory"),
            "{}",
            out.stderr
        );
        // The agent replaces the results directory with a file.
        let dir = repo();
        let d = dir.path();
        let out = agentic(
            d,
            &[("ARMS", "vanilla"), ("STUB_RAW", "1")],
            &["m", "1", "1"],
        );
        let raw = d.join("raw").join("fx__vanilla__1.json");
        assert!(
            out.stderr.starts_with(&format!("{}: ", raw.display())),
            "{}",
            out.stderr
        );
        assert!(
            out.stdout.contains("  fx/vanilla/1 PASS\n"),
            "{}",
            out.stdout
        );
    }
}
