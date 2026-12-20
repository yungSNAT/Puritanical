use super::squeeze;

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
