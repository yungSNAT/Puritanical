// SPDX-License-Identifier: Apache-2.0

//! `evals`: the committed results match a fresh run, every row's reading is
//! right, and a broken task set or stale results fail.

mod support;

use std::fs;
use support::{cmd, ok, repo, write};
use tempfile::TempDir;

#[test]
fn committed_results_match_a_fresh_run() {
    let out = cmd(&repo(), &[], &["evals", "--check"]);
    assert_eq!(ok(&out), "evals/results.md in sync.\n");
}

/// A scratch clone whose task set is `tasks`, with `files` under `tasks/`.
fn scratch(tasks: &str, files: &[(&str, &str)]) -> TempDir {
    let tmp = tempfile::tempdir().expect("temp dir");
    write(
        &tmp.path().join("package.json"),
        r#"{"name":"puritanical"}"#,
    );
    write(&tmp.path().join("evals/tasks.tsv"), tasks);
    for (name, text) in files {
        write(&tmp.path().join("evals/tasks").join(name), text);
    }
    tmp
}

#[test]
fn each_row_reads_as_a_win_tie_or_loss() {
    let big = (0..1000)
        .map(|i| format!("test row_{i} ... ok\n"))
        .collect::<Vec<_>>()
        .concat();
    let tmp = scratch(
        "# comment\n\nbig.txt\tBash\tcat big.txt\tread a big output\ttest   row_0 ... ok\n\
         big.txt\tBash\tcat big.txt\tread its middle\ttest row_0 ... ok\ttest row_500 ... ok\n\
         small.txt\tBash\tcat small.txt\tread a small output\n\
         small.txt\tcompress\t-\tread a small file\n",
        &[("big.txt", &big), ("small.txt", "hello\n")],
    );
    let run = cmd(tmp.path(), &[], &["evals"]);
    let out = ok(&run);
    assert!(out.starts_with("wrote evals/results.md\n"), "{out}");
    assert!(out.contains("\n| small.txt | "), "{out}");
    let results = fs::read_to_string(tmp.path().join("evals/results.md")).expect("results");
    let rows: Vec<&str> = results.lines().filter(|l| l.starts_with("| ")).collect();
    let row = |n: usize, tail: &str| assert!(rows[n].ends_with(tail), "{}", rows[n]);
    assert!(rows[1].starts_with(
        "| read a big output ([big.txt](tasks/big.txt)) | output hook on `cat big.txt` | 19,890 | "
    ));
    row(1, " | 1 of 1 | win |");
    // Smaller, but the middle is gone.
    row(2, " | 1 of 2 | loss |");
    assert_eq!(
        rows[3],
        "| read a small output ([small.txt](tasks/small.txt)) | output hook on `cat small.txt` | 6 | 6 | 0.0% | 0 | 0 of 0 | tie |"
    );
    assert!(rows[4].contains("| MCP `compress` | 6 | "), "{}", rows[4]);
    assert!(rows[4].contains("% | -"), "{}", rows[4]);
    row(4, " | 0 of 0 | loss |");
    row(5, " | 2 of 3 | 1 won, 1 tied, 2 lost |");
    ok(&cmd(tmp.path(), &[], &["evals", "--check"]));

    write(&tmp.path().join("evals/results.md"), "edited\n");
    let stale = cmd(tmp.path(), &[], &["evals", "--check"]);
    assert_eq!(stale.code, 1);
    assert!(
        stale
            .stderr
            .starts_with("evals/results.md is stale. Run: cargo run"),
        "{}",
        stale.stderr
    );
}

#[test]
fn a_broken_task_set_names_its_fault() {
    let fails = |tasks: Option<&str>, files: &[(&str, &str)]| {
        let tmp = scratch(tasks.unwrap_or_default(), files);
        if tasks.is_none() {
            fs::remove_file(tmp.path().join("evals/tasks.tsv")).expect("remove");
        }
        let out = cmd(tmp.path(), &[], &["evals"]);
        assert_eq!(out.code, 1, "{tasks:?}");
        assert!(!tmp.path().join("evals/results.md").exists());
        out.stderr
    };
    let f = [("a.txt", "a\n")];
    assert!(fails(None, &f).starts_with("evals/tasks.tsv: "));
    assert_eq!(
        fails(Some("#\na.txt\tBash\tcat a.txt\n"), &f),
        "evals/tasks.tsv line 2: fewer than 4 tab-separated fields\n"
    );
    assert_eq!(
        fails(Some("a.txt\tBash\tcat\tx\ta\tzzz\n"), &f),
        "evals/tasks/a.txt: the plain read lacks `zzz`\n"
    );
    assert!(fails(Some("a.txt\tBash\tcat\tx\n"), &[]).starts_with("evals/tasks: "));
    assert!(fails(Some("gone.txt\tBash\tcat\tx\n"), &f).starts_with("evals/tasks/gone.txt: "));
    assert_eq!(
        fails(Some("a.txt\tnope\t-\tx\n"), &f),
        "evals: unknown tool: nope\n"
    );
    // The plain read follows `..`; the MCP tool refuses it.
    let refused = fails(Some("../tasks.tsv\tcompress\t-\tx\n"), &f);
    assert!(
        refused.starts_with("evals: compress: ../tasks.tsv"),
        "{refused}"
    );
}
