#![forbid(unsafe_code)]

use super::compress;
use crate::utf16::{str_from_u16_lossy, u16_from_str};

fn squeeze(text: &str) -> String {
    str_from_u16_lossy(
        &compress(&u16_from_str(text), 200, 3, 3, Some(&u16_from_str("s.txt"))).unwrap(),
    )
}

fn hunk(lines: &mut Vec<String>, n: usize) {
    lines.push(format!("@@ -{n},4 +{n},4 @@ fn f{n}() {{"));
    lines.extend(["     let a = 1;", "-    old();", "+    new();", "     a"].map(String::from));
}

#[test]
fn a_long_diff_keeps_every_file_and_hunk_header() {
    let mut raw = Vec::new();
    let mut filtered = Vec::new();
    for f in 0..8 {
        raw.extend([
            format!("diff --git a/src/f{f}.rs b/src/f{f}.rs"),
            "index 1a2b3c4..5d6e7f8 100644".into(),
            format!("--- a/src/f{f}.rs"),
            format!("+++ b/src/f{f}.rs"),
        ]);
        // The git diff filter leaves the path alone on its header line.
        filtered.push(format!("src/f{f}.rs"));
        for h in 0..3 {
            hunk(&mut raw, 10 * h + 1);
            hunk(&mut filtered, 10 * h + 1);
        }
    }
    // A hunk line that reads like an error is salvaged as well.
    let mut flagged = filtered.clone();
    flagged[40] = "-    old(); // error path".into();
    let out = squeeze(&flagged.join("\n"));
    assert!(
        out.contains("diff header and 1 error-like line(s) below. Full output"),
        "{out}"
    );
    for lines in [raw, filtered] {
        let out = squeeze(&lines.join("\n"));
        for l in lines.iter().filter(|l| {
            !l.starts_with([' ', '-', '+']) || l.starts_with("--- ") || l.starts_with("+++ ")
        }) {
            assert!(out.contains(l.as_str()), "{l} missing from\n{out}");
        }
        assert!(
            !out.contains("old();\n+    new();\n     a\n@@ -11"),
            "{out}"
        );
        assert!(
            out.contains("diff header line(s) below. Full output: s.txt"),
            "{out}"
        );
    }
}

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
fn a_salvaged_error_keeps_its_location_line() {
    // Timestamps are not `file:line:` grep matches.
    let mut lines: Vec<String> = (0..40)
        .map(|i| format!("2026-12-06T09:10:{i:02}Z step {i} ok"))
        .collect();
    lines[20] = "2026-12-06T09:10:40Z error[E0308]: mismatched types".into();
    lines[21] = "2026-12-06T09:10:40Z   --> src/store.rs:212:16".into();
    lines[30] = "warning: unused variable".into();
    lines[31] = "note: not a location".into();
    let out = squeeze(&lines.join("\n"));
    assert!(
        out.contains("mismatched types\n2026-12-06T09:10:40Z   --> src/store.rs:212:16\n"),
        "{out}"
    );
    assert!(!out.contains("not a location"), "{out}");
    assert!(
        out.contains("and 2 error-like line(s) below. Full output"),
        "{out}"
    );
}

#[test]
fn long_json_keeps_its_keys_and_both_ends_of_each_array() {
    let records: Vec<String> = (0..300)
        .map(|i| format!("{{\"id\":{i},\"tags\":[\"a\",\"b,]\"],\"amount\":{i}.5}}"))
        .collect();
    let text = format!(
        "{{\"page\":1,\"items\":[{}],\"total\":300}}",
        records.join(",")
    );
    let out = str_from_u16_lossy(
        &compress(
            &u16_from_str(&text),
            2000,
            60,
            40,
            Some(&u16_from_str("s.txt")),
        )
        .unwrap(),
    );
    assert!(out.len() <= 2000 + 120, "{out}");
    assert!(
        out.starts_with(
            "{\"page\":1,\"items\":[{\"id\":0,\"tags\":[\"a\",\"b,]\"],\"amount\":0.5},"
        ),
        "{out}"
    );
    assert!(
        out.contains("{\"id\":299,\"tags\":[\"a\",\"b,]\"],\"amount\":299.5}],\"total\":300}"),
        "{out}"
    );
    assert!(!out.contains("\"id\":150,"), "{out}");
    assert!(out.contains("items elided]\","), "{out}");
    assert!(
        out.ends_with("Full output: s.txt (grep it, do not re-run)] ..."),
        "{out}"
    );
    // Under 2 records a side the cut is by characters, as before.
    let huge = format!(
        "[{{\"a\":\"{0}\"}},{{\"a\":\"{0}\"}},{{\"a\":\"{0}\"}}]",
        "x".repeat(900)
    );
    let out = str_from_u16_lossy(&compress(&u16_from_str(&huge), 500, 60, 40, None).unwrap());
    assert!(out.contains("chars from the middle."), "{out}");
}

#[test]
fn json_arrays_nested_or_broken() {
    // Arrays in kept items are cut too; those inside a cut go with it.
    let inner = format!(
        "[{}]",
        (0..30).map(|i| i.to_string()).collect::<Vec<_>>().join(",")
    );
    let nested = format!("[{}]", vec![inner; 30].join(","));
    let out = str_from_u16_lossy(&compress(&u16_from_str(&nested), 300, 60, 40, None).unwrap());
    assert!(
        out.starts_with("[[0,1,\"[puritanical: 26 items elided]\",28,29],"),
        "{out}"
    );
    assert!(!out.contains("Full output"), "{out}");
    // Not JSON, or within the limit: no JSON cut.
    let broken = u16_from_str(&format!("[{}", "x".repeat(500)));
    let out = str_from_u16_lossy(&compress(&broken, 100, 60, 40, None).unwrap());
    assert!(out.contains("chars from the middle."), "{out}");
    assert!(compress(&u16_from_str("[1,2,3]"), 100, 60, 40, None).is_none());
}
