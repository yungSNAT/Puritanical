use super::*;
use crate::bench::tests::{ctx, streamed};

fn repo(skill: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    crate::write(&d.join(".claude/.credentials.json"), "{}").unwrap();
    crate::write(&d.join("skills/puritanical/SKILL.md"), skill).unwrap();
    crate::write(
        &d.join("benchmarks/quality/math.json"),
        r#"[{"id":"m","prompt":"Add 2 and 2."}]"#,
    )
    .unwrap();
    crate::write(
        &d.join("benchmarks/quality/code.json"),
        r#"[{"id":"c","prompt":"Write inc."}]"#,
    )
    .unwrap();
    dir
}

#[test]
fn setup_failures_stop_the_run() {
    let dir = repo("---\n---\n");
    let d = dir.path();
    let home = d.to_string_lossy().into_owned();
    let out = streamed(run, &ctx(d, &[("HOME", &home)]), &[]);
    assert_eq!(
        (out.code, out.stderr.as_str()),
        (1, "empty chisle system prompt\n")
    );
    let out = streamed(run, &ctx(d, &[("HOME", "/none")]), &[]);
    assert!(out.stderr.starts_with("cannot copy"));
    let out = streamed(
        run,
        &ctx(
            d,
            &[(
                "RAW_DIR",
                &d.join(".claude/.credentials.json/x").to_string_lossy(),
            )],
        ),
        &[],
    );
    assert_eq!(out.code, 1);
    std::fs::write(d.join("skills/puritanical/SKILL.md"), "---\n---\nRules").unwrap();
    std::fs::remove_file(d.join("benchmarks/quality/code.json")).unwrap();
    assert_eq!(
        streamed(run, &ctx(d, &[("HOME", &home)]), &[]).stderr,
        "code.json: not a JSON list\n"
    );
}

#[cfg(unix)]
mod runs {
    use super::*;
    use crate::bench::tests::{path_with, stub};

    const ANSWER: &str = r#"case "$*" in *break*) rm -rf "$RAW_DIR"; : > "$RAW_DIR";; *fail*) exit 1;; *limit*) printf '{"result":"usage limit","usage":{"output_tokens":1}}';; esac; echo "$*" >> "$STUB_LOG"; printf '{"result":"4","usage":{"output_tokens":2}}'"#;

    fn quality(dir: &Path, env: &[(&str, &str)], args: &[&str]) -> crate::Out {
        stub(&dir.join("bin"), "claude", ANSWER);
        let (home, path, log) = (
            dir.to_string_lossy(),
            path_with(&dir.join("bin")),
            dir.join("log"),
        );
        let log = log.to_string_lossy();
        let raw = dir.join("raw");
        let raw = raw.to_string_lossy();
        let mut all = vec![
            ("HOME", &*home),
            ("PATH", &*path),
            ("STUB_LOG", &*log),
            ("RAW_DIR", &*raw),
        ];
        all.extend_from_slice(env);
        streamed(run, &ctx(dir, &all), args)
    }

    #[test]
    fn every_cell_is_written_with_the_format_line() {
        let dir = repo("---\nname: x\n---\nRules\n");
        let d = dir.path();
        let out = quality(d, &[], &["m", "3", "2"]);
        let raw = d.join("raw").display().to_string();
        assert_eq!(
            out.stdout,
            format!(
                "model m | seeds 3 | parallel 2 | 12 of 12 cells to run\n  10/12\ndone. 12 written, 0 failed -> {raw}\n"
            )
        );
        assert_eq!(
            std::fs::read_to_string(d.join("raw/math__m__chisle__3.json")).unwrap(),
            r#"{"result":"4","usage":{"output_tokens":2}}"#
        );
        let log = std::fs::read_to_string(d.join("log")).unwrap();
        assert!(log.contains("-p Add 2 and 2. End your reply with a final line of exactly: ANSWER: <value> --model m --output-format json\n"));
        assert!(log.contains("-p Write inc. Reply with exactly one JavaScript code block containing the function, and no other code block. --model m --output-format json --append-system-prompt-file "));
        let again = quality(d, &[], &[]);
        assert!(again.stdout.starts_with(
            "model claude-haiku-4-5-20251001 | seeds 3 | parallel 8 | 0 of 12 cells to run\n"
        ));
    }

    #[test]
    fn a_cell_that_cannot_be_saved_says_why() {
        let dir = repo("---\n---\nRules");
        let d = dir.path();
        std::fs::write(
            d.join("benchmarks/quality/code.json"),
            r#"[{"id":"c","prompt":"break"}]"#,
        )
        .unwrap();
        std::fs::write(d.join("benchmarks/quality/math.json"), "[]").unwrap();
        let out = quality(d, &[], &["m", "1", "1"]);
        let raw = d.join("raw");
        assert!(
            out.stdout.contains("done. 0 written, 0 failed"),
            "{}",
            out.stdout
        );
        let lines: Vec<&str> = out.stderr.lines().collect();
        assert_eq!(lines.len(), 2, "{}", out.stderr);
        let cell = raw.join("code__c__");
        assert!(
            lines
                .iter()
                .all(|l| l.starts_with(&cell.display().to_string()) && l.contains("__1.json: ")),
            "{}",
            out.stderr
        );
    }

    #[test]
    fn failures_and_limits_are_not_recorded() {
        let dir = repo("---\n---\nRules");
        let d = dir.path();
        std::fs::write(
            d.join("benchmarks/quality/code.json"),
            r#"[{"id":"c","prompt":"fail"}]"#,
        )
        .unwrap();
        std::fs::write(d.join("benchmarks/quality/math.json"), "[]").unwrap();
        let out = quality(d, &[], &["m", "1", "1"]);
        assert!(
            out.stdout.contains(
                "  fail code/c/vanilla/1\n  fail code/c/chisle/1\ndone. 0 written, 2 failed"
            ),
            "{}",
            out.stdout
        );
        std::fs::write(
            d.join("benchmarks/quality/code.json"),
            r#"[{"id":"c","prompt":"limit"}]"#,
        )
        .unwrap();
        let out = quality(d, &[], &["m", "1", "1"]);
        assert!(
            out.stdout.ends_with(
                "  code/c/vanilla/1 LIMITED — not recorded\ndone. 0 written, 0 failed -> "
                    .to_owned()
                    .as_str()
            ) || out.stdout.contains("STOPPED: usage limit reached."),
            "{}",
            out.stdout
        );
        assert!(!d.join("raw/code__c__vanilla__1.json").exists());
    }
}
