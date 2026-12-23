#![forbid(unsafe_code)]

//! Lossless/noise scrubbing tier for tool output compression.

use super::json::{minify_json, strip_ansi};
use super::salvage::has_raw_salvage;
use super::{NOISE_MIN, REPEAT_MIN, is_ascii_digit};
use crate::utf16::{
    find_ascii, is_js_whitespace, is_js_word, is_line_terminator, push_ascii, push_usize, split_lf,
    split_lf_iter, starts_with_ascii, starts_with_ascii_ci, trim, trim_start,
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

/// Strip trailing spaces and tabs at JS line boundaries and fold 3+ LFs into 2.
fn normalise_whitespace_lines(s: &[u16]) -> Vec<u16> {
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
            if s[i] != 0x000A || !out.ends_with(&[0x000A, 0x000A]) {
                out.push(s[i]);
            }
            i += 1;
        }
    }
    out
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

fn collapse_runs(lines: &[&[u16]], mut out: Vec<u16>) -> Vec<u16> {
    out.clear();
    let mut start = 0;
    let mut i = 0;
    while i < lines.len() {
        let mut j = i;
        while j < lines.len() && lines[j] == lines[i] {
            j += 1;
        }
        let n = j - i;
        if n >= REPEAT_MIN && !trim(lines[i]).is_empty() {
            // The first copy can finish a progress run. The repeat marker ends it.
            write_noise_runs(&mut out, &lines[..=i], start);
            push_ascii(&mut out, "\n... [puritanical: line repeated ");
            push_usize(&mut out, n);
            out.push(0x00D7);
            push_ascii(&mut out, "] ...");
            start = j;
        }
        i = j;
    }
    write_noise_runs(&mut out, lines, start);
    out
}

fn write_line(out: &mut Vec<u16>, lines: &[&[u16]], pos: usize) {
    if pos > 0 {
        out.push(0x000A);
    }
    out.extend_from_slice(lines[pos]);
}

fn write_noise_runs(out: &mut Vec<u16>, lines: &[&[u16]], start: usize) {
    let mut idx = start;
    for end in start..=lines.len() {
        if end < lines.len() && is_noise_line(lines[end]) {
            continue;
        }
        if end - idx >= NOISE_MIN {
            write_line(out, lines, idx);
            write_line(out, lines, idx + 1);
            push_ascii(out, "\n... [puritanical: ");
            push_usize(out, end - idx - 3);
            push_ascii(out, " more passing/progress lines like these] ...");
            idx = end - 1;
        }
        // Include the line that ended the run, unless we reached the end.
        let next = (end + 1).min(lines.len());
        for pos in idx..next {
            write_line(out, lines, pos);
        }
        idx = next;
    }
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
    if split_lf_iter(&no_ansi).any(is_hunk_header) {
        return no_ansi;
    }
    let min = minify_json(&no_ansi);
    let source = min.as_deref().unwrap_or(&no_ansi);
    let normalised = normalise_whitespace_lines(source);
    // Reuse the ANSI buffer now that the slices borrow only normalised text.
    collapse_runs(&split_lf(&normalised), no_ansi)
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
    fn a_repeat_can_finish_a_progress_run_and_separate_it_from_the_next() {
        let first = "ok 1\nok 2\nok 3\nok 4\nok 5\n";
        let log = format!("suite\n{first}{}{first}", "ok 6\n".repeat(4));
        assert_eq!(
            scrubbed(&log),
            format!(
                "suite\nok 1\nok 2\n... [puritanical: 3 more passing/progress lines like these] ...\nok 6\n... [puritanical: line repeated 4×] ...\n{first}"
            )
        );
    }

    #[test]
    fn a_cut_at_the_last_repeat_keeps_blank_lines_and_the_exact_ending() {
        for end in ["", "\n", "\n\n"] {
            let log = format!("\n \t\n\t\nx \nx\tx\nx\nx\nx\nx{end}");
            let expected = format!("\n\nx\nx\tx\nx\n... [puritanical: line repeated 4×] ...{end}");
            assert_eq!(scrubbed(&log), expected);
        }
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
