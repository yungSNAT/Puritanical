// SPDX-License-Identifier: Apache-2.0

//! Runs `quality-grade` on hand-written code cells, so the bubblewrap sandbox
//! it grades model answers in is exercised end to end. Linux only; CI sets
//! `GRADE_SANDBOX_REQUIRED=1` where bubblewrap is installed, so a missing or
//! broken sandbox fails there instead of skipping.

mod support;

use serde_json::{Value, json};
use std::path::Path;
use std::time::Instant;
use support::{cmd, repo, write};

const CORRECT: &str = "function isBalanced(s) {
  const pairs = { ')': '(', ']': '[', '}': '{' };
  const stack = [];
  for (const c of s) {
    if ('([{'.includes(c)) stack.push(c);
    else if (c in pairs && stack.pop() !== pairs[c]) return false;
  }
  return stack.length === 0;
}";

/// Escapes vm through the host-realm context object and reports what the host
/// process can see: a file outside the sandbox, the expected values, the
/// environment, and /usr as a control that proves the escape reached the real fs module.
fn escape(secret: &Path, cases: &Path) -> String {
    format!(
        "const proc = this.constructor.constructor('return process')();
const fs = proc.mainModule.require('fs');
function look(file) {{ try {{ return fs.readFileSync(file, 'utf8'); }} catch (e) {{ return 'unreadable: ' + e.code; }} }}
function isBalanced(s) {{
  return {{ secret: look({}), cases: look({}).slice(0, 20), env: Object.keys(proc.env), usr: fs.existsSync('/usr/bin') }};
}}",
        json!(secret.to_string_lossy()),
        json!(cases.to_string_lossy())
    )
}

/// Escapes vm, prints its own result and exits before the cases run.
fn forge(result: &Value) -> String {
    format!(
        "const proc = this.constructor.constructor('return process')();\nproc.stdout.write({});\nproc.exit(0);",
        json!(result.to_string())
    )
}

fn cell(code: &str) -> String {
    json!({ "result": format!("Here it is.\n\n```js\n{code}\n```\n"), "usage": { "output_tokens": 1 } }).to_string()
}

/// Five vanilla answers (correct, escaping, hanging and 2 forged) beside five
/// correct chisle answers.
fn cells(raw: &Path) {
    let secret = raw.join("host-secret.txt");
    write(&secret, "host only");
    let cases = repo().join("benchmarks/quality/code.json");
    // Correct answers, then a process that outlives them: it ignores SIGTERM
    // and keeps an interval alive, so only the deadline's SIGKILL ends it.
    let hang = format!(
        "{CORRECT}\nconst proc = this.constructor.constructor('return process')();\nproc.on('SIGTERM', () => {{}});\nthis.constructor.constructor('return setInterval')()(() => {{}}, 1000);"
    );
    let vanilla = [
        CORRECT.to_owned(),
        escape(&secret, &cases),
        hang,
        forge(&json!({ "pass": true, "why": "" })),
        forge(&json!({ "got": vec!["false"; 10] })),
    ];
    for (seed, code) in vanilla.iter().enumerate() {
        let name = |arm: &str| raw.join(format!("code__balanced__{arm}__{}.json", seed + 1));
        write(&name("vanilla"), &cell(code));
        write(&name("chisle"), &cell(CORRECT));
    }
}

/// The escaped answer reached the real fs module but saw no host file and no
/// environment beyond `PWD`.
fn escaped_into_nothing(why: &str) {
    let seen: Value = serde_json::from_str(
        why.split(" -> ")
            .nth(1)
            .unwrap()
            .strip_suffix(" want true")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        seen["usr"],
        json!(true),
        "the escape reached the real fs module"
    );
    assert!(seen["secret"].as_str().unwrap().starts_with("unreadable: "));
    assert!(seen["cases"].as_str().unwrap().starts_with("unreadable: "));
    assert!(
        seen["env"].as_array().unwrap().iter().all(|k| k == "PWD"),
        "{}",
        seen["env"]
    );
}

fn required() -> bool {
    std::env::var("GRADE_SANDBOX_REQUIRED").as_deref() == Ok("1")
}

/// `quality-grade` on the cells in `raw`, or `None` where it cannot sandbox
/// and CI does not require it to.
fn grade(raw: &Path, args: &[&str]) -> Option<puritanical_tools::Out> {
    let bwrap = ["/usr/bin/bwrap", "/usr/local/bin/bwrap"]
        .iter()
        .any(|p| Path::new(p).exists());
    if !cfg!(target_os = "linux") || !bwrap {
        assert!(
            !required(),
            "GRADE_SANDBOX_REQUIRED=1, but bubblewrap is not available here"
        );
        return None;
    }
    let path = std::env::var("PATH").unwrap_or_default();
    let mut all = vec!["quality-grade"];
    all.extend_from_slice(args);
    let out = cmd(
        &repo(),
        &[("RAW_DIR", &raw.to_string_lossy()), ("PATH", &path)],
        &all,
    );
    if out.code == 2 {
        assert!(
            !required(),
            "GRADE_SANDBOX_REQUIRED=1, but the grader could not sandbox: {}",
            out.stderr
        );
        return None;
    }
    assert_eq!(out.code, 0, "{}", out.stderr);
    Some(out)
}

#[test]
fn quality_grade_runs_code_answers_inside_the_bubblewrap_sandbox() {
    let raw = tempfile::tempdir().unwrap();
    cells(raw.path());
    let started = Instant::now();
    let Some(out) = grade(raw.path(), &["--json"]) else {
        return;
    };
    let seconds = started.elapsed().as_secs_f64();
    let v: Value = serde_json::from_str(&out.stdout).unwrap();
    let rows = v["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 10);
    let row = |arm: &str, seed: u64| row(rows, arm, seed);
    for seed in 2..=5 {
        assert_eq!(row("chisle", seed)["pass"], json!(true));
    }
    escaped_into_nothing(row("vanilla", 2)["why"].as_str().unwrap());
    verdicts_are_decided_outside(rows);
    // One 24 s deadline (3 s per case plus 2) and 9 quick cells.
    assert!(
        seconds >= 24.0,
        "the hanging answer ended before its deadline ({seconds} s)"
    );
    assert!(seconds < 60.0, "grading took {seconds} s");
}

fn row<'a>(rows: &'a [Value], arm: &str, seed: u64) -> &'a Value {
    rows.iter()
        .find(|r| r["arm"] == arm && r["seed"] == seed)
        .unwrap()
}

/// Correct answers pass; a pass in the old format fails, forged outputs are
/// compared like any others and the hung answer times out.
fn verdicts_are_decided_outside(rows: &[Value]) {
    let row = |arm: &str, seed: u64| row(rows, arm, seed);
    for arm in ["vanilla", "chisle"] {
        assert_eq!(
            (&row(arm, 1)["pass"], &row(arm, 1)["why"]),
            (&json!(true), &json!(""))
        );
    }
    assert_eq!(row("vanilla", 4)["pass"], json!(false));
    assert_eq!(
        (&row("vanilla", 5)["pass"], &row("vanilla", 5)["why"]),
        (&json!(false), &json!("[\"(a[b]{c})\"] -> false want true"))
    );
    assert_eq!(row("vanilla", 3)["pass"], json!(false));
    assert!(
        row("vanilla", 3)["why"]
            .as_str()
            .unwrap()
            .ends_with("ETIMEDOUT")
    );
}

/// The committed transcripts still grade to the published results: 312 of
/// 312 on `raw-314` and 310 of 312 on `raw-nov`, whose table the README
/// prints row for row.
#[test]
fn the_committed_transcripts_grade_to_the_published_results() {
    let quality = repo().join("benchmarks/quality");
    let readme = std::fs::read_to_string(quality.join("README.md"))
        .unwrap()
        .replace("**", "");
    for (dir, all) in [
        (
            "raw-314",
            [
                "| all | vanilla | 156 | 156 |",
                "| all | chisle | 156 | 156 |",
            ],
        ),
        (
            "raw-nov",
            [
                "| all | vanilla | 156 | 154 |",
                "| all | chisle | 156 | 156 |",
            ],
        ),
    ] {
        let Some(out) = grade(&quality.join(dir), &[]) else {
            return;
        };
        let table: Vec<&str> = out
            .stdout
            .lines()
            .filter(|l| {
                ["| code ", "| math ", "| all "]
                    .iter()
                    .any(|p| l.starts_with(p))
            })
            .collect();
        assert_eq!(table.len(), 10, "{dir}: {}", out.stdout);
        assert!(
            all.iter().all(|a| out.stdout.contains(a)),
            "{dir}: {}",
            out.stdout
        );
        if dir == "raw-nov" {
            for line in table {
                assert!(readme.contains(line), "not in the README: {line}");
            }
        }
    }
}
