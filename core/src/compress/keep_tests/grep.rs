use super::{grep_files, squeeze};

#[test]
fn grep_output_keeps_the_first_match_of_every_file() {
    let mut raw = Vec::new();
    let mut grouped = Vec::new();
    for f in 0..30 {
        grouped.push(format!("src/m{f}.rs"));
        for m in 0..=(f % 3) {
            raw.push(format!("src/m{f}.rs:{}:    // TODO: case {f}.{m}", 10 + m));
            grouped.push(format!("{}:    // TODO: case {f}.{m}", 10 + m));
        }
    }
    for mut lines in [raw, grouped] {
        for l in lines.iter_mut().filter(|l| l.ends_with("case 20.2")) {
            l.push_str(" panics on error");
        }
        let out = squeeze(&lines.join("\n"));
        for f in 0..30 {
            assert!(
                out.contains(&format!("TODO: case {f}.0\n")),
                "file {f} missing from\n{out}"
            );
        }
        assert!(!out.contains("case 14.1"), "{out}");
        assert!(!out.contains("+0 more"), "{out}");
        assert!(out.contains("case 14.0\n... +2 more\n"), "{out}");
        assert!(out.contains("case 20.0\n... +1 more\n"), "{out}");
        assert!(out.contains("case 20.2 panics on error\n"), "{out}");
        assert!(
            out.contains("first line of each file and 1 error-like line(s) below, with a count of the rest. Full output: s.txt"),
            "{out}"
        );
    }
}

fn grouped_output(names: &[(usize, &str)], errors: &[(usize, &str)]) -> String {
    let mut grouped = Vec::new();
    for f in 0..30 {
        if let Some((_, name)) = names.iter().find(|(n, _)| *n == f) {
            grouped.push("--".to_owned());
            grouped.push((*name).to_owned());
        } else {
            grouped.push(format!("my dir/m{f}.rs"));
        }
        for m in 0..=(f % 3) {
            if m == 2 {
                if let Some((_, error)) = errors.iter().find(|(n, _)| *n == f) {
                    grouped.push((*error).to_owned());
                } else if f == 11 {
                    grouped.push("  more details".to_owned());
                }
            }
            grouped.push(format!("{}:    // TODO: case {f}.{m}", 10 + m));
        }
    }
    grouped.join("\n")
}

#[test]
fn grouped_paths_with_a_space_keep_their_rows_and_an_error_line_is_no_path() {
    let names = [
        (10, r"C:\my dir\main.rs"),
        (12, "Build Notes"),
        (13, "src/a: b.rs"),
        (14, "src/error: log.rs"),
        (15, r"C:\error logs"),
        (16, "D:/my dir/file"),
        (18, "error log.txt"),
    ];
    let errors = [
        (5, "error: opening src/a.rs"),
        (8, r"?:\error logs"),
        (17, "error reading file"),
        (20, "error: no such file"),
        (23, "error reading file."),
    ];
    let out = squeeze(&grouped_output(&names, &errors));
    for f in 0..30 {
        assert!(out.contains(&format!("TODO: case {f}.0\n")), "{f}: {out}");
    }
    for (n, name) in names {
        let first = format!("{name}\n10:    // TODO: case {n}.0\n");
        assert!(out.contains(&first), "{out}");
    }
    for (n, error) in errors {
        let kept = format!("case {n}.0\n... +2 more\n{error}\n");
        assert!(out.contains(&kept), "{out}");
        assert!(!out.contains(&format!("{error}\n12:")), "{out}");
    }
    assert!(!out.contains("12:    // TODO: case 11.2"), "{out}");
}

#[test]
fn grep_output_from_one_file_or_revisited_paths() {
    let mut grouped = Vec::new();
    for f in 0..30 {
        grouped.push(format!("src/m{f}.rs"));
        for m in 0..=(f % 3) {
            grouped.push(format!("{}:    // TODO: case {f}.{m}", 10 + m));
        }
    }
    // An error-like row of a path kept earlier comes back under it.
    let at = grouped.iter().position(|l| l == "src/m20.rs").unwrap();
    grouped.splice(
        at..at,
        ["src/m3.rs".into(), "99:    // TODO: error again".into()],
    );
    let out = squeeze(&grouped.join("\n"));
    assert!(
        out.contains("src/m3.rs\n99:    // TODO: error again\n"),
        "{out}"
    );
    // One file's rows alone are elided as before.
    let rows: Vec<String> = (0..60).map(|n| format!("{n}:    // TODO: x{n}")).collect();
    let one: Vec<String> = (0..60)
        .map(|n| format!("src/one.rs:{n}:    // TODO: x{n}"))
        .collect();
    for lines in [rows, one] {
        let out = squeeze(&lines.join("\n"));
        assert!(
            !out.contains("x30") && !out.contains("count of the rest"),
            "{out}"
        );
    }
}

#[test]
fn grep_output_counts_a_file_seen_again_under_its_first_line() {
    // No error-like line, `--` between groups, a line that only starts
    // with digits.
    let mut plain: Vec<String> = (0..20)
        .flat_map(|f| {
            [
                format!("src/p{f}.rs"),
                "3:    let x = the_first_value_in_this_file();".into(),
                "4:    let y = the_second_value_in_this_file();".into(),
                "--".into(),
            ]
        })
        .collect();
    plain[43] = "7 lines".into();
    // A file seen again later counts under its first line.
    plain.splice(
        60..60,
        ["src/p5.rs".into(), "9:    let z = p5_again();".into()],
    );
    let out = squeeze(&plain.join("\n"));
    assert!(
        out.contains(
            "src/p5.rs\n3:    let x = the_first_value_in_this_file();\n... +2 more\nsrc/p6.rs\n"
        ),
        "{out}"
    );
    assert!(!out.contains("p5_again"), "{out}");
    assert!(
        out.contains("first line of each file below, with a count of the rest."),
        "{out}"
    );
}

#[test]
fn clock_prefixed_logs_are_not_grouped_search_results() {
    for prefix in ["09:10 ", "1:42.319 ", "01:42.319 ", "08:22:10 "] {
        let mut lines = Vec::new();
        for phase in 0..10 {
            lines.push(format!("phase-{phase}"));
            lines.extend((0..9).map(|i| format!("{prefix}chunk {i} finished at stage {phase}")));
        }
        let out = squeeze(&lines.join("\n"));
        assert!(!out.contains("first line of each"), "{prefix}: {out}");
    }
}

#[test]
fn numbered_groups_keep_rows_without_calling_ambiguous_headings_files() {
    for prefix in [
        "3: ",
        "3- ",
        "3:x2 ",
        "3:4a ",
        "3:42:ref ",
        "3:42.1b3 ",
        "3:42.123x ",
    ] {
        let mut lines = Vec::new();
        for i in 0..10 {
            lines.push(format!("phase-{i}"));
            lines.extend((0..9).map(|j| format!("{prefix}chunk {j} finished at stage {i}")));
        }
        let out = squeeze(&lines.join("\n"));
        assert!(out.contains("first line of each group"), "{out}");
        assert!(out.contains(&format!("phase-4\n{prefix}chunk 0")), "{out}");
    }
}

#[test]
fn over_budget_groups_keep_error_and_tail_paths_without_splitting_a_surrogate_pair() {
    let mut lines = grep_files(0..150, false);
    let file = lines.iter().position(|l| l == "src/m10.rs").unwrap();
    lines[file] = format!("src/{}m10.rs", "🚀".repeat(220));
    lines[file + 1].push_str(" error");
    let out = squeeze(&lines.join("\n"));
    assert!(
        !out.contains("first line of each") && !out.contains('\u{fffd}'),
        "{out}"
    );
    assert!(
        out.contains("…🚀") && out.contains("m10.rs\n10:    // TODO: case 10.0 error"),
        "{out}"
    );
    assert!(
        out.contains("src/m149.rs\n10:    // TODO: case 149.0"),
        "{out}"
    );
}

/// An error-like row that starts like a time of day sits under its own path.
#[test]
fn a_row_that_reads_as_a_time_keeps_its_path() {
    let failed = "88:12 failed, 30 passed";
    let group = ["logs/a.log", "10:error x", "logs/b.log", failed].map(String::from);
    for files in [40, 150] {
        let mut lines = grep_files(0..files, false);
        lines.splice(6..6, group.clone());
        let out = squeeze(&lines.join("\n"));
        assert_eq!(out.contains("first line of each"), files == 40, "{out}");
        assert!(out.contains(&format!("logs/b.log\n{failed}")), "{out}");
        // The same row at the start of the tail.
        lines.extend(["logs/c.log", failed, "89:x", "90:y"].map(String::from));
        let out = squeeze(&lines.join("\n"));
        assert!(out.contains(&format!("logs/c.log\n{failed}")), "{out}");
    }
    // A path seen earlier comes back above the row.
    let mut lines = grep_files(0..10, false);
    lines.extend(["src/m3.rs", failed].map(String::from));
    lines.extend(grep_files(10..40, false));
    let out = squeeze(&lines.join("\n"));
    assert!(out.contains("first line of each"), "{out}");
    assert!(out.contains(&format!("src/m3.rs\n{failed}")), "{out}");
}

#[test]
fn a_path_named_like_an_error_is_a_heading_and_not_an_error() {
    let mut lines = grep_files(0..150, false);
    let group = [
        "src/error.rs",
        "7:error y",
        "src/fatal.rs",
        "8:ok",
        "FAILED",
        "9:error z",
    ];
    lines.splice(6..6, group.map(String::from));
    let out = squeeze(&lines.join("\n"));
    assert!(out.contains("and 3 error-like line(s) below"), "{out}");
    assert!(
        out.contains("\nsrc/error.rs\n7:error y\nFAILED\n9:error z\n"),
        "{out}"
    );
}

/// An error that is not a row, such as grep's own, is not the file's above it.
#[test]
fn an_error_between_rows_is_not_put_under_their_path() {
    let mut lines = grep_files(0..150, false);
    let file = lines.iter().position(|l| l == "src/m10.rs").unwrap();
    let denied = "grep: ./x: Permission denied";
    lines.insert(file + 2, denied.into());
    let out = squeeze(&lines.join("\n"));
    assert!(!out.contains("first line of each"), "{out}");
    assert!(out.contains(denied) && !out.contains("src/m10.rs"), "{out}");
}
