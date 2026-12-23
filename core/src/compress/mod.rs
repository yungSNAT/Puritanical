#![forbid(unsafe_code)]

//! Port of pure output-compression functions from `hooks/puritanical-compress-output.js`.

mod credentials;
mod json;
mod keep;
#[cfg(test)]
mod keep_tests;
mod salvage;
mod scrub;

pub use credentials::contains_credential;
pub use json::{minify_json, strip_ansi};
pub use salvage::{find_salvage_match, salvage_line};
pub(crate) use scrub::has_tap_directive;
pub use scrub::scrub;

use crate::utf16::{
    find_ascii_ci, join_u16, push_ascii, push_commas, push_usize, safe_prefix, safe_suffix,
    split_lf, split_lf_iter,
};
use keep::{Kept, keep_middle};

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
        push_capped(out, line);
    }
}

/// `line`, cut to `MAX_SALVAGE_LINE` with an ellipsis when longer.
fn push_capped(out: &mut Vec<u16>, line: &[u16]) {
    if line.len() > MAX_SALVAGE_LINE {
        out.extend_from_slice(safe_prefix(line, MAX_SALVAGE_LINE - 1));
        out.push(0x2026);
    } else {
        out.extend_from_slice(line);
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

/// Names what the cut keeps below its marker.
fn push_kept(marker: &mut Vec<u16>, kept: &Kept) {
    // Flag the recovery limit without making the marker any longer.
    let suffix = if kept.salvaged == MAX_SALVAGED {
        " lines (limit)"
    } else {
        " line(s) below"
    };
    if let Some(unit) = kept.grep_unit {
        push_ascii(marker, ", and the first line of each ");
        push_ascii(marker, unit);
        if kept.salvaged > 0 {
            push_ascii(marker, " and ");
            push_usize(marker, kept.salvaged);
            push_ascii(marker, " error-like");
            push_ascii(marker, suffix);
        } else {
            push_ascii(marker, " below");
        }
        push_ascii(marker, ", with a count of the rest");
    } else if kept.diff_headers > 0 || kept.salvaged > 0 {
        push_ascii(marker, ", and ");
        if kept.diff_headers > 0 {
            push_usize(marker, kept.diff_headers);
            push_ascii(marker, " diff header");
        }
        if kept.diff_headers > 0 && kept.salvaged > 0 {
            push_ascii(marker, " and ");
        }
        if kept.salvaged > 0 {
            push_usize(marker, kept.salvaged);
            push_ascii(marker, " error-like");
        }
        push_ascii(marker, suffix);
    }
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
    push_kept(&mut marker, kept);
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
        // A marker can make a cut just over `max_chars` longer than the text.
        return compress_char_cut(text, max_chars, spill_path).filter(|out| out.len() < text.len());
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
    // to error-like lines and any file names needed to place them.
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

    for line in split_lf_iter(text) {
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
}

#[cfg(test)]
mod g3_tests {
    use super::{DEFAULT_MAX_CHARS, bound_for_opencode, duplicate_marker, is_ascii_hex};
    use crate::utf16::{str_from_u16_lossy, u16_from_str};

    fn bound(text: &str, max_chars: usize) -> Option<String> {
        bound_for_opencode(&u16_from_str(text), None, max_chars).map(|v| str_from_u16_lossy(&v))
    }

    /// Cargo build output: `before` progress lines, the `errors` lines, then
    /// `after` more progress lines.
    fn build_log(before: usize, errors: &[String], after: usize) -> String {
        let progress = |i: usize| format!("   Compiling widget_{i:02} v0.1.0");
        let mut lines: Vec<String> = (0..before).map(progress).collect();
        lines.extend(errors.iter().cloned());
        lines.extend((before..before + after).map(progress));
        lines.join("\n")
    }

    fn compile_error(i: usize) -> String {
        format!("error: cannot compile module_{i:02}")
    }

    #[test]
    fn g3_hex_digits_are_0_to_9_and_a_to_f_in_either_case() {
        for (c, hex) in [
            (b'0', true),
            (b'9', true),
            (b'A', true),
            (b'F', true),
            (b'a', true),
            (b'f', true),
            (b'/', false),
            (b':', false),
            (b'@', false),
            (b'G', false),
            (b'`', false),
            (b'g', false),
        ] {
            assert_eq!(is_ascii_hex(u16::from(c)), hex, "{}", char::from(c));
        }
    }

    #[test]
    fn g3_an_earlier_duplicate_is_named_as_earlier() {
        let out = duplicate_marker(
            &u16_from_str("Bash"),
            &u16_from_str("On branch main\nnothing to commit, working tree clean"),
            true,
        );
        assert_eq!(
            str_from_u16_lossy(&out),
            "[puritanical: output byte-identical to an earlier Bash result \u{2014} 52 chars / 2 lines, unchanged. First lines:]\nOn branch main\nnothing to commit, working tree clean"
        );
    }

    #[test]
    fn g3_text_within_the_limit_is_left_alone() {
        // A zero limit means the default of 8,000 chars.
        assert_eq!(bound(&"x".repeat(DEFAULT_MAX_CHARS), 0), None);
        assert_eq!(bound("short output", 12), None);
    }

    #[test]
    fn g3_a_zero_limit_bounds_to_the_default() {
        let text = "x".repeat(DEFAULT_MAX_CHARS + 1);
        let out = bound(&text, 0).unwrap();
        assert_eq!(out.chars().count(), DEFAULT_MAX_CHARS);
        assert!(
            out.contains("\n... [puritanical: rebound compressed output to 8,000 chars.] ...\n")
        );
    }

    #[test]
    fn g3_a_limit_under_7_keeps_only_a_prefix() {
        assert_eq!(bound("abcdefghij", 5).as_deref(), Some("abcde"));
        assert_eq!(bound("abcdefghij", 6).as_deref(), Some("abcdef"));
    }

    #[test]
    fn g3_a_marker_longer_than_the_limit_is_cut_and_closed() {
        // The full marker is 61 chars; a limit of 10 leaves room for its
        // first 3 chars and the closing "] ..." only, and none for the text.
        assert_eq!(
            bound("abcdefghijklmnop", 10).as_deref(),
            Some("\n...] ...\n")
        );
        assert_eq!(bound("abcdefghijklmnop", 7).as_deref(), Some("\n] ...\n"));
    }

    #[test]
    fn g3_salvage_keeps_12_distinct_error_lines_at_most() {
        // e00 twice (the repeat is dropped), then e01 to e13: e00 to e11 fill
        // the 12 places and e12 and e13 are left out.
        let mut errors = vec![compile_error(0), compile_error(0)];
        errors.extend((1..14).map(compile_error));
        let text = build_log(40, &errors, 40);
        let out = bound(&text, 2000).unwrap();

        let mut centre =
            vec!["... [puritanical: rebound compressed output to 2,000 chars.] ...".to_string()];
        centre.extend((0..12).map(compile_error));
        let centre = centre.join("\n");
        assert_eq!(centre.len(), 64 + 12 * 32);
        // 2,000 - (448 + 2) = 1,550 chars of text: 775 from each end.
        let expected = format!("{}\n{centre}\n{}", &text[..775], &text[text.len() - 775..]);
        assert_eq!(out, expected);
        assert_eq!(out.len(), 2000);
        assert_eq!(out.matches("module_00").count(), 1);
        assert!(!out.contains("module_12"));
        assert!(!out.contains("module_13"));
    }

    #[test]
    fn g3_salvage_stops_before_the_reserve_for_head_and_tail() {
        // Limit 200 reserves 50 chars: the 62-char marker plus 2 error lines
        // of 32 make 126, and a third would pass 150.
        let errors: Vec<String> = (0..6).map(compile_error).collect();
        let text = build_log(40, &errors, 40);
        let out = bound(&text, 200).unwrap();

        let centre = [
            "... [puritanical: rebound compressed output to 200 chars.] ...".to_string(),
            compile_error(0),
            compile_error(1),
        ]
        .join("\n");
        assert_eq!(centre.len(), 126);
        // 200 - (126 + 2) = 72 chars of text: 36 from each end.
        let expected = format!("{}\n{centre}\n{}", &text[..36], &text[text.len() - 36..]);
        assert_eq!(out, expected);
        assert!(!out.contains("module_02"));
    }
}
