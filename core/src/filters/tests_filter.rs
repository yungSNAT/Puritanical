#![forbid(unsafe_code)]

//! Test-runner line drops, Go verbose pruning, TAP stripping and Cargo summary compaction.

use std::collections::BTreeMap;

use super::is_ascii_digit;
use crate::compress::has_tap_directive;
use crate::utf16::{
    eq_ascii, find_ascii, is_js_whitespace, is_js_word, starts_with_ascii, starts_with_ascii_ci,
    trim_end, trim_start,
};

fn ends_with_pct_bracket(s: &[u16]) -> Option<usize> {
    let inner = s
        .strip_suffix(&[u16::from(b']')])?
        .strip_suffix(&[u16::from(b'%')])?;
    let mut k = inner.len();
    let mut digits = 0;
    while k > 0 && is_ascii_digit(inner[k - 1]) {
        k -= 1;
        digits += 1;
    }
    if digits == 0 {
        return None;
    }
    while k > 0 && is_js_whitespace(inner[k - 1]) {
        k -= 1;
    }
    k.checked_sub(1).filter(|&j| inner[j] == u16::from(b'['))
}

fn has_pytest_node_pass(body: &[u16]) -> bool {
    let Some(cc) = find_ascii(body, b"::") else {
        return false;
    };
    cc > 0
        && !body[..cc].iter().any(|&u| is_js_whitespace(u))
        && body.get(cc + 2).is_some_and(|&u| !is_js_whitespace(u))
        && body.len() >= 7
        && starts_with_ascii(&body[body.len() - 6..], b"PASSED")
        && is_js_whitespace(body[body.len() - 7])
}

fn matches_pytest_drop(l: &[u16]) -> bool {
    if !l.is_empty()
        && !is_js_whitespace(l[0])
        && let Some(pct_start) = ends_with_pct_bracket(l)
    {
        let before_pct = &l[..pct_start];
        if let Some(ws) = before_pct.iter().position(|&u| is_js_whitespace(u))
            && ws >= 4
            && eq_ascii(&before_pct[ws - 3..ws], b".py")
        {
            let mut m = ws;
            while m < before_pct.len() && is_js_whitespace(before_pct[m]) {
                m += 1;
            }
            let mid = &before_pct[m..];
            let dots = mid
                .iter()
                .take_while(|&&u| matches!(u, 0x002E | 0x0073 | 0x0078))
                .count();
            if dots > 0 && mid[dots..].iter().all(|&u| is_js_whitespace(u)) {
                return true;
            }
        }
        let body = trim_end(before_pct);
        if body.len() < before_pct.len() && has_pytest_node_pass(body) {
            return true;
        }
    }
    has_pytest_node_pass(l)
}

fn is_cargo_test_count(l: &[u16]) -> bool {
    if !starts_with_ascii(l, b"running ") {
        return false;
    }
    let k = 8 + l[8..].iter().take_while(|&&u| is_ascii_digit(u)).count();
    k > 8 && (eq_ascii(&l[k..], b" test") || eq_ascii(&l[k..], b" tests"))
}

fn matches_cargo_scaffold_drop(l: &[u16], ws: &[u16]) -> bool {
    if !l.is_empty() && is_js_whitespace(l[0]) {
        if starts_with_ascii(ws, b"Finished `") {
            return true;
        }
        if starts_with_ascii(ws, b"Running ")
            && ws.get(8).is_some_and(|&u| !is_js_whitespace(u))
            && (find_ascii(ws, b" (target/").is_some() || find_ascii(ws, b" (target\\").is_some())
        {
            return true;
        }
        if starts_with_ascii(ws, b"Doc-tests ")
            && !ws[10..].is_empty()
            && !ws[10..].iter().any(|&u| is_js_whitespace(u))
        {
            return true;
        }
    }
    is_cargo_test_count(l)
        || starts_with_ascii(l, b"test result: ok. 0 passed; 0 failed;")
        || starts_with_ascii(l, b"note: run with `RUST_BACKTRACE=1`")
}

pub(crate) fn matches_test_drop(l: &[u16]) -> bool {
    if matches_pytest_drop(l) {
        return true;
    }
    let ws = trim_start(l);
    let ticked = !ws.is_empty()
        && matches!(ws[0], 0x2713 | 0x2714 | 0x221A | 0x25B6)
        && ws.get(1).is_some_and(|&u| is_js_whitespace(u));
    let passed = starts_with_ascii(ws, b"PASS")
        && ws.get(4).is_some_and(|&u| is_js_whitespace(u))
        && !trim_start(&ws[4..]).is_empty();
    if ticked || passed {
        // A skipped or unfinished test is not a pass.
        return !has_tap_directive(ws);
    }
    if starts_with_ascii(l, b"test ")
        && l[5..]
            .iter()
            .position(|&u| is_js_whitespace(u))
            .is_some_and(|sp| sp > 0 && eq_ascii(&l[5 + sp..], b" ... ok"))
    {
        return true;
    }
    starts_with_ascii(ws, b"--- PASS: ")
        || starts_with_ascii(ws, b"# Subtest: ")
        || matches_cargo_scaffold_drop(l, ws)
}

fn go_name(s: &[u16]) -> &[u16] {
    s.split(|&u| is_js_whitespace(u)).next().unwrap_or(&[])
}

/// Tests that failed, were skipped, or ran more often than they reported:
/// `log.Fatal`, `os.Exit` or a timeout ends a run with no result line.
fn collect_go_keep_names(lines: &[Vec<u16>]) -> Vec<&[u16]> {
    // Count unmatched runs by name. A later pass cannot erase a failure or skip.
    let mut keep = BTreeMap::<_, (isize, bool)>::new();
    for l in lines {
        if starts_with_ascii(l, b"=== RUN")
            && let Some((_, name)) = parse_go_frame_header(l)
        {
            keep.entry(name).or_default().0 += 1;
            continue;
        }
        let ws = trim_start(l);
        let Some(r) = [&b"--- FAIL: "[..], b"--- SKIP: ", b"--- PASS: "]
            .iter()
            .find(|p| starts_with_ascii(ws, p))
            .map(|p| &ws[p.len()..])
        else {
            continue;
        };
        let (pending, failed_or_skipped) = keep.entry(go_name(r)).or_default();
        *pending -= 1;
        *failed_or_skipped |= !starts_with_ascii(ws, b"--- PASS: ");
    }
    // BTreeMap yields sorted names for binary search without copying the text.
    keep.into_iter()
        .filter(|(_, (pending, failed_or_skipped))| *pending > 0 || *failed_or_skipped)
        .map(|(name, _)| name)
        .collect()
}

fn parse_go_frame_header(l: &[u16]) -> Option<(bool, &[u16])> {
    if !starts_with_ascii(l, b"=== ") {
        return None;
    }
    for (tag, pause) in [
        (&b"RUN"[..], false),
        (b"PAUSE", true),
        (b"CONT", false),
        (b"NAME", false),
    ] {
        if starts_with_ascii(&l[4..], tag) {
            let k = 4 + tag.len();
            if k < l.len() && is_js_whitespace(l[k]) {
                let name = go_name(trim_start(&l[k..]));
                if !name.is_empty() {
                    return Some((pause, name));
                }
            }
            break;
        }
    }
    None
}

pub(crate) fn go_verbose(mut lines: Vec<Vec<u16>>) -> Vec<Vec<u16>> {
    if !lines
        .iter()
        .any(|l| starts_with_ascii(l, b"=== RUN") && l.get(7).is_some_and(|&u| is_js_whitespace(u)))
    {
        return lines;
    }
    let keep = collect_go_keep_names(&lines);
    let mut visible = Vec::with_capacity(lines.len());
    let mut hide = false;
    for l in &lines {
        if let Some((is_pause, name)) = parse_go_frame_header(l) {
            hide = keep.binary_search(&name).is_err();
            visible.push(!hide && !is_pause);
            continue;
        }
        let ws = trim_start(l);
        if starts_with_ascii(ws, b"--- PASS: ")
            || starts_with_ascii(ws, b"--- FAIL: ")
            || starts_with_ascii(ws, b"--- SKIP: ")
        {
            hide = false;
        }
        visible.push(!hide || has_tap_directive(ws));
    }
    // Release borrowed names before compacting the original line buffer.
    let mut visible = visible.into_iter();
    lines.retain(|_| visible.next().unwrap_or(true));
    lines
}

/// A TAP test line, passing or not, whatever follows its status.
fn is_tap_test_line(body: &[u16]) -> bool {
    let rest = if starts_with_ascii(body, b"not ") {
        &body[4..]
    } else {
        body
    };
    starts_with_ascii(rest, b"ok") && rest.get(2).is_none_or(|&u| is_js_whitespace(u))
}

fn is_tap_pass(ws: &[u16]) -> bool {
    if !starts_with_ascii(ws, b"ok ") {
        return false;
    }
    let k = 3 + ws[3..].iter().take_while(|&&u| is_ascii_digit(u)).count();
    k > 3 && starts_with_ascii(&ws[k..], b" - ") && !has_tap_directive(ws)
}

pub(crate) fn drop_tap_passes(lines: Vec<Vec<u16>>) -> Vec<Vec<u16>> {
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        let ws = trim_start(&lines[i]);
        if is_tap_pass(ws) {
            // TAP indents a test's diagnostics under its test line. A `---` at
            // the test's own depth gives no depth to tell them from other output.
            let same_depth = lines[i].len() - ws.len() + 3;
            i += 1;
            if let Some(marker) = lines
                .get(i)
                .filter(|n| n.len() > same_depth && eq_ascii(trim_start(n), b"---"))
            {
                // Only consume this test's diagnostics. A later test may have
                // its own closing marker after an interrupted block.
                let indent = marker.len() - 3;
                for (j, line) in lines.iter().enumerate().skip(i + 1) {
                    let body = trim_start(line);
                    let depth = line.len() - body.len();
                    if (!body.is_empty() && depth < indent)
                        || eq_ascii(body, b"---")
                        || is_tap_test_line(body)
                        || starts_with_ascii_ci(body, b"bail out!")
                    {
                        break;
                    }
                    if depth == indent && eq_ascii(body, b"...") {
                        i = j + 1;
                        break;
                    }
                }
            }
        } else {
            out.push(lines[i].clone());
            i += 1;
        }
    }
    out
}

fn is_four_space_word(l: &[u16]) -> bool {
    starts_with_ascii(l, b"    ") && l.len() > 4 && !l[4..].iter().any(|&u| is_js_whitespace(u))
}

pub(crate) fn compact_cargo(lines: Vec<Vec<u16>>) -> Vec<Vec<u16>> {
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        let l = &lines[i];
        if eq_ascii(l, b"failures:") && lines.get(i + 1).is_some_and(|n| is_four_space_word(n)) {
            while lines.get(i + 1).is_some_and(|n| is_four_space_word(n)) {
                i += 1;
            }
        } else if let Some(replaced) = rewrite_cargo_result_line(l) {
            out.push(replaced);
        } else {
            out.push(l.clone());
        }
        i += 1;
    }
    out
}

fn strip_zero_counters(head: &[u16]) -> Vec<u16> {
    let mut clean_head = Vec::with_capacity(head.len());
    let mut p = 0;
    while p < head.len() {
        if starts_with_ascii(&head[p..], b"; 0 ") {
            let mut q = p + 4;
            while q < head.len() && matches!(head[q], 0x0061..=0x007A | 0x0020) {
                q += 1;
            }
            if q > p + 4 && (q == head.len() || head[q] == u16::from(b';')) {
                p = q;
                continue;
            }
        }
        clean_head.push(head[p]);
        p += 1;
    }
    clean_head
}

fn rewrite_cargo_result_line(l: &[u16]) -> Option<Vec<u16>> {
    if !starts_with_ascii(l, b"test result: ") {
        return None;
    }
    let mut k = 13;
    while k < l.len() && is_js_word(l[k]) {
        k += 1;
    }
    if k == 13 || !starts_with_ascii(&l[k..], b". ") {
        return None;
    }
    let marker = b"; finished in ";
    // Match the last occurrence so `(.*?)` + `(\S+)$` handles earlier `; finished in ` text.
    let fin_pos = l
        .windows(marker.len())
        .rposition(|w| starts_with_ascii(w, marker))?;
    let time = &l[fin_pos + marker.len()..];
    if time.is_empty() || time.iter().any(|&u| is_js_whitespace(u)) {
        return None;
    }
    let mut out = strip_zero_counters(&l[..fin_pos]);
    out.push(u16::from(b' '));
    out.push(u16::from(b'('));
    out.extend_from_slice(time);
    out.push(u16::from(b')'));
    Some(out)
}

#[cfg(test)]
mod tests;
