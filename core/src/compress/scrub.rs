#![forbid(unsafe_code)]

//! Lossless/noise scrubbing tier for tool output compression.

use super::json::{minify_json, strip_ansi};
use super::salvage::has_raw_salvage;
use super::{NOISE_MIN, REPEAT_MIN, is_ascii_digit};
use crate::utf16::{
    find_ascii, is_js_whitespace, is_js_word, is_line_terminator, join_u16, push_ascii, push_usize,
    split_lf, starts_with_ascii, starts_with_ascii_ci, trim, trim_start,
};

const NOISE_PREFIX_WORDS: &[&[u8]] = &[
    b"Downloading",
    b"Downloaded",
    b"Fetching",
    b"Resolving",
    b"Receiving objects",
    b"Compiling",
    b"Installing",
    b"Extracting",
    b"Unpacking",
    b"Progress",
];

fn trim_trailing_ws_per_line(s: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if matches!(s[i], 0x0020 | 0x0009) {
            let mut j = i;
            while j < s.len() && matches!(s[j], 0x0020 | 0x0009) {
                j += 1;
            }
            if j < s.len() && !is_line_terminator(s[j]) {
                out.extend_from_slice(&s[i..j]);
            }
            i = j;
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    out
}

/// Strips `[ \t]+$` at every JS line boundary and collapses 3+ `\n` to `\n\n`.
fn normalise_whitespace_lines(s: &[u16]) -> Vec<u16> {
    let trimmed = trim_trailing_ws_per_line(s);
    let mut collapsed = Vec::with_capacity(trimmed.len());
    let mut nl_run = 0usize;
    for u in trimmed {
        if u == 0x000A {
            nl_run += 1;
            if nl_run <= 2 {
                collapsed.push(u);
            }
        } else {
            nl_run = 0;
            collapsed.push(u);
        }
    }
    collapsed
}

fn is_ok_num_prefix(after_ws: &[u16]) -> bool {
    if !starts_with_ascii(after_ws, b"ok ") {
        return false;
    }
    let mut d = 3;
    while d < after_ws.len() && is_ascii_digit(after_ws[d]) {
        d += 1;
    }
    d > 3 && (d == after_ws.len() || !is_js_word(after_ws[d]))
}

/// Node prints a custom TODO reason after the duration. Keep ambiguous lines because the
/// reason can itself contain a duration.
pub(crate) fn has_tap_directive(line: &[u16]) -> bool {
    if trim_start(line).first() == Some(&0x2714) {
        let suffix = find_ascii(line, b"ms)").map_or(line, |i| &line[i + 3..]);
        if find_ascii(suffix, b" # ").is_some() {
            return true;
        }
    }
    line.iter().enumerate().any(|(i, &u)| {
        u == u16::from(b'#') && {
            let rest = trim_start(&line[i + 1..]);
            starts_with_ascii_ci(rest, b"skip") || starts_with_ascii_ci(rest, b"todo")
        }
    })
}

fn has_noise_prefix(after_ws: &[u16]) -> bool {
    let Some(&first) = after_ws.first() else {
        return false;
    };
    if matches!(first, 0x2713 | 0x2714 | 0x221A)
        && after_ws.get(1).is_some_and(|&c| is_js_whitespace(c))
    {
        return true;
    }
    if (starts_with_ascii(after_ws, b"PASS")
        && after_ws.get(4).is_some_and(|&c| is_js_whitespace(c)))
        || starts_with_ascii(after_ws, b"[PASS]")
        || is_ok_num_prefix(after_ws)
    {
        return true;
    }
    NOISE_PREFIX_WORDS.iter().any(|&w| {
        starts_with_ascii(after_ws, w)
            && (after_ws.len() == w.len() || !is_js_word(after_ws[w.len()]))
    })
}

fn has_passed_anywhere(line: &[u16]) -> bool {
    (1..line.len()).any(|k| {
        is_js_whitespace(line[k - 1])
            && starts_with_ascii(&line[k..], b"PASSED")
            && (k + 6 == line.len() || !is_js_word(line[k + 6]))
    })
}

#[must_use]
fn is_noise_line(line: &[u16]) -> bool {
    let mut i = 0;
    while i < line.len() && is_js_whitespace(line[i]) {
        i += 1;
    }
    if has_noise_prefix(&line[i..]) || has_passed_anywhere(line) {
        // A skipped or unfinished test is not a pass.
        return !has_raw_salvage(line) && !has_tap_directive(line);
    }
    false
}

fn collapse_repeats(lines: &[&[u16]]) -> Vec<Vec<u16>> {
    let mut out: Vec<Vec<u16>> = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        let mut j = i;
        while j < lines.len() && lines[j] == lines[i] {
            j += 1;
        }
        let n = j - i;
        if n >= REPEAT_MIN && !trim(lines[i]).is_empty() {
            out.push(lines[i].to_vec());
            let mut note = Vec::new();
            push_ascii(&mut note, "... [puritanical: line repeated ");
            push_usize(&mut note, n);
            note.push(0x00D7);
            push_ascii(&mut note, "] ...");
            out.push(note);
        } else {
            out.extend((0..n).map(|_| lines[i].to_vec()));
        }
        i = j;
    }
    out
}

fn collapse_noise_runs(lines: &[Vec<u16>]) -> Vec<u16> {
    let mut markers: Vec<Vec<u16>> = Vec::new();
    let mut entries: Vec<(bool, usize)> = Vec::with_capacity(lines.len());
    let mut idx = 0;
    while idx < lines.len() {
        let mut j = idx;
        while j < lines.len() && is_noise_line(&lines[j]) {
            j += 1;
        }
        if j - idx >= NOISE_MIN {
            entries.push((false, idx));
            entries.push((false, idx + 1));
            let mut note = Vec::new();
            push_ascii(&mut note, "... [puritanical: ");
            push_usize(&mut note, j - idx - 3);
            push_ascii(&mut note, " more passing/progress lines like these] ...");
            entries.push((true, markers.len()));
            markers.push(note);
            entries.push((false, j - 1));
        } else {
            j = j.max(idx + 1);
            entries.extend((idx..j).map(|pos| (false, pos)));
        }
        idx = j;
    }
    let slices: Vec<&[u16]> = entries
        .iter()
        .map(|&(is_m, pos)| {
            if is_m {
                markers[pos].as_slice()
            } else {
                lines[pos].as_slice()
            }
        })
        .collect();
    join_u16(&slices, 0x000A)
}

/// A line opening a patch hunk, whose counts cover every line after it.
fn is_hunk_header(line: &[u16]) -> bool {
    // `git log --graph -p` draws its graph before the header.
    let graph = line
        .iter()
        .take_while(|&&u| b"|/\\*_ ".iter().any(|&b| u == u16::from(b)))
        .count();
    let line = &line[graph..];
    let marks = line.iter().take_while(|&&u| u == u16::from(b'@')).count();
    marks >= 2 && starts_with_ascii(&line[marks..], b" -")
}

#[must_use]
pub fn scrub(text: &[u16]) -> Vec<u16> {
    let no_ansi = strip_ansi(text);
    // Blank, repeated and progress-like lines of a patch are its content.
    if split_lf(&no_ansi).iter().any(|l| is_hunk_header(l)) {
        return no_ansi;
    }
    let min = minify_json(&no_ansi);
    let source = min.as_deref().unwrap_or(&no_ansi);
    let normalised = normalise_whitespace_lines(source);
    let lines = split_lf(&normalised);
    let deduped = collapse_repeats(&lines);
    collapse_noise_runs(&deduped)
}

#[cfg(test)]
mod rab_tests {
    use super::{is_noise_line, scrub};
    use crate::utf16::{str_from_u16_lossy, u16_from_str};

    fn scrubbed(text: &str) -> String {
        str_from_u16_lossy(&scrub(&u16_from_str(text)))
    }

    #[test]
    fn rab_noise_lines_by_prefix_and_passed_word() {
        for (line, noise) in [
            ("", false),
            ("\u{2713} renders the invoice table (12 ms)", true),
            ("  \u{2714} parses widget.toml", true),
            ("\u{221A} formats currency", true),
            ("\u{2713}renders the invoice table", false),
            ("PASS src/invoice.test.ts (1.2 s)", true),
            ("[PASS] widget_parser_roundtrip", true),
            ("ok 12 - parses an empty invoice", true),
            ("ok 3", true),
            ("ok to proceed", false),
            ("ok 12a", false),
            ("ok 4 - exports a ledger # SKIP no fixture", false),
            ("ok 5 #todo", false),
            ("\u{2714} exports a ledger (0.08ms) # TODO", false),
            (
                "  \u{2714} exports a ledger (0.08ms) # needs a fixture",
                false,
            ),
            ("\u{2714} exports issue #123 (0.08ms)", true),
            ("\u{2714} parses # comments (0.08ms)", true),
            ("\u{2714} delay (5ms) # comments (0.08ms)", false),
            ("\u{2714} retry (0.08ms) # flaky (50ms) on Windows", false),
            ("\u{2714} name # needs a fixture", false),
            ("PASS src/ledger.test.ts # SKIP", false),
            ("    Downloaded serde v1.0.210", true),
            (
                "Receiving objects: 100% (1287/1287), 2.1 MiB | 4.0 MiB/s, done.",
                true,
            ),
            ("Progressive rendering enabled", false),
            ("tests/test_invoice.py::test_total PASSED      [ 25%]", true),
            ("Total: 4 PASSED", true),
            ("tests/test_invoice.py::test_total FAILED", false),
            // A noise line that also holds a salvage word is kept.
            ("ok 7 - handles timeout on slow disk", false),
            ("PASS src/error.test.ts", false),
        ] {
            assert_eq!(is_noise_line(&u16_from_str(line)), noise, "{line:?}");
        }
    }

    #[test]
    fn rab_a_run_of_6_progress_lines_keeps_2_a_marker_and_the_last() {
        let log = "   Compiling serde v1.0.210\n   Compiling widget-core v0.3.1\n   Compiling widget-db v0.3.1\n   Compiling widget-api v0.3.1\n   Compiling widget-cli v0.3.1\n   Compiling widget-web v0.3.1\n    Finished `dev` profile [unoptimized + debuginfo] target(s) in 4.21s";
        assert_eq!(
            scrubbed(log),
            "   Compiling serde v1.0.210\n   Compiling widget-core v0.3.1\n... [puritanical: 3 more passing/progress lines like these] ...\n   Compiling widget-web v0.3.1\n    Finished `dev` profile [unoptimized + debuginfo] target(s) in 4.21s"
        );
    }

    #[test]
    fn rab_a_long_gap_before_a_directive_is_read_once() {
        let gap = " ".repeat(200_000);
        assert!(is_noise_line(&u16_from_str(&format!("ok 1 - a{gap}x"))));
        let skipped = format!("ok 1 - a #{gap}skip");
        assert!(!is_noise_line(&u16_from_str(&skipped)));
    }

    #[test]
    fn rab_a_run_of_skipped_tests_stays() {
        let log = (1..=40)
            .map(|n| format!("ok {n} - case {n} # SKIP needs a database"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(scrubbed(&log), log);
    }

    #[test]
    fn rab_a_run_of_5_progress_lines_stays() {
        let log = "   Compiling widget-core v0.3.1\n   Compiling widget-db v0.3.1\n   Compiling widget-api v0.3.1\n   Compiling widget-cli v0.3.1\n   Compiling widget-web v0.3.1";
        assert_eq!(scrubbed(log), log);
    }

    #[test]
    fn r_a_patch_loses_only_its_ansi_escapes() {
        let hunk = " def a():\n \n \n\n\n-old\n+new\n+}\n+}\n+}\n+}\n   Compiling a\n   Compiling b\n   Compiling c\n   Compiling d\n   Compiling e\n   Compiling f\n";
        for header in [
            "@@ -1,14 +1,17 @@",
            "@@@ -1,3 -1,3 +1,3 @@@",
            "@@@@ -1,3 -1,3 -1,3 +1,3 @@@@",
            "| * | @@ -1,14 +1,17 @@",
        ] {
            let patch = format!("m.py\n{header}\n{hunk}");
            let coloured = format!("m.py\n\u{1b}[36m{header}\u{1b}[m\n{hunk}");
            assert_eq!(scrubbed(&coloured), patch);
        }
        assert_eq!(scrubbed("x @@ -1 +1 @@ \n\n\n\ny"), "x @@ -1 +1 @@\n\ny");
    }

    #[test]
    fn rab_4_identical_lines_become_one_and_a_count() {
        let log =
            "Waiting for widget-db to accept connections...\n".repeat(4) + "widget-db is ready";
        assert_eq!(
            scrubbed(&log),
            "Waiting for widget-db to accept connections...\n... [puritanical: line repeated 4\u{00D7}] ...\nwidget-db is ready"
        );
    }
}
