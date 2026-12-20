#![forbid(unsafe_code)]

use super::keep::Kept;
use super::{MAX_SALVAGE_LINE, MAX_SALVAGED, build_elision_marker, compress, json, salvage_line};
use crate::utf16::{join_u16, split_lf, str_from_u16_lossy, u16_from_str};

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
fn grouped_paths_with_a_space_keep_their_rows_and_an_error_line_is_no_path() {
    let mut grouped = Vec::new();
    for f in 0..30 {
        grouped.push(if f % 2 == 0 {
            format!("my dir/m{f}.rs")
        } else {
            format!("src/m{f}.rs")
        });
        for m in 0..=(f % 3) {
            if f == 20 && m == 2 {
                grouped.push("error: no such file".to_string());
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
    assert!(
        out.contains("case 20.0\n... +2 more\nerror: no such file\n"),
        "{out}"
    );
    assert!(!out.contains("error: no such file\n12:"), "{out}");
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

#[test]
fn no_cut_is_longer_than_its_input() {
    let mut bad = Vec::new();
    for over in 1..=200 {
        let len = 200 + over;
        let lines = format!("{}{}", "line one\n".repeat(19), "y".repeat(len - 171));
        let json = format!(
            "[\"{0}\",\"{1}\",\"{0}\"]",
            "x".repeat(60),
            "z".repeat(len - 130)
        );
        for (name, text) in [("lines", lines), ("json", json), ("chars", "c".repeat(len))] {
            assert_eq!(text.len(), len, "{name}");
            for spill in [None, Some(u16_from_str(SPILL))] {
                let text = u16_from_str(&text);
                let out = compress(&text, 200, 3, 3, spill.as_deref());
                if out.is_some_and(|o| o.len() >= text.len()) {
                    bad.push(format!("{name} +{over} spill {}", spill.is_some()));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// `rg --heading --line-number --sort path TODO` over files named
/// `123-alpha` and `45:beta`, and over `5-gamma`, `7-delta` and `9-epsilon`.
const RG_NUMBERED: &str = include_str!("../../../tests/fixtures/rg-heading-numbered.txt");
const RG_UNSURE: &str = include_str!("../../../tests/fixtures/rg-heading-unsure.txt");

#[test]
fn a_numbered_first_path_reads_as_a_path_unless_it_fits_as_a_row() {
    let cut = |s: &str| str_from_u16_lossy(&compress(&u16_from_str(s), 20, 0, 1, None).unwrap());
    let out = cut(RG_NUMBERED);
    let kept = "\n123-alpha\n1:TODO alpha task 1\n... +29 more\n45:beta\n1:TODO beta task 1\n... +29 more\n";
    assert!(out.contains(kept), "{out}");
    // `5-gamma` above `10:` could be row 5 of the file: keep as main does.
    let out = cut(RG_UNSURE);
    assert!(!out.contains("5-gamma") && !out.contains("... +"), "{out}");
    // `1-alpha` above `1:` is a path: a number equal to the next row's.
    let rows: Vec<String> = (1..=30)
        .map(|i| format!("{i}:TODO alpha task {i}"))
        .collect();
    let rest = RG_UNSURE.split_once("\n\n").unwrap().1;
    let out = cut(&format!("1-alpha\n{}\n\n{rest}", rows.join("\n")));
    assert!(
        out.contains("1-alpha\n1:TODO alpha task 1\n... +29 more\n"),
        "{out}"
    );
}

#[test]
fn a_json_cut_never_grows_an_array() {
    let cut = |s: &str| {
        let s = u16_from_str(s);
        let (out, n) = json::keep_array_ends(&s, &json::arrays(&s).unwrap(), 1);
        (str_from_u16_lossy(&out), n)
    };
    assert_eq!(cut("[1,2,3]"), ("[1,2,3]".into(), 0));
    let long = format!("[1,\"{}\",3]", "x".repeat(40));
    assert_eq!(
        cut(&long),
        ("[1,\"[puritanical: 1 item elided]\",3]".into(), 1)
    );
}

#[test]
fn a_kept_location_line_is_capped_and_a_log_of_times_is_not_grep() {
    let mut lines: Vec<String> = (0..40).map(|i| format!("09:10:{i:02} step {i}")).collect();
    lines[10] = "Done.".into();
    lines[25] = "./run.sh".into();
    assert!(!squeeze(&lines.join("\n")).contains("each file"));
    let path = format!("src/{}store.rs:212:16", "a/".repeat(250));
    lines[30] = "error[E0308]: mismatched types".into();
    lines[31] = format!("  --> {path}");
    let out = squeeze(&lines.join("\n"));
    assert!(out.contains("mismatched types\n  --> src/a/a/"), "{out}");
    assert!(!out.contains(&path) && out.contains('\u{2026}'), "{out}");
}

const SPILL: &str = "s.txt";
/// Most the output may exceed main's: a kept middle as large as 12
/// salvaged lines, and the longer marker.
const SLACK: usize = MAX_SALVAGED * (MAX_SALVAGE_LINE + 1) + 70;

fn path_of(k: usize) -> String {
    if k == 98 {
        "Makefile".into()
    } else if k == 97 {
        "my dir/m97.rs".into()
    } else if k == 96 {
        "123-dir/m96.rs".into()
    } else if k == 95 {
        "2024-01/m95.txt".into()
    } else {
        format!("src/m{k}.rs")
    }
}

/// The file number `k` in a fixture line's `case k.`.
fn tag(l: &str) -> Option<usize> {
    let rest = &l[l.find("case ")? + 5..];
    rest[..rest.find('.')?].parse().ok()
}

fn grep_files(files: std::ops::Range<usize>, raw: bool) -> Vec<String> {
    let mut out = Vec::new();
    for f in files {
        if !raw {
            out.push(path_of(f));
        }
        for m in 0..=(f % 3) {
            let row = format!("{}:    // TODO: case {f}.{m}", 10 + m);
            out.push(if raw {
                format!("{}:{row}", path_of(f))
            } else {
                row
            });
        }
    }
    out
}

fn diff_files(n: usize) -> Vec<String> {
    let mut out = Vec::new();
    for f in 0..n {
        out.extend([
            format!("diff --git a/src/f{f}.rs b/src/f{f}.rs"),
            format!("--- a/src/f{f}.rs"),
            format!("+++ b/src/f{f}.rs"),
        ]);
        for h in 0..3 {
            hunk(&mut out, 10 * h + 1);
        }
    }
    out
}

fn corpus() -> Vec<(&'static str, Vec<String>)> {
    let mut raw = grep_files(0..30, true);
    raw[40].push_str(" panics on error");
    // 20 error-like rows, past `MAX_SALVAGED`.
    let mut errors = grep_files(0..30, false);
    for l in errors.iter_mut().filter(|l| l.ends_with(".1")) {
        l.push_str(" error");
    }
    let mut revisited = grep_files(0..20, false);
    revisited.push(path_of(3));
    revisited.extend((20..25).map(|m| format!("{m}:    // TODO: case 3.{m}")));
    let mut denied = grep_files(0..40, true);
    denied.insert(30, "grep: ./dir/f: Permission denied".into());
    denied.insert(50, "rg: ./x: Permission denied (os error 13)".into());
    let mut make = grep_files(0..10, false);
    make.extend(grep_files(98..99, false));
    make.extend(grep_files(10..20, false));
    let many: Vec<String> = (0..3000)
        .flat_map(|f| (0..2).map(move |m| format!("src/m{f}.rs:{}:case {f}.{m}", 10 + m)))
        .collect();
    let mut log: Vec<String> = (0..60).map(|i| format!("step {i} ok")).collect();
    log[20] = "error[E0308]: mismatched types".into();
    log[21] = "  --> src/store.rs:212:16".into();
    vec![
        ("raw grep", raw),
        ("grouped grep", grep_files(0..30, false)),
        ("grouped errors", errors),
        ("revisited path", revisited),
        ("unshaped errors", denied),
        ("Makefile", make),
        ("3,000 files", many),
        ("200-file diff", diff_files(200)),
        ("8-file diff", diff_files(8)),
        ("log", log),
    ]
}

/// Rows the reader once misplaced or cut short.
fn edge_corpus() -> Vec<(&'static str, Vec<String>)> {
    // A path with a space whose first row starts with a time of day.
    let mut spaced = grep_files(0..10, false);
    spaced.extend(grep_files(97..98, false));
    let n = spaced.len();
    spaced[n - 2] = "10:09:10:29 error case 97.0".into();
    spaced.extend(grep_files(10..20, false));
    // Rows of a path seen earlier run on past a `--` into the tail.
    let mut separated = grep_files(0..20, false);
    separated.push(path_of(3));
    separated.extend((20..24).map(|m| format!("{m}:    // TODO: case 3.{m}")));
    separated.insert(separated.len() - 2, "--".into());
    // An error-like location line whose keyword lies past unit 300.
    let mut long: Vec<String> = (0..60).map(|i| format!("step {i} ok")).collect();
    long[20] = "error[E0308]: mismatched types".into();
    long[21] = format!("  --> src/store.rs:212:16 {} error", "x".repeat(400));
    // A blank line between files, as with `rg --heading`, and paths that
    // start with a number.
    let blank: Vec<String> = (0..10)
        .chain(95..97)
        .chain(10..20)
        .flat_map(|f| [vec![String::new()], grep_files(f..f + 1, false)].concat())
        .collect();
    vec![
        ("numbered paths", blank),
        ("spaced path", spaced),
        ("separated tail", separated),
        ("long location", long),
    ]
}

/// What main returned for `text` (head 3, tail 3) and the error-like lines
/// it kept: the middle's first `MAX_SALVAGED`, under its marker.
fn on_main(text: &[u16]) -> (Option<Vec<u16>>, Vec<String>) {
    let lines = split_lf(text);
    let end = lines.len() - 3;
    let kept: Vec<Vec<u16>> = lines[3..end]
        .iter()
        .filter_map(|l| salvage_line(l))
        .take(MAX_SALVAGED)
        .collect();
    let salvaged = Kept {
        salvaged: kept.len(),
        ..Kept::default()
    };
    let marker = build_elision_marker(end - 3, 3, 3, &salvaged, Some(&u16_from_str(SPILL)));
    let mut parts: Vec<&[u16]> = lines[..3].to_vec();
    parts.push(&marker);
    parts.extend(kept.iter().map(Vec::as_slice));
    parts.extend_from_slice(&lines[end..]);
    let out = join_u16(&parts, 0x000A);
    let kept = kept.iter().map(|k| str_from_u16_lossy(k)).collect();
    ((out.len() < text.len()).then_some(out), kept)
}

/// Each `... +N more` counts the lines of its file the output leaves out.
fn check_counts(name: &str, middle: &[String], out: &[&str], bad: &mut Vec<String>) {
    let kept = out.get(4..out.len().saturating_sub(3)).unwrap_or(&[]);
    for (i, l) in out.iter().enumerate() {
        let Some(n) = l
            .strip_prefix("... +")
            .and_then(|r| r.strip_suffix(" more"))
        else {
            continue;
        };
        let k = tag(out[i - 1]);
        let left = middle.iter().filter(|m| tag(m) == k).count()
            - kept.iter().filter(|m| tag(m) == k).count();
        if n.replace(',', "").parse() != Ok(left) {
            bad.push(format!("{name}: file {k:?} counts {n}, leaves out {left}"));
        }
    }
}

/// Each grouped row sits under its own file's path.
fn check_paths(name: &str, out: &[&str], bad: &mut Vec<String>) {
    let mut path = "";
    for l in out {
        if !l.contains(':') && (*l == "Makefile" || l.contains("/m")) {
            path = *l;
        } else if l.starts_with(|c: char| c.is_ascii_digit())
            && let Some(k) = tag(l)
            && path != path_of(k)
        {
            bad.push(format!("{name}: {l} reads as {path}'s"));
        }
    }
}

fn check(name: &str, lines: &[String], bad: &mut Vec<String>) {
    let text = u16_from_str(&lines.join("\n"));
    let (main, main_kept) = on_main(&text);
    let new = compress(&text, 200, 3, 3, Some(&u16_from_str(SPILL)));
    if main.is_none() && new.is_some() {
        bad.push(format!("{name}: compressed where main kept the text"));
    }
    let out = new.as_deref().unwrap_or(&text);
    let most = main.map_or(text.len(), |m| m.len()) + SLACK;
    if out.len() > text.len() || out.len() > most {
        bad.push(format!("{name}: {} units, main's bound {most}", out.len()));
    }
    let out = str_from_u16_lossy(out);
    for k in &main_kept {
        if !out.contains(k.trim_matches('\u{2026}')) {
            bad.push(format!("{name}: lost {k}"));
        }
    }
    let out: Vec<&str> = out.split('\n').collect();
    check_counts(name, &lines[3..lines.len() - 3], &out, bad);
    check_paths(name, &out, bad);
}

#[test]
fn every_shape_keeps_what_main_kept_and_stays_bounded() {
    let mut bad = Vec::new();
    for (name, lines) in corpus().into_iter().chain(edge_corpus()) {
        check(name, &lines, &mut bad);
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
