use super::*;

#[test]
fn the_awk_filter_keeps_the_frontmatter_lines() {
    assert_eq!(
        strip_fm("---\nname: x\n---\nBody\n---  \nmore"),
        "name: x\nBody\nmore\n"
    );
    assert_eq!(strip_fm("---\n---x\n---\nB\n"), "B\n");
    assert_eq!(strip_fm("no rule\n"), "");
    assert_eq!(strip_fm(""), "");
}

#[test]
fn the_tasks_are_tab_separated_triples() {
    for tasks in [TASKS, TASKS_LARGE, TASKS_SONNET] {
        assert!(
            tasks
                .split('\n')
                .all(|l| l.split('\t').count() == 3 && !l.starts_with('\t'))
        );
    }
    assert_eq!(TASKS.lines().count() + TASKS_LARGE.lines().count(), 13);
}

#[test]
fn a_skill_file_that_cannot_be_written_says_where() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("file");
    std::fs::write(&file, "---\nname: x\n---\nBody\n").unwrap();
    let under = file.join("iso");
    let e = write_skills(&under, &[("chisle", file.clone())]).unwrap_err();
    let want = format!("{}: ", under.join("chisle.txt").display());
    assert!(e.starts_with(&want), "{e}");
}

#[cfg(unix)]
mod runs {
    use super::*;
    use crate::bench::tests::{ctx, path_with, streamed, stub};
    use std::fs;

    struct Home {
        dir: tempfile::TempDir,
        path: String,
        /// The runner's temporary directory, as the calls see it.
        tmp: String,
    }

    /// A home with credentials and both rivals' skills, a ruleset and stub CLIs.
    fn home() -> Home {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        for name in ["caveman", "ponytail"] {
            crate::write(
                &d.join(format!(".agents/skills/{name}/SKILL.md")),
                &format!("---\nname: {name}\n---\n{name} rules\n"),
            )
            .unwrap();
        }
        crate::write(&d.join(".claude/.credentials.json"), "{}").unwrap();
        crate::write(&d.join(".pi/agent/auth.json"), "{}").unwrap();
        crate::write(
            &d.join("chisle.md"),
            "---\nname: chisle\n---\nchisle rules\n",
        )
        .unwrap();
        let bin = d.join("bin");
        stub(
            &bin,
            "claude",
            r#"printf '%s|%s|%s\n' "$PWD" "$HOME" "$*" >> "$STUB_LOG"; eval "$STUB_RUN""#,
        );
        stub(
            &bin,
            "pi",
            r#"printf '%s|%s|pi\n' "$PWD" "$HOME" >> "$STUB_LOG"; eval "$STUB_RUN""#,
        );
        fs::create_dir_all(d.join("tmp")).unwrap();
        let tmp = fs::canonicalize(d.join("tmp")).unwrap();
        Home {
            path: path_with(&bin),
            tmp: tmp.to_string_lossy().into_owned(),
            dir,
        }
    }

    fn live(h: &Home, env: &[(&str, &str)], args: &[&str]) -> crate::Out {
        let d = h.dir.path();
        let (home, log, skill) = (
            d.to_string_lossy(),
            d.join("log").to_string_lossy().into_owned(),
            d.join("chisle.md"),
        );
        let skill = skill.to_string_lossy();
        let mut all = vec![
            ("HOME", &*home),
            ("TMPDIR", &h.tmp),
            ("PATH", &h.path),
            ("STUB_LOG", &log),
            ("CHISLE_SKILL", &skill),
            ("ARMS", "vanilla chisle"),
        ];
        all.extend_from_slice(env);
        streamed(run, &ctx(d, &all), args)
    }

    /// claude ran from the temporary directory, with it as HOME, and got the
    /// skill as a system prompt.
    fn assert_claude_ran_in_tmp(h: &Home) {
        let log = fs::read_to_string(h.dir.path().join("log")).unwrap();
        let call = format!("{0}|{0}|-p Explain how database connection pooling", h.tmp);
        assert!(
            log.lines()
                .any(|l| l.starts_with(&call) && l.contains("--append"))
        );
    }

    #[test]
    fn claude_cells_are_written_once_and_failures_retried() {
        let h = home();
        let raw = h.dir.path().join("raw");
        let raw_s = raw.to_string_lossy().into_owned();
        let fail = r#"case "$*" in *debounce*) exit 1;; esac; printf '{"result":"x"}'"#;
        let out = live(&h, &[("STUB_RUN", fail)], &["m", &raw_s]);
        assert!(out.stdout.starts_with(&format!(
            "harness: claude\nmodel:   m\nraw:     {raw_s}\ntask: debounce (coding)\n"
        )));
        assert!(out.stdout.contains("    (call failed for debounce/chisle)"));
        assert!(
            out.stdout
                .ends_with(&format!("done. raw JSON in {raw_s}/\n"))
        );
        assert_eq!(
            fs::read_to_string(raw.join("cache__vanilla.json")).unwrap(),
            r#"{"result":"x"}"#
        );
        assert!(
            !raw.join("debounce__vanilla.json").exists()
                && !raw.join("debounce__vanilla.json.part").exists()
        );
        assert_claude_ran_in_tmp(&h);
        let out = live(
            &h,
            &[("STUB_RUN", "printf '{}'"), ("SUITE", "sonnet")],
            &["", &raw_s],
        );
        assert!(
            out.stdout
                .starts_with("suite: sonnet (reconstructed 2026-06-29 prompts)\n")
        );
        let out = live(&h, &[("STUB_RUN", "printf '{}'")], &["", &raw_s]);
        assert!(
            out.stdout.contains("  skip cache/vanilla (cached)")
                && out.stdout.contains("  run  debounce/vanilla")
        );
        let out = live(
            &h,
            &[("STUB_RUN", "exec sleep 0"), ("SUITE", "large")],
            &["", &raw_s],
        );
        assert!(
            out.stdout
                .starts_with("suite: large (long-answer prompts)\n")
        );
    }

    #[test]
    fn calls_that_cannot_start_or_be_read_fail_the_cell() {
        let h = home();
        let d = h.dir.path();
        let not_dir = d.join("chisle.md").to_string_lossy().into_owned();
        let out = live(&h, &[("ARMS", "vanilla")], &["", &not_dir]);
        assert!(
            out.stdout
                .contains("    (call failed for debounce/vanilla)")
        );
        let raw = d.join("raw").to_string_lossy().into_owned();
        let out = live(&h, &[("ARMS", "vanilla"), ("PATH", "/none")], &["", &raw]);
        assert!(
            out.stdout
                .contains("    (call failed for debounce/vanilla)")
        );
        assert!(!d.join("log").exists(), "no call should have started");
        let reserved = r"printf '\364\217\240\200\n'";
        let env = [
            ("HARNESS", "pi"),
            ("ARMS", "vanilla"),
            ("STUB_RUN", reserved),
        ];
        let out = live(&h, &env, &["", &raw]);
        let events = d.join("raw").join("debounce__vanilla.jsonl");
        assert!(
            out.stderr
                .contains(&format!("{}: {}\n", events.display(), js::RESERVED)),
            "{}",
            out.stderr
        );
        assert!(
            out.stdout
                .contains("    (call failed for debounce/vanilla)")
        );
        assert!(!d.join("raw/debounce__vanilla.json").exists());
    }

    #[test]
    fn the_ruleset_defaults_to_the_repository_skill() {
        let h = home();
        let out = live(&h, &[("CHISLE_SKILL", "")], &[]);
        let root = fs::canonicalize(h.dir.path()).unwrap();
        let want = root.join("skills").join("puritanical").join("SKILL.md");
        assert_eq!(
            (out.code, out.stdout),
            (1, format!("missing skill: {}\n", want.display()))
        );
    }

    #[test]
    fn pi_cells_keep_the_event_stream() {
        let h = home();
        let raw = h.dir.path().join("raw-pi");
        let raw_s = raw.to_string_lossy().into_owned();
        let out = live(
            &h,
            &[
                ("HARNESS", "pi"),
                ("STUB_RUN", "printf '{\"type\":\"agent_end\"}\\n'"),
                ("ARMS", "vanilla"),
            ],
            &["", &raw_s],
        );
        assert_eq!(out.code, 0, "{}", out.stderr);
        assert!(raw.join("cache__vanilla.jsonl").exists());
        assert!(raw.join("cache__vanilla.json").exists());
        let log = fs::read_to_string(h.dir.path().join("log")).unwrap();
        let call = format!("{0}|{0}|pi", h.tmp);
        assert!(log.lines().all(|l| l == call) && !log.is_empty(), "{log}");
        let out = live(
            &h,
            &[
                ("HARNESS", "pi"),
                ("STUB_RUN", "exit 1"),
                ("ARMS", "chisle"),
            ],
            &["", &raw_s],
        );
        assert!(out.stdout.contains("    (call failed for cache/chisle)"));
        assert!(!raw.join("cache__chisle.json").exists());
    }

    #[test]
    fn setup_failures_stop_the_run() {
        let h = home();
        let d = h.dir.path();
        assert_eq!(live(&h, &[("HARNESS", "x")], &[]).code, 2);
        assert_eq!(
            live(&h, &[("SUITE", "x")], &["", &d.join("r").to_string_lossy()])
                .stdout
                .trim(),
            "SUITE must be default, large or sonnet"
        );
        assert_eq!(
            live(&h, &[("CHISLE_SKILL", "/none")], &[]).stdout,
            "missing skill: /none\n"
        );
        assert_eq!(
            live(
                &h,
                &[("HARNESS", "pi"), ("PI_CODING_AGENT_DIR", "/none")],
                &[]
            )
            .stdout,
            "no Pi credentials found\n"
        );
        fs::remove_file(d.join(".claude/.credentials.json")).unwrap();
        assert_eq!(live(&h, &[], &[]).stdout, "no Claude credentials found\n");
        assert_eq!(live(&h, &[("TMPDIR", "/none")], &[]).code, 1);
    }

    #[test]
    fn rival_skills_are_found_in_the_plugin_cache() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let c = ctx(d, &[("HOME", &d.to_string_lossy())]);
        assert_eq!(find_skill(&c, "caveman"), PathBuf::new());
        for f in [
            "2.0/caveman/SKILL.md",
            "1.0/skills/caveman/SKILL.md",
            ".x/caveman/SKILL.md",
        ] {
            crate::write(
                &d.join(".claude/plugins/cache/caveman/caveman").join(f),
                "x",
            )
            .unwrap();
        }
        assert!(find_skill(&c, "caveman").ends_with("1.0/skills/caveman/SKILL.md"));
        let c = ctx(
            d,
            &[
                ("HOME", &d.to_string_lossy()),
                ("CLAUDE_CONFIG_DIR", "/none"),
            ],
        );
        assert_eq!(find_skill(&c, "caveman"), PathBuf::new());
    }
}

#[cfg(windows)]
fn windows_pi_home(d: &Path) -> (PathBuf, PathBuf) {
    for name in ["caveman", "ponytail"] {
        crate::write(
            &d.join(format!(".agents/skills/{name}/SKILL.md")),
            &format!("---\nname: {name}\n---\n{name} rules\n"),
        )
        .unwrap();
    }
    crate::write(&d.join(".pi/agent/auth.json"), "{}").unwrap();
    crate::write(&d.join("chisle.md"), "---\nname: chisle\n---\nrules\n").unwrap();
    let bin = d.join("bin");
    crate::write(&bin.join("pi.cmd"), "@echo {\"type\":\"agent_end\"}\r\n").unwrap();
    let tmp = d.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    (bin, tmp)
}

#[cfg(windows)]
#[test]
fn windows_pi_cmd_shim_runs_and_keeps_events() {
    use crate::bench::tests::{ctx, streamed};
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (bin, tmp) = windows_pi_home(d);
    let raw = d.join("raw-pi");
    let (home, tmp_s, skill, raw_s) = (
        d.to_string_lossy().into_owned(),
        tmp.to_string_lossy().into_owned(),
        d.join("chisle.md").to_string_lossy().into_owned(),
        raw.to_string_lossy().into_owned(),
    );
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let comspec = std::env::var("ComSpec").unwrap_or_else(|_| format!("{sys}\\System32\\cmd.exe"));
    let path_env =
        std::env::join_paths([bin.as_path(), Path::new(&sys).join("System32").as_path()])
            .unwrap()
            .to_string_lossy()
            .into_owned();
    let env = [
        ("HOME", home.as_str()),
        ("TMP", tmp_s.as_str()),
        ("PATH", path_env.as_str()),
        ("SystemRoot", sys.as_str()),
        ("ComSpec", comspec.as_str()),
        ("CHISLE_SKILL", skill.as_str()),
        ("HARNESS", "pi"),
        ("ARMS", "vanilla"),
    ];
    let out = streamed(run, &ctx(d, &env), &["", &raw_s]);
    assert_eq!(out.code, 0, "{}", out.stdout);
    assert!(
        raw.join("cache__vanilla.json").exists(),
        "expected pi.cmd to run:\n{}",
        out.stdout
    );
}
