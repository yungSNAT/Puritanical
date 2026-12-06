use super::*;
use crate::bench::tests::{ctx, streamed};

#[test]
fn arm_names_stay_inside_their_directories() {
    for ok in ["vanilla", "chisle-3.8.1", "_a", "-x"] {
        assert!(valid(ok), "{ok}");
    }
    for bad in ["", ".hidden", "../x", "a/b", "a b", "é"] {
        assert!(!valid(bad), "{bad}");
    }
}

#[test]
fn bad_command_lines_stop_before_any_call() {
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), &[]);
    for args in [
        &[][..],
        &["out", "1", "1"][..],
        &["", "1", "1", "vanilla"][..],
    ] {
        let out = streamed(run, &c, args);
        assert_eq!(
            (out.code, out.stderr.as_str()),
            (2, format!("{USAGE}\n").as_str())
        );
    }
    let out = streamed(run, &c, &["out", "1", "1", "vanilla", "../x=y"]);
    assert_eq!(
        out.stderr,
        "ablation: invalid arm name \"../x\": use letters, digits, '-', '_' and '.', not leading '.'\n"
    );
    let out = streamed(run, &c, &["out", "1", "1", "vanilla"]);
    assert!(out.stderr.starts_with("cannot copy"), "{}", out.stderr);
    let out = streamed(
        run,
        &ctx(dir.path(), &[("TMPDIR", "/none")]),
        &["out", "1", "1", "vanilla"],
    );
    assert_eq!(out.code, 1);
}

#[cfg(unix)]
mod runs {
    use super::*;
    use crate::bench::tests::{path_with, stub};
    use std::fs;

    const OK: &str = r#"echo "$*" >> "$STUB_LOG"; printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"hmm"},{"type":"thinking","thinking":""},{"type":"text","text":"x"}]}}' '{"type":"assistant"}' 'not json' '{"type":"result","result":"answer","usage":{"output_tokens":5}}'"#;

    fn setup(script: &str) -> (tempfile::TempDir, Ctx) {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        crate::write(&d.join(".claude/.credentials.json"), "{}").unwrap();
        crate::write(&d.join("x.md"), "---\nname: x\n---\nX rules\n").unwrap();
        crate::write(&d.join("y.md"), "  Y rules  ").unwrap();
        stub(&d.join("bin"), "claude", script);
        let env = [
            ("HOME", d.to_string_lossy().into_owned()),
            ("PATH", path_with(&d.join("bin"))),
            ("STUB_LOG", d.join("log").to_string_lossy().into_owned()),
            ("MODEL", "m".into()),
        ];
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let c = ctx(d, &env);
        (dir, c)
    }

    #[test]
    fn every_arm_answers_every_prompt() {
        let (dir, c) = setup(OK);
        let d = dir.path();
        let out_dir = d.join("out").to_string_lossy().into_owned();
        let (x, y) = (
            format!("x={}", d.join("x.md").display()),
            format!("y={}", d.join("y.md").display()),
        );
        let out = streamed(run, &c, &[&out_dir, "1", "3", "vanilla", &x, &y, "z="]);
        assert_eq!(out.code, 0, "{}", out.stderr);
        assert_eq!(
            out.stdout,
            format!("m | 52/52 cells | parallel 3\ndone -> {out_dir}\n")
        );
        let cell = d.join("out/large-s1/migration__x");
        assert_eq!(
            fs::read_to_string(cell.with_extension("json")).unwrap(),
            r#"{"type":"result","result":"answer","usage":{"output_tokens":5}}"#
        );
        assert_eq!(
            fs::read_to_string(cell.with_extension("think.txt")).unwrap(),
            "hmm"
        );
        let log = fs::read_to_string(d.join("log")).unwrap();
        let line = log
            .lines()
            .find(|l| l.starts_with("-p Add debounce") && l.contains("x.txt"))
            .unwrap();
        assert!(line.contains(r#" --model m --output-format stream-json --verbose --tools  --strict-mcp-config --settings {"showThinkingSummaries":true} --append-system-prompt-file "#));
        let out = streamed(run, &c, &[&out_dir, "1", "3", "vanilla"]);
        assert!(out.stdout.starts_with("m | 0/13 cells"));
    }

    #[test]
    fn a_cell_that_cannot_be_saved_says_why() {
        // The call replaces the output directory, next to the stub's log, with a file.
        let (dir, c) = setup(
            r#"o="${STUB_LOG%/log}/out"; rm -rf "$o"; : > "$o"; printf '%s\n' '{"type":"result","result":"answer","usage":{"output_tokens":5}}'"#,
        );
        let out_dir = dir.path().join("out").to_string_lossy().into_owned();
        let out = streamed(run, &c, &[&out_dir, "1", "1", "vanilla"]);
        assert_eq!(out.code, 0);
        assert_eq!(
            out.stdout,
            format!("m | 13/13 cells | parallel 1\ndone -> {out_dir}\n")
        );
        assert_eq!(out.stderr.lines().count(), 13, "{}", out.stderr);
        assert!(
            out.stderr
                .lines()
                .all(|l| l.starts_with(&format!("{out_dir}/"))
                    && l.ends_with(".json: Not a directory (os error 20)")),
            "{}",
            out.stderr
        );
    }

    #[test]
    fn unrecorded_cells_are_retried_then_stop_the_run() {
        let (dir, c) = setup(r#"printf '%s\n' '{"type":"result","result":"usage limit"}'"#);
        let out_dir = dir.path().join("out").to_string_lossy().into_owned();
        let out = streamed(run, &c, &[&out_dir, "1", "1", "vanilla"]);
        assert_eq!(
            out.stdout
                .matches("default-s1/debounce/vanilla not recorded (try ")
                .count(),
            6
        );
        assert!(out.stdout.contains("(try 6): usage limit\n"));
        assert!(
            out.stdout
                .ends_with("STOPPED after repeated failures (usage limit?). Re-run to resume.\n")
        );
        let (dir, c) = setup("echo oops >&2; exit 1");
        let out_dir = dir.path().join("out").to_string_lossy().into_owned();
        let out = streamed(run, &c, &[&out_dir, "1", "1", "vanilla"]);
        assert!(
            out.stdout
                .contains("(try 1): Command failed: claude -p Add debounce"),
            "{}",
            out.stdout
        );
        let missing = streamed(run, &c, &[&out_dir, "1", "1", "x=/none"]);
        assert_eq!(
            missing.stderr,
            "/none: No such file or directory (os error 2)\n"
        );
    }
}
