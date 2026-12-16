use super::*;
use crate::bench::tests::{ctx, unavailable_tool};
use std::fs;

#[test]
fn cell_names_match_the_old_pattern() {
    assert_eq!(
        cell_name("math__a__b__vanilla__12.json"),
        Some(("math", "a__b", "vanilla", "12"))
    );
    assert_eq!(
        cell_name("code__x__chisle__1.json"),
        Some(("code", "x", "chisle", "1"))
    );
    for bad in [
        "math__vanilla__1.json",
        "math__a__rtk__1.json",
        "math__a__vanilla__x.json",
        "math__a__vanilla__.json",
        "other__a__vanilla__1.json",
        "math__a\n__vanilla__1.json",
        "x.txt",
    ] {
        assert_eq!(cell_name(bad), None, "{bad}");
    }
}

/// A repository with one math and one code item, a raw dir and a stub
/// bubblewrap that answers per `STUB_CELL`.
fn repo(cells: &[(&str, Value)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let q = dir.path().join("benchmarks/quality");
    fs::create_dir_all(q.join("raw")).unwrap();
    fs::write(
        q.join("math.json"),
        r#"[{"id":"m","answer":"6","tier":"base"},{"id":"h","answer":"2","tier":"hard"}]"#,
    )
    .unwrap();
    fs::write(
        q.join("code.json"),
        r#"[{"id":"inc","fn":"inc","cases":[[[1],2]]}]"#,
    )
    .unwrap();
    for (name, v) in cells {
        fs::write(q.join("raw").join(name), v.to_string()).unwrap();
    }
    dir
}

fn answer(text: &str, tokens: u64) -> Value {
    json!({ "result": text, "usage": { "output_tokens": tokens } })
}

fn grade_in(dir: &Path, json: bool, bwrap: Option<PathBuf>, env: &[(&str, &str)]) -> Out {
    let raw = dir.join("benchmarks/quality/raw");
    let mut env = env.to_vec();
    let raw = raw.to_string_lossy().into_owned();
    env.push(("RAW_DIR", &raw));
    grade(&ctx(dir, &env), json, bwrap)
}

#[test]
fn math_runs_print_every_table() {
    let dir = repo(&[
        ("math__m__vanilla__1.json", answer("ANSWER: 6", 10)),
        ("math__m__chisle__1.json", answer("ANSWER: 5", 4)),
        ("math__h__vanilla__1.json", answer("ANSWER: 2", 3)),
        ("math__h__chisle__1.json", answer("ANSWER: 2", 3)),
        ("math__m__vanilla__2.json", answer("ANSWER: 6", 1)),
        ("math__m__chisle__3.json", json!({ "is_error": true })),
        ("math__m__chisle__4.json", json!(null)),
        ("math__zz__chisle__1.json", answer("x", 1)),
        ("math__m__chisle__5.json", json!("not json")),
        ("notes.txt", json!(1)),
    ]);
    fs::write(
        dir.path()
            .join("benchmarks/quality/raw/math__m__vanilla__9.json"),
        "{",
    )
    .unwrap();
    let out = grade_in(dir.path(), false, None, &[]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    let s = out.stdout;
    assert!(
        s.contains("_2 cell(s) excluded: no counterpart in the other arm._"),
        "{s}"
    );
    assert!(
        s.contains("| math base | vanilla | 1 | 1 | 100.0% | 100.0% | 10 | 9 |"),
        "{s}"
    );
    assert!(s.contains("| math hard | chisle | 1 | 1 |"), "{s}");
    assert!(s.contains("vanilla 2/2, 95% CI"), "{s}");
    assert!(s.contains("not separable from noise"), "{s}");
    assert!(s.contains("| math/m | 1/1 | 0/1 |"), "{s}");
    assert!(
        s.contains("| chisle | math | m | 1 | got 5 want 6  [raw: 5] |"),
        "{s}"
    );
    let out = grade_in(dir.path(), true, None, &[]);
    let v: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v["rows"].as_array().unwrap().len(), 4);
    assert_eq!(v["agg"]["all|chisle"]["pass"], json!(1));
}

#[test]
fn a_clear_difference_is_significant_and_every_failure_listed() {
    let cells: Vec<(String, Value)> = (1..=10)
        .flat_map(|seed| {
            [
                (
                    format!("math__m__vanilla__{seed}.json"),
                    answer("ANSWER: 5", 1),
                ),
                (
                    format!("math__m__chisle__{seed}.json"),
                    answer("ANSWER: 6", 1),
                ),
            ]
        })
        .collect();
    let cells: Vec<(&str, Value)> = cells.iter().map(|(n, v)| (n.as_str(), v.clone())).collect();
    let dir = repo(&cells);
    let s = grade_in(dir.path(), false, None, &[]).stdout;
    let fisher = s
        .lines()
        .find(|l| l.starts_with("Fisher exact, two-sided: p = "));
    assert!(fisher.is_some_and(|l| !l.contains("noise")), "{s}");
    assert!(
        s.contains("vanilla 0/10, 95% CI") && s.contains("chisle  10/10, 95% CI"),
        "{s}"
    );
    let failed = "| vanilla | math | m | ";
    assert_eq!(s.matches(failed).count(), 10, "{s}");
    assert!(!s.contains("| chisle | math |"), "{s}");
}

#[test]
fn identical_arms_say_so() {
    let dir = repo(&[
        (
            "math__m__vanilla__1.json",
            json!({ "result": "ANSWER: 6", "usage": {} }),
        ),
        ("math__m__chisle__1.json", json!({ "result": "ANSWER: 6" })),
    ]);
    let s = grade_in(dir.path(), false, None, &[]).stdout;
    assert!(
        s.contains("_None — every item scored identically in both arms._"),
        "{s}"
    );
    assert!(s.contains("_None._"), "{s}");
    assert!(
        s.contains("| math base | vanilla | 1 | 1 | 100.0% | 100.0% | NaN | 9 |"),
        "{s}"
    );
    let v: Value = serde_json::from_str(&grade_in(dir.path(), true, None, &[]).stdout).unwrap();
    assert_eq!(v["rows"][1].get("out"), None);
}

#[test]
fn no_cells_and_no_sandbox_stop_the_run() {
    let dir = repo(&[]);
    let out = grade_in(dir.path(), false, None, &[]);
    assert_eq!(
        (out.code, out.stderr.as_str()),
        (1, "no graded cells — run: puritanical-tools quality-run\n")
    );
    let out = grade(
        &ctx(dir.path(), &[("RAW_DIR", "/no/such/dir")]),
        false,
        None,
    );
    assert_eq!(out.code, 1);
    fs::write(dir.path().join("benchmarks/quality/math.json"), "{").unwrap();
    assert_eq!(grade_in(dir.path(), false, None, &[]).code, 2);
    let dir = repo(&[(
        "code__inc__vanilla__1.json",
        answer("```js\nconst inc = (n) => n + 1;\n```", 1),
    )]);
    let out = grade_in(dir.path(), false, None, &[]);
    assert_eq!(out.code, 2);
    assert!(
        out.stderr.contains("only under bubblewrap"),
        "{}",
        out.stderr
    );
    let out = grade_in(
        dir.path(),
        false,
        Some("/bin/true".into()),
        &[("PATH", &unavailable_tool(dir.path(), "node"))],
    );
    assert!(out.stderr.contains("put node on PATH"), "{}", out.stderr);
    assert_eq!(
        run(&ctx(dir.path(), &[("RAW_DIR", "/no/such/dir")]), false).code,
        1
    );
}

#[cfg(unix)]
mod sandbox {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A stub bubblewrap: ready unless `STUB_BROKEN`; for a cell, runs `STUB_CELL`.
    fn stub(dir: &Path) -> PathBuf {
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let bwrap = bin.join("bwrap");
        let script = "#!/bin/sh\nfor a; do last=$a; done\nif [ \"$last\" = \"process.stdout.write('ok')\" ]; then\n  if [ -n \"$STUB_BROKEN\" ]; then echo no namespaces >&2; exit 1; fi\n  printf ok; exit 0\nfi\ncat > \"$STUB_INPUT\"\neval \"$STUB_CELL\"\n";
        fs::write(&bwrap, script).unwrap();
        fs::set_permissions(&bwrap, fs::Permissions::from_mode(0o700)).unwrap();
        // Node names the binary it runs as, as a version manager's shim does.
        let node = bin.join("node");
        fs::write(&node, "#!/bin/sh\necho /opt/node/bin/node\n").unwrap();
        fs::set_permissions(&node, fs::Permissions::from_mode(0o700)).unwrap();
        bwrap
    }

    fn grade_with(cell: &str, extra: &[(&str, &str)], json: bool) -> (Out, String) {
        let code = answer("```js\nexport function inc(n) { return n + 1; }\n```", 1);
        let dir = repo(&[
            ("code__inc__vanilla__1.json", code.clone()),
            ("code__inc__chisle__1.json", code),
        ]);
        let bwrap = stub(dir.path());
        let input = dir.path().join("input.json");
        let bin = format!("{}:/usr/bin:/bin", dir.path().join("bin").display());
        let input_s = input.to_string_lossy().into_owned();
        let mut env = vec![
            ("PATH", bin.as_str()),
            ("STUB_CELL", cell),
            ("STUB_INPUT", input_s.as_str()),
        ];
        env.extend_from_slice(extra);
        let out = grade_in(dir.path(), json, Some(bwrap), &env);
        (out, fs::read_to_string(input).unwrap_or_default())
    }

    #[test]
    fn a_passing_answer_passes_and_gets_only_the_arguments() {
        let (out, input) = grade_with(r#"printf '{"got":["2"]}'"#, &[], false);
        assert_eq!(out.code, 0, "{}", out.stderr);
        assert!(
            out.stdout.contains("| code base | chisle | 1 | 1 | 100.0%"),
            "{}",
            out.stdout
        );
        assert_eq!(
            input,
            r#"{"fn":"inc","args":[[1]],"cleaned":"function inc(n) { return n + 1; }\n"}"#
        );
    }

    #[test]
    fn code_runs_under_the_binary_node_names() {
        let n = "/opt/node/bin/node";
        let cell = format!(
            r#"case " $* " in *" --ro-bind {n} {n} "*" {n} /bench/grade-cell.js ") printf '{{"got":["2"]}}';; esac"#
        );
        let (out, _) = grade_with(&cell, &[], false);
        assert!(
            out.stdout.contains("| code base | chisle | 1 | 1 | 100.0%"),
            "{}",
            out.stdout
        );
    }

    fn why(cell: &str) -> String {
        let (out, _) = grade_with(cell, &[], true);
        assert_eq!(out.code, 0, "{}", out.stderr);
        let v: Value = serde_json::from_str(&out.stdout).unwrap();
        v["rows"][0]["why"].as_str().unwrap().to_owned()
    }

    #[test]
    fn failures_say_why() {
        assert_eq!(
            why("echo partial; echo first >&2; echo last >&2"),
            "sandbox: last"
        );
        assert_eq!(why("kill -SEGV $$"), "sandbox: SIGSEGV");
        assert_eq!(
            why(r#"printf '{"why":"no function inc"}'"#),
            "no function inc"
        );
        assert!(why("exec sleep 30").ends_with("ETIMEDOUT"));
    }

    #[test]
    fn a_broken_sandbox_stops_the_run() {
        let (out, _) = grade_with("true", &[("STUB_BROKEN", "1")], false);
        assert_eq!(out.code, 2);
        assert_eq!(
            out.stderr,
            "bubblewrap could not start the grading sandbox: no namespaces\n"
        );
        let none = answer("no code", 1);
        let dir = repo(&[
            ("code__inc__vanilla__1.json", none.clone()),
            ("code__inc__chisle__1.json", none),
        ]);
        let out = grade_in(dir.path(), true, None, &[]);
        assert!(out.stdout.contains("no code block"), "{}", out.stdout);
    }

    #[test]
    fn a_sandbox_that_will_not_start_says_how() {
        let dir = repo(&[("code__inc__vanilla__1.json", answer("```js\nx\n```", 1))]);
        stub(dir.path());
        let bin = dir.path().join("bin").to_string_lossy().into_owned();
        let out = grade_in(
            dir.path(),
            false,
            Some("/no/such/bwrap".into()),
            &[("PATH", &bin)],
        );
        assert_eq!(
            out.stderr,
            "bubblewrap could not start the grading sandbox: spawnSync /no/such/bwrap ENOENT\n"
        );
    }
}
