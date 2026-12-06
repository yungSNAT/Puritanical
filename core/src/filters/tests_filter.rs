#![forbid(unsafe_code)]

//! Test-runner line drops, Go verbose pruning, TAP stripping and Cargo summary compaction.

use super::is_ascii_digit;
use crate::utf16::{
    eq_ascii, find_ascii, is_js_whitespace, is_js_word, starts_with_ascii, trim_end, trim_start,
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
    if starts_with_ascii(l, b"running ") {
        let mut k = 8;
        while k < l.len() && is_ascii_digit(l[k]) {
            k += 1;
        }
        if k > 8 && (eq_ascii(&l[k..], b" test") || eq_ascii(&l[k..], b" tests")) {
            return true;
        }
    }
    starts_with_ascii(l, b"test result: ok. 0 passed; 0 failed;")
        || starts_with_ascii(l, b"note: run with `RUST_BACKTRACE=1`")
}

pub(crate) fn matches_test_drop(l: &[u16]) -> bool {
    if matches_pytest_drop(l) {
        return true;
    }
    let ws = trim_start(l);
    if !ws.is_empty()
        && matches!(ws[0], 0x2713 | 0x2714 | 0x221A | 0x25B6)
        && ws.get(1).is_some_and(|&u| is_js_whitespace(u))
    {
        return true;
    }
    if starts_with_ascii(ws, b"PASS") && ws.get(4).is_some_and(|&u| is_js_whitespace(u)) {
        let after = trim_start(&ws[4..]);
        if !after.is_empty() && !is_js_whitespace(after[0]) {
            return true;
        }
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

fn collect_go_keep_names(lines: &[Vec<u16>]) -> Vec<Vec<u16>> {
    let mut keep: Vec<Vec<u16>> = Vec::new();
    for l in lines {
        let ws = trim_start(l);
        let rest = starts_with_ascii(ws, b"--- FAIL: ")
            .then(|| &ws[10..])
            .or_else(|| starts_with_ascii(ws, b"--- SKIP: ").then(|| &ws[10..]));
        if let Some(r) = rest {
            let name: Vec<u16> = r
                .iter()
                .copied()
                .take_while(|&u| !is_js_whitespace(u))
                .collect();
            if !name.is_empty() && !keep.iter().any(|k| k == &name) {
                keep.push(name);
            }
        }
    }
    keep
}

fn parse_go_frame_header(l: &[u16]) -> Option<(bool, Vec<u16>)> {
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
                let name: Vec<u16> = trim_start(&l[k..])
                    .iter()
                    .copied()
                    .take_while(|&u| !is_js_whitespace(u))
                    .collect();
                if !name.is_empty() {
                    return Some((pause, name));
                }
            }
            break;
        }
    }
    None
}

pub(crate) fn go_verbose(lines: Vec<Vec<u16>>) -> Vec<Vec<u16>> {
    if !lines
        .iter()
        .any(|l| starts_with_ascii(l, b"=== RUN") && l.get(7).is_some_and(|&u| is_js_whitespace(u)))
    {
        return lines;
    }
    let keep = collect_go_keep_names(&lines);
    let mut out = Vec::with_capacity(lines.len());
    let mut cur: Option<Vec<u16>> = None;
    for l in lines {
        if let Some((is_pause, name)) = parse_go_frame_header(&l) {
            let kept = keep.iter().any(|k| k == &name);
            cur = Some(name);
            if kept && !is_pause {
                out.push(l);
            }
            continue;
        }
        let ws = trim_start(&l);
        if starts_with_ascii(ws, b"--- PASS: ")
            || starts_with_ascii(ws, b"--- FAIL: ")
            || starts_with_ascii(ws, b"--- SKIP: ")
        {
            cur = None;
        } else if cur.as_ref().is_some_and(|c| !keep.iter().any(|k| k == c)) {
            continue;
        }
        out.push(l);
    }
    out
}

pub(crate) fn drop_tap_passes(lines: Vec<Vec<u16>>) -> Vec<Vec<u16>> {
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        let ws = trim_start(&lines[i]);
        let is_ok = starts_with_ascii(ws, b"ok ") && {
            let k = 3 + ws[3..].iter().take_while(|&&u| is_ascii_digit(u)).count();
            k > 3 && starts_with_ascii(&ws[k..], b" - ")
        };
        if is_ok {
            if lines
                .get(i + 1)
                .is_some_and(|n| eq_ascii(trim_start(n), b"---"))
            {
                let mut j = i + 2;
                while j < lines.len() && !eq_ascii(trim_start(&lines[j]), b"...") {
                    j += 1;
                }
                i = j + 1;
            } else {
                i += 1;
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
mod tests {
    use super::{
        compact_cargo, drop_tap_passes, ends_with_pct_bracket, go_verbose, matches_test_drop,
        parse_go_frame_header, rewrite_cargo_result_line,
    };
    use crate::utf16::{str_from_u16_lossy, u16_from_str};

    fn lines(input: &[&str]) -> Vec<Vec<u16>> {
        input.iter().copied().map(u16_from_str).collect()
    }

    fn text(out: &[Vec<u16>]) -> Vec<String> {
        out.iter()
            .map(Vec::as_slice)
            .map(str_from_u16_lossy)
            .collect()
    }

    #[test]
    fn passing_test_lines_are_dropped_and_failures_kept() {
        let cases: &[(&str, bool)] = &[
            (
                "tests/test_api.py ....s.x                                    [ 42%]",
                true,
            ),
            (
                "tests/test_api.py ..F.                                       [ 50%]",
                false,
            ),
            (
                "tests/test_api.py::test_login PASSED                           [ 25%]",
                true,
            ),
            (
                "tests/test_api.py::test_logout FAILED                          [ 50%]",
                false,
            ),
            ("tests/test_api.py::test_signup PASSED", true),
            ("  \u{2713} renders the login form (12 ms)", true),
            ("\u{2714} parses config", true),
            ("PASS  src/app.test.js", true),
            ("PASS    ", false),
            ("FAIL  src/auth.test.js", false),
            ("test parser::tests::parses_empty_input ... ok", true),
            ("test parser::tests::rejects_bad_input ... FAILED", false),
            ("    --- PASS: TestParse/empty (0.00s)", true),
            ("# Subtest: parses config", true),
            (
                "    Finished `test` profile [unoptimized + debuginfo] target(s) in 1.52s",
                true,
            ),
            (
                "     Running unittests src/lib.rs (target/debug/deps/widget-1a2b3c4d5e6f7a8b)",
                true,
            ),
            (
                "     Running unittests src\\lib.rs (target\\debug\\deps\\widget-1a2b3c4d5e6f7a8b.exe)",
                true,
            ),
            ("     Running `target/debug/widget`", false),
            ("   Doc-tests widget", true),
            ("   Doc-tests my crate", false),
            ("running 12 tests", true),
            ("running 1 test", true),
            ("running tests in parallel", false),
            (
                "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s",
                true,
            ),
            (
                "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace",
                true,
            ),
        ];
        for &(line, dropped) in cases {
            assert_eq!(
                matches_test_drop(&u16_from_str(line)),
                dropped,
                "line: {line:?}"
            );
        }
    }

    #[test]
    fn percent_bracket_needs_digits_and_an_opening_bracket() {
        assert_eq!(
            ends_with_pct_bracket(&u16_from_str("tests/a.py .. [100%]")),
            Some(14)
        );
        assert_eq!(ends_with_pct_bracket(&u16_from_str("[%]")), None);
        assert_eq!(ends_with_pct_bracket(&u16_from_str("50%")), None);
    }

    #[test]
    fn percent_bracket_with_nothing_before_the_digits_is_no_match() {
        for line in ["50%]", "5%]", " 50%]", "x50%]", "%]"] {
            assert_eq!(ends_with_pct_bracket(&u16_from_str(line)), None, "{line}");
        }
        assert_eq!(ends_with_pct_bracket(&u16_from_str("[ 50%]")), Some(0));
    }

    #[test]
    fn go_verbose_keeps_only_failed_and_skipped_tests() {
        let out = go_verbose(lines(&[
            "=== RUN   TestParse",
            "=== RUN   TestParse/empty",
            "=== PAUSE TestParse/empty",
            "=== RUN   TestParse/unicode",
            "    parse_test.go:42: got \"a\", want \"b\"",
            "=== CONT  TestParse/empty",
            "=== RUN   TestFormat",
            "    format_test.go:10: formatting widget",
            "--- FAIL: TestParse (0.00s)",
            "    --- FAIL: TestParse/unicode (0.00s)",
            "    --- PASS: TestParse/empty (0.00s)",
            "--- PASS: TestFormat (0.00s)",
            "=== RUN   TestSlow",
            "    slow_test.go:8: skipping in short mode",
            "--- SKIP: TestSlow (0.00s)",
            "FAIL",
            "FAIL\texample.com/widget\t0.012s",
        ]));
        assert_eq!(
            text(&out),
            [
                "=== RUN   TestParse",
                "=== RUN   TestParse/unicode",
                "    parse_test.go:42: got \"a\", want \"b\"",
                "--- FAIL: TestParse (0.00s)",
                "    --- FAIL: TestParse/unicode (0.00s)",
                "    --- PASS: TestParse/empty (0.00s)",
                "--- PASS: TestFormat (0.00s)",
                "=== RUN   TestSlow",
                "    slow_test.go:8: skipping in short mode",
                "--- SKIP: TestSlow (0.00s)",
                "FAIL",
                "FAIL\texample.com/widget\t0.012s",
            ]
        );
    }

    #[test]
    fn go_verbose_leaves_non_verbose_output_alone() {
        let input = ["ok  \texample.com/widget\t0.012s", "=== RUN"];
        assert_eq!(text(&go_verbose(lines(&input))), input);
    }

    #[test]
    fn go_frame_headers_need_a_tag_and_a_name() {
        let parse = |l: &str| {
            parse_go_frame_header(&u16_from_str(l)).map(|(p, n)| (p, str_from_u16_lossy(&n)))
        };
        assert_eq!(
            parse("=== PAUSE TestParse/empty"),
            Some((true, "TestParse/empty".to_owned()))
        );
        assert_eq!(
            parse("=== NAME  TestFormat"),
            Some((false, "TestFormat".to_owned()))
        );
        assert_eq!(parse("=== RUN"), None);
        assert_eq!(parse("=== RUN   "), None);
        assert_eq!(parse("=== DONE TestFormat"), None);
        assert_eq!(parse("--- FAIL: TestFormat (0.00s)"), None);
    }

    #[test]
    fn tap_passes_and_their_yaml_blocks_are_dropped() {
        let out = drop_tap_passes(lines(&[
            "TAP version 13",
            "# Subtest: parses config",
            "ok 1 - parses config",
            "  ---",
            "  duration_ms: 1.2",
            "  ...",
            "# Subtest: rejects bad input",
            "not ok 2 - rejects bad input",
            "  ---",
            "  duration_ms: 0.8",
            "  failureType: 'testCodeFailure'",
            "  ...",
            "ok 3 - formats output",
            "1..3",
            "# tests 3",
        ]));
        assert_eq!(
            text(&out),
            [
                "TAP version 13",
                "# Subtest: parses config",
                "# Subtest: rejects bad input",
                "not ok 2 - rejects bad input",
                "  ---",
                "  duration_ms: 0.8",
                "  failureType: 'testCodeFailure'",
                "  ...",
                "1..3",
                "# tests 3",
            ]
        );
    }

    #[test]
    fn cargo_failure_list_and_zero_counters_are_dropped() {
        let out = compact_cargo(lines(&[
            "failures:",
            "",
            "---- tests::rejects_bad_input stdout ----",
            "thread 'tests::rejects_bad_input' panicked at src/lib.rs:42:9:",
            "assertion `left == right` failed",
            "",
            "failures:",
            "    tests::rejects_bad_input",
            "    tests::rejects_empty",
            "",
            "test result: FAILED. 10 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s",
        ]));
        assert_eq!(
            text(&out),
            [
                "failures:",
                "",
                "---- tests::rejects_bad_input stdout ----",
                "thread 'tests::rejects_bad_input' panicked at src/lib.rs:42:9:",
                "assertion `left == right` failed",
                "",
                "",
                "test result: FAILED. 10 passed; 2 failed (0.03s)",
            ]
        );
    }

    #[test]
    fn r_go_verbose_keeps_a_test_that_failed_on_each_run() {
        let input = [
            "=== RUN   TestRetry",
            "    retry_test.go:15: dial tcp 127.0.0.1:9000: connection refused",
            "--- FAIL: TestRetry (0.01s)",
            "=== RUN   TestRetry",
            "    retry_test.go:15: dial tcp 127.0.0.1:9000: connection refused",
            "--- FAIL: TestRetry (0.01s)",
            "=== RUN   TestHealth",
            "--- PASS: TestHealth (0.00s)",
            "FAIL",
        ];
        let out = go_verbose(lines(&input));
        let mut expected = input.to_vec();
        expected.remove(6);
        assert_eq!(text(&out), expected);
    }

    #[test]
    fn r_zero_counters_without_a_following_semicolon_are_kept() {
        let out = rewrite_cargo_result_line(&u16_from_str(
            "test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured, 1 skipped; finished in 0.05s",
        ))
        .map(|v| str_from_u16_lossy(&v));
        assert_eq!(
            out.as_deref(),
            Some("test result: ok. 7 passed; 0 measured, 1 skipped (0.05s)")
        );
    }

    #[test]
    fn malformed_cargo_result_lines_are_not_rewritten() {
        for line in [
            "test result: ok, 3 passed",
            "test result: ok. 3 passed; 0 failed",
            "test result: ok. 3 passed; 0 failed; finished in ",
            "test result: ok. 3 passed; 0 failed; finished in 0.01 s",
        ] {
            assert_eq!(
                rewrite_cargo_result_line(&u16_from_str(line)),
                None,
                "line: {line:?}"
            );
        }
    }
}
