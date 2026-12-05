#![forbid(unsafe_code)]

//! Port of pure output-compression functions from `hooks/puritanical-compress-output.js`.

mod credentials;
mod json;
mod salvage;
mod scrub;

pub use credentials::contains_credential;
pub use json::{minify_json, strip_ansi};
pub use salvage::{find_salvage_match, salvage_line};
pub use scrub::scrub;

use crate::filters::parse_grep_match;
use crate::utf16::{
    eq_ascii, find_ascii, find_ascii_ci, is_js_whitespace, join_u16, push_ascii, push_commas,
    push_usize, safe_prefix, safe_suffix, split_lf, starts_with_ascii,
};
use std::collections::HashMap;

pub const DEFAULT_MAX_CHARS: usize = 8000;
pub const MAX_SALVAGED: usize = 12;
pub const MAX_SALVAGE_LINE: usize = 300;
pub const REPEAT_MIN: usize = 4;
pub const NOISE_MIN: usize = 6;

const UNSAFE_TOOL_SUBSTRINGS: &[&[u8]] = &[
    b"read",
    b"view",
    b"file",
    b"edit",
    b"write",
    b"patch",
    b"replace",
    b"insert",
    b"lsp",
    b"symbol",
    b"definition",
    b"declaration",
    b"implementation",
    b"reference",
    b"hover",
    b"content",
    b"source",
    b"blob",
    b"search_code",
];

#[must_use]
pub fn is_ascii_alnum(u: u16) -> bool {
    matches!(u, 0x0030..=0x0039 | 0x0041..=0x005A | 0x0061..=0x007A)
}

#[must_use]
pub fn is_ascii_digit(u: u16) -> bool {
    matches!(u, 0x0030..=0x0039)
}

#[must_use]
pub fn is_ascii_hex(u: u16) -> bool {
    matches!(u, 0x0030..=0x0039 | 0x0041..=0x0046 | 0x0061..=0x0066)
}

#[must_use]
pub fn is_ascii_upper(u: u16) -> bool {
    matches!(u, 0x0041..=0x005A)
}

#[must_use]
pub fn unsafe_tool_name(name: &[u16]) -> bool {
    UNSAFE_TOOL_SUBSTRINGS
        .iter()
        .any(|needle| find_ascii_ci(name, needle).is_some())
}

#[must_use]
pub fn duplicate_marker(tool_name: &[u16], text: &[u16], is_earlier: bool) -> Vec<u16> {
    let lines = split_lf(text);
    let mut out = Vec::with_capacity(512);
    push_ascii(&mut out, "[puritanical: output byte-identical to ");
    let prefix = if is_earlier {
        "an earlier "
    } else {
        "the previous "
    };
    push_ascii(&mut out, prefix);
    out.extend_from_slice(tool_name);
    push_ascii(&mut out, " result \u{2014} ");
    push_commas(&mut out, text.len());
    push_ascii(&mut out, " chars / ");
    push_usize(&mut out, lines.len());
    push_ascii(&mut out, " lines, unchanged. First lines:]");
    append_first_lines(&mut out, &lines);
    out
}

fn append_first_lines(out: &mut Vec<u16>, lines: &[&[u16]]) {
    for line in lines.iter().take(5) {
        out.push(0x000A);
        if line.len() > MAX_SALVAGE_LINE {
            out.extend_from_slice(safe_prefix(line, MAX_SALVAGE_LINE - 1));
            out.push(0x2026);
        } else {
            out.extend_from_slice(line);
        }
    }
}

fn push_spill_recovery(out: &mut Vec<u16>, spill_path: Option<&[u16]>) {
    if let Some(sp) = spill_path
        && !sp.is_empty()
    {
        push_ascii(out, " Full output: ");
        out.extend_from_slice(sp);
        push_ascii(out, " (grep it, do not re-run)");
    }
}

fn compress_char_cut(
    text: &[u16],
    max_chars: usize,
    spill_path: Option<&[u16]>,
) -> Option<Vec<u16>> {
    if let Some(out) = compress_json(text, max_chars, spill_path) {
        return Some(out);
    }
    let keep = max_chars / 2;
    let elided = text.len().saturating_sub(keep.saturating_mul(2));
    if elided == 0 {
        return None;
    }
    let mut out = Vec::with_capacity(max_chars.min(text.len()) + 160);
    out.extend_from_slice(safe_prefix(text, keep));
    push_ascii(&mut out, "\n... [puritanical: elided ");
    push_commas(&mut out, elided);
    push_ascii(&mut out, " chars from the middle.");
    push_spill_recovery(&mut out, spill_path);
    push_ascii(&mut out, "] ...\n");
    out.extend_from_slice(safe_suffix(text, keep));
    Some(out)
}

/// Most items a JSON array keeps from each end when its middle is cut.
const JSON_KEEP: usize = 10;

/// Valid JSON that fits `max_chars` once each long array keeps only its
/// first and last items (as many as fit, up to `JSON_KEEP`), every object
/// key kept. `None` when `text` is not JSON or no such cut fits.
fn compress_json(text: &[u16], max_chars: usize, spill_path: Option<&[u16]>) -> Option<Vec<u16>> {
    if text.len() <= max_chars {
        return None;
    }
    let arrays = json::arrays(text)?;
    let (mut out, elided) = (1..=JSON_KEEP)
        .rev()
        .map(|keep| json::keep_array_ends(text, &arrays, keep))
        .find(|(out, elided)| *elided > 0 && out.len() <= max_chars)?;
    if spill_path.is_some_and(|sp| !sp.is_empty()) {
        push_ascii(&mut out, "\n... [puritanical: elided ");
        push_commas(&mut out, elided);
        push_ascii(&mut out, " array items.");
        push_spill_recovery(&mut out, spill_path);
        push_ascii(&mut out, "] ...");
    }
    Some(out)
}

/// What the elided middle keeps below the marker, in its order.
#[derive(Default)]
struct Kept {
    lines: Vec<Vec<u16>>,
    diff_headers: usize,
    salvaged: usize,
    grep: bool,
}

/// A unified diff's file or hunk header, or the path line the git diff
/// filter leaves: any line but a hunk body line, `---` and `+++` as a pair.
fn is_diff_header(lines: &[&[u16]], i: usize) -> bool {
    let l = lines[i];
    if starts_with_ascii(l, b"--- ") {
        return lines
            .get(i + 1)
            .is_some_and(|n| starts_with_ascii(n, b"+++ "));
    }
    if starts_with_ascii(l, b"+++ ") {
        return i > 0 && starts_with_ascii(lines[i - 1], b"--- ");
    }
    !l.is_empty() && !matches!(l[0], 0x0020 | 0x002B | 0x002D | 0x005C)
}

/// A compiler's location line for the error above it, such as rustc's
/// `  --> src/main.rs:4:5`.
fn is_location_line(l: &[u16]) -> bool {
    find_ascii(l, b"--> ").is_some_and(|i| {
        l[i + 4..]
            .windows(2)
            .any(|w| w[0] == u16::from(b':') && is_ascii_digit(w[1]))
    })
}

/// A grouped grep row (`12:text`, or `12-text` for context, not a date).
fn is_grep_row(l: &[u16]) -> bool {
    let digits = l.iter().take_while(|&&u| is_ascii_digit(u)).count();
    digits > 0
        && match l.get(digits) {
            Some(0x003A) => true,
            Some(0x002D) => !l.get(digits + 1).is_some_and(|&u| is_ascii_digit(u)),
            _ => false,
        }
}

/// A file path as grep prints it: no whitespace, with a `/` or `.`, so a
/// timestamp's `09:10:29` is not read as `file:line:`.
fn is_path(p: &[u16]) -> bool {
    !p.iter().any(|&u| is_js_whitespace(u)) && p.iter().any(|&u| u == 0x002F || u == 0x002E)
}

enum GrepLine<'a> {
    /// `path:12:text`, with its path.
    Match(&'a [u16]),
    /// The path above grouped rows.
    Header,
    Row,
    Separator,
}

fn grep_line<'a>(lines: &[&'a [u16]], i: usize) -> Option<GrepLine<'a>> {
    let l = lines[i];
    if eq_ascii(l, b"--") {
        return Some(GrepLine::Separator);
    }
    if is_grep_row(l) {
        return Some(GrepLine::Row);
    }
    if let Some((file, _, _)) = parse_grep_match(l).filter(|m| is_path(m.0)) {
        return Some(GrepLine::Match(file));
    }
    (is_path(l) && lines.get(i + 1).is_some_and(|n| is_grep_row(n))).then_some(GrepLine::Header)
}

/// Grep output from 2 or more files (9 in 10 lines a match, grouped row or
/// path): the first line of each file, wherever its lines are, with a count
/// of its other lines, and error-like lines (at most `MAX_SALVAGED`) under
/// their path.
fn keep_grep(middle: &[&[u16]]) -> Option<Kept> {
    let shapes: Vec<Option<GrepLine>> = (0..middle.len()).map(|i| grep_line(middle, i)).collect();
    let shaped = shapes.iter().flatten().count();
    let lines = middle.iter().filter(|l| !l.is_empty()).count();
    let mut files = shapes.iter().filter_map(|s| match s {
        Some(GrepLine::Match(f)) => Some(*f),
        Some(GrepLine::Header) => Some(&[][..]),
        _ => None,
    });
    let first_file = files.next()?;
    if shaped * 10 < lines * 9 || files.all(|f| f == first_file && !f.is_empty()) {
        return None;
    }
    let mut kept = Kept {
        grep: true,
        ..Kept::default()
    };
    // Each kept line, and the file whose count goes under it.
    let mut picked: Vec<(Vec<u16>, Option<&[u16]>)> = Vec::new();
    let mut counts: HashMap<&[u16], usize> = HashMap::new();
    // The rows' path (empty before the first), whether its first row is
    // still to keep, and the last path kept.
    let (mut file, mut first, mut shown): (&[u16], bool, &[u16]) = (&[], true, &[]);
    for (i, shape) in shapes.into_iter().enumerate() {
        let line = middle[i];
        let (key, new, row) = match shape {
            Some(GrepLine::Header) => {
                file = line;
                first = !counts.contains_key(line);
                // A path kept once is not repeated, unless its rows are in
                // the tail.
                if first || i + 1 == middle.len() {
                    counts.entry(line).or_insert(0);
                    picked.push((line.to_vec(), None));
                    shown = line;
                }
                continue;
            }
            Some(GrepLine::Match(f)) => (f, !counts.contains_key(f), false),
            Some(GrepLine::Row) => (file, std::mem::take(&mut first), true),
            _ => continue,
        };
        if new {
            counts.insert(key, 0);
            picked.push((line.to_vec(), Some(key)));
        } else if let Some(cand) = salvage_line(line).filter(|_| kept.salvaged < MAX_SALVAGED) {
            if row && shown != file && !file.is_empty() {
                picked.push((file.to_vec(), None));
                shown = file;
            }
            kept.salvaged += 1;
            picked.push((cand, None));
        } else {
            *counts.entry(key).or_insert(0) += 1;
        }
    }
    for (line, key) in picked {
        kept.lines.push(line);
        if let Some(n) = key.and_then(|k| counts.get(k)).filter(|&&n| n > 0) {
            let mut more = Vec::with_capacity(16);
            push_ascii(&mut more, "... +");
            push_commas(&mut more, *n);
            push_ascii(&mut more, " more");
            kept.lines.push(more);
        }
    }
    Some(kept)
}

/// Error-like lines (at most `MAX_SALVAGED`, each with the location line
/// under it) and each line `header` picks.
fn keep_salvage(middle: &[&[u16]], header: impl Fn(usize) -> bool) -> Kept {
    let mut kept = Kept::default();
    let mut i = 0;
    while i < middle.len() {
        let line = middle[i];
        i += 1;
        if header(i - 1) {
            kept.lines.push(line.to_vec());
            kept.diff_headers += 1;
        } else if kept.salvaged < MAX_SALVAGED
            && let Some(mut cand) = salvage_line(line)
        {
            if let Some(&next) = middle.get(i).filter(|n| is_location_line(n)) {
                cand.push(0x000A);
                cand.extend_from_slice(next);
                i += 1;
            }
            kept.lines.push(cand);
            kept.salvaged += 1;
        }
    }
    kept
}

/// What the middle keeps: diff headers when it holds a hunk and at most
/// half its lines are headers, the first line of each file for grep
/// output, else error-like lines. The middle is `lines[start..end]`;
/// `structured` false skips the first 2.
fn keep_middle(lines: &[&[u16]], start: usize, end: usize, structured: bool) -> Kept {
    let middle = &lines[start..end];
    let header = |i: usize| is_diff_header(lines, start + i);
    if !structured {
        return keep_salvage(middle, |_| false);
    }
    if middle.iter().any(|l| starts_with_ascii(l, b"@@ -"))
        && (0..middle.len()).filter(|&i| header(i)).count() <= middle.len() / 2
    {
        return keep_salvage(middle, header);
    }
    keep_grep(middle).unwrap_or_else(|| keep_salvage(middle, |_| false))
}

fn build_elision_marker(
    elided_lines: usize,
    head_lines: usize,
    tail_lines: usize,
    kept: &Kept,
    spill_path: Option<&[u16]>,
) -> Vec<u16> {
    let mut marker = Vec::with_capacity(160);
    push_ascii(&mut marker, "... [puritanical: elided ");
    push_commas(&mut marker, elided_lines);
    push_ascii(&mut marker, " lines, kept first ");
    push_usize(&mut marker, head_lines);
    push_ascii(&mut marker, ", last ");
    push_usize(&mut marker, tail_lines);
    if kept.grep {
        push_ascii(&mut marker, ", and the first line of each file");
        if kept.salvaged > 0 {
            push_ascii(&mut marker, " and ");
            push_usize(&mut marker, kept.salvaged);
            push_ascii(&mut marker, " error-like line(s)");
        }
        push_ascii(&mut marker, " below, with a count of the rest");
    } else if kept.diff_headers > 0 || kept.salvaged > 0 {
        push_ascii(&mut marker, ", and ");
        if kept.diff_headers > 0 {
            push_usize(&mut marker, kept.diff_headers);
            push_ascii(&mut marker, " diff header");
        }
        if kept.diff_headers > 0 && kept.salvaged > 0 {
            push_ascii(&mut marker, " and ");
        }
        if kept.salvaged > 0 {
            push_usize(&mut marker, kept.salvaged);
            push_ascii(&mut marker, " error-like");
        }
        push_ascii(&mut marker, " line(s) below");
    }
    marker.push(u16::from(b'.'));
    push_spill_recovery(&mut marker, spill_path);
    push_ascii(&mut marker, "] ...");
    marker
}

#[must_use]
pub fn compress(
    text: &[u16],
    max_chars: usize,
    head_lines: usize,
    tail_lines: usize,
    spill_path: Option<&[u16]>,
) -> Option<Vec<u16>> {
    let lines = split_lf(text);
    if lines.len() <= head_lines.saturating_add(tail_lines) {
        return compress_char_cut(text, max_chars, spill_path);
    }

    let head = &lines[..head_lines];
    // Matches `lines.slice(-tailLines)` when tail_lines > 0 and full slice `lines.slice(-0)` when 0.
    let tail_start = if tail_lines == 0 {
        0
    } else {
        lines.len().saturating_sub(tail_lines)
    };
    let tail = &lines[tail_start..];
    let middle_end = lines.len().saturating_sub(tail_lines);
    let middle = &lines[head_lines..middle_end];

    // A diff or grep shape that keeps too much to shrink the text falls back
    // to error-like lines alone.
    [true, false].into_iter().find_map(|structured| {
        let kept = keep_middle(&lines, head_lines, middle_end, structured);
        let marker = build_elision_marker(middle.len(), head_lines, tail_lines, &kept, spill_path);
        let mut parts: Vec<&[u16]> =
            Vec::with_capacity(head.len() + 1 + kept.lines.len() + tail.len());
        parts.extend_from_slice(head);
        parts.push(&marker);
        for s in &kept.lines {
            parts.push(s.as_slice());
        }
        parts.extend_from_slice(tail);
        let out = join_u16(&parts, 0x000A);
        (out.len() < text.len()).then_some(out)
    })
}

fn build_bound_marker(output_limit: usize, spill_path: Option<&[u16]>) -> Vec<u16> {
    let mut marker = Vec::with_capacity(160);
    push_ascii(
        &mut marker,
        "... [puritanical: rebound compressed output to ",
    );
    push_commas(&mut marker, output_limit);
    push_ascii(&mut marker, " chars.");
    push_spill_recovery(&mut marker, spill_path);
    push_ascii(&mut marker, "] ...");
    if marker.len() > output_limit - 2 {
        let mut truncated = safe_prefix(&marker, output_limit - 7).to_vec();
        push_ascii(&mut truncated, "] ...");
        return truncated;
    }
    marker
}

fn collect_bound_salvage(text: &[u16], output_limit: usize, marker: Vec<u16>) -> Vec<u16> {
    let mut middle: Vec<Vec<u16>> = vec![marker];
    let mut middle_joined_len = middle[0].len();
    let reserve = (output_limit / 4).min(2050);

    for line in split_lf(text) {
        if middle.len() > MAX_SALVAGED {
            break;
        }
        let Some(candidate) = salvage_line(line) else {
            continue;
        };
        if middle_joined_len + candidate.len() + 1 > output_limit.saturating_sub(reserve) {
            break;
        }
        if !middle.iter().any(|existing| existing == &candidate) {
            middle_joined_len += 1 + candidate.len();
            middle.push(candidate);
        }
    }
    let middle_refs: Vec<&[u16]> = middle.iter().map(Vec::as_slice).collect();
    join_u16(&middle_refs, 0x000A)
}

#[must_use]
pub fn bound_for_opencode(
    text: &[u16],
    spill_path: Option<&[u16]>,
    max_chars: usize,
) -> Option<Vec<u16>> {
    let output_limit = if max_chars == 0 {
        DEFAULT_MAX_CHARS
    } else {
        max_chars
    };
    if text.len() <= output_limit {
        return None;
    }
    if output_limit < 7 {
        return Some(safe_prefix(text, output_limit).to_vec());
    }

    let marker = build_bound_marker(output_limit, spill_path);
    let centre = collect_bound_salvage(text, output_limit, marker);
    let remaining = output_limit.saturating_sub(centre.len() + 2);
    let head = safe_prefix(text, remaining.div_ceil(2));
    let tail = safe_suffix(text, remaining / 2);

    let mut out = Vec::with_capacity(head.len() + centre.len() + tail.len() + 2);
    out.extend_from_slice(head);
    out.push(0x000A);
    out.extend_from_slice(&centre);
    out.push(0x000A);
    out.extend_from_slice(tail);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::{
        bound_for_opencode, compress, contains_credential, duplicate_marker, minify_json,
        salvage_line, scrub, unsafe_tool_name,
    };
    use crate::utf16::{str_from_u16_lossy, u16_from_str};

    #[test]
    fn basic_compress_and_scrub() {
        assert!(unsafe_tool_name(&u16_from_str("mcp__fs__read_file")));
        assert!(!unsafe_tool_name(&u16_from_str("Bash")));
        assert!(!contains_credential(&u16_from_str(
            "Authorization: token required"
        )));
        assert!(contains_credential(&u16_from_str(
            "Authorization: Bearer abcdefgh1234"
        )));
        assert_eq!(
            str_from_u16_lossy(&minify_json(&u16_from_str("{\n  \"a\": 1\n}")).unwrap()),
            r#"{"a":1}"#
        );
        assert!(minify_json(&u16_from_str("{\n  \"a\": 01\n}")).is_none());
        let dup = str_from_u16_lossy(&duplicate_marker(
            &u16_from_str("Bash"),
            &u16_from_str("hi\nthere"),
            false,
        ));
        assert!(dup.contains("the previous Bash result"));
        assert!(salvage_line(&u16_from_str("this error-like placeholder")).is_none());
        let big = u16_from_str(
            &(0..60)
                .map(|i| format!("line {i}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        let comp = compress(&big, 100, 3, 3, None).unwrap();
        assert!(comp.len() < big.len());
        let _ = compress(&big, 20, 5, 0, None);
        let sc = scrub(&u16_from_str("a  \n\n\n\nb"));
        assert_eq!(str_from_u16_lossy(&sc), "a\n\nb");
        let bnd = bound_for_opencode(&big, None, 120).unwrap();
        assert!(bnd.len() <= 120);
    }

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
        for mut lines in [raw, grouped.clone()] {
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
            .map(|i| format!(r#"{{"id":{i},"tags":["a","b,]"],"amount":{i}.5}}"#))
            .collect();
        let text = format!(
            r#"{{"page":1,"items":[{}],"total":300}}"#,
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
            out.starts_with(r#"{"page":1,"items":[{"id":0,"tags":["a","b,]"],"amount":0.5},"#),
            "{out}"
        );
        assert!(
            out.contains(r#"{"id":299,"tags":["a","b,]"],"amount":299.5}],"total":300}"#),
            "{out}"
        );
        assert!(!out.contains(r#""id":150,"#), "{out}");
        assert!(out.contains(r#"items elided]","#), "{out}");
        assert!(
            out.ends_with("Full output: s.txt (grep it, do not re-run)] ..."),
            "{out}"
        );
        // Under 2 records a side the cut is by characters, as before.
        let huge = format!(
            r#"[{{"a":"{0}"}},{{"a":"{0}"}},{{"a":"{0}"}}]"#,
            "x".repeat(900)
        );
        let out = str_from_u16_lossy(&compress(&u16_from_str(&huge), 500, 60, 40, None).unwrap());
        assert!(out.contains("chars from the middle."), "{out}");
        // Arrays in kept items are cut too; those inside a cut go with it.
        let inner = format!(
            "[{}]",
            (0..30).map(|i| i.to_string()).collect::<Vec<_>>().join(",")
        );
        let nested = format!("[{}]", vec![inner; 30].join(","));
        let out = str_from_u16_lossy(&compress(&u16_from_str(&nested), 300, 60, 40, None).unwrap());
        assert!(
            out.starts_with(r#"[[0,1,"[puritanical: 26 items elided]",28,29],"#),
            "{out}"
        );
        assert!(!out.contains("Full output"), "{out}");
        // Not JSON, or within the limit: no JSON cut.
        let broken = u16_from_str(&format!("[{}", "x".repeat(500)));
        let out = str_from_u16_lossy(&compress(&broken, 100, 60, 40, None).unwrap());
        assert!(out.contains("chars from the middle."), "{out}");
        assert!(compress(&u16_from_str("[1,2,3]"), 100, 60, 40, None).is_none());
    }
}
