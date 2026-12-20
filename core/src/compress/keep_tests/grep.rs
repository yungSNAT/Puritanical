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

#[test]
fn grouped_paths_with_a_space_keep_their_rows_and_an_error_line_is_no_path() {
    let mut grouped = Vec::new();
    for f in 0..30 {
        grouped.push(match f {
            10 => r"C:\my dir\main.rs".to_owned(),
            12 => "Build Notes".to_owned(),
            13 => "src/a: b.rs".to_owned(),
            15 => r"C:\error logs".to_owned(),
            18 => "error log.txt".to_owned(),
            16 => "D:/my dir/file".to_owned(),
            _ if f % 2 == 0 => format!("my dir/m{f}.rs"),
            _ => format!("src/m{f}.rs"),
        });
        for m in 0..=(f % 3) {
            if f == 20 && m == 2 {
                grouped.push("error: no such file".to_string());
            }
            if f == 17 && m == 2 {
                grouped.push("error reading file".to_string());
            }
            if f == 23 && m == 2 {
                grouped.push("error reading file.".to_string());
            }
            if f == 11 && m == 2 {
                grouped.push("  more details".to_string());
            }
            grouped.push(format!("{}:    // TODO: case {f}.{m}", 10 + m));
        }
    }
    let out = squeeze(&grouped.join("\n"));
    for f in 0..30 {
        assert!(out.contains(&format!("TODO: case {f}.0\n")), "{f}: {out}");
    }
    assert!(
        out.contains("my dir/m14.rs\n10:    // TODO: case 14.0\n"),
        "{out}"
    );
    for (name, n) in [
        (r"C:\my dir\main.rs", 10),
        ("Build Notes", 12),
        ("src/a: b.rs", 13),
        (r"C:\error logs", 15),
        ("error log.txt", 18),
        ("D:/my dir/file", 16),
    ] {
        assert!(
            out.contains(&format!("{name}\n10:    // TODO: case {n}.0\n")),
            "{out}"
        );
    }
    assert!(
        out.contains("case 20.0\n... +2 more\nerror: no such file\n"),
        "{out}"
    );
    assert!(!out.contains("error: no such file\n12:"), "{out}");
    assert!(!out.contains("12:    // TODO: case 11.2"), "{out}");
    assert!(
        out.contains("case 17.0\n... +2 more\nerror reading file\n"),
        "{out}"
    );
    assert!(
        out.contains("case 23.0\n... +2 more\nerror reading file.\n"),
        "{out}"
    );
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
