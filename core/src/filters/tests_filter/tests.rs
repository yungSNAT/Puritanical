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
        ("::test_login PASSED", false),
        ("a:: PASSED", false),
        ("tests/test_api.py    [ 50%]", false),
        ("tests/test_api.py::test_login PASSED[ 25%]", false),
        ("  \u{2713} renders the login form (12 ms)", true),
        ("\u{2714} parses config", true),
        ("PASS  src/app.test.js", true),
        ("PASS    ", false),
        ("FAIL  src/auth.test.js", false),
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
fn runner_progress_lines_are_dropped_and_failures_kept() {
    let cases: &[(&str, bool)] = &[
        ("test parser::tests::parses_empty_input ... ok", true),
        ("test  ... ok", false),
        ("test parser::tests::rejects_bad_input ... FAILED", false),
        ("    --- PASS: TestParse/empty (0.00s)", true),
        ("\u{2714} parses config (0.08ms)", true),
        ("\u{2714} exports a ledger (0.08ms) # TODO", false),
        ("PASS src/ledger.test.ts", true),
        ("PASS src/ledger.test.ts # SKIP", false),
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
        ("running  tests", false),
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
fn r_go_verbose_keeps_a_test_that_never_finished() {
    // `go test -v ./...` (go1.27.4) where `TestBoot` calls `log.Fatal`, and
    // another package has a `TestOK` too.
    let input = [
        "=== RUN   TestOK",
        "--- PASS: TestOK (0.00s)",
        "=== RUN   TestBoot",
        "    app_test.go:11: starting",
        "2026/12/06 21:53:43 open config.toml: no such file or directory",
        "FAIL\texample.com/m/app\t0.027s",
        "=== RUN   TestOK",
        "    lib_test.go:5: fine",
        "--- PASS: TestOK (0.00s)",
        "PASS",
        "ok  \texample.com/m/lib\t0.021s",
        "FAIL",
    ];
    let mut expected = input.to_vec();
    expected.drain(6..8);
    expected.remove(0);
    assert_eq!(text(&go_verbose(lines(&input))), expected);
    // A test of the same name that crashed in one package and passed in
    // another keeps both runs.
    let same_name = [
        "=== RUN   TestOK",
        "2026/12/06 21:53:43 open config.toml: no such file or directory",
        "FAIL\texample.com/m/app\t0.027s",
        "=== RUN   TestOK",
        "--- PASS: TestOK (0.00s)",
        "ok  \texample.com/m/lib\t0.021s",
    ];
    assert_eq!(text(&go_verbose(lines(&same_name))), same_name);
}

#[test]
fn go_exceptions_stay_unique_and_sorted_without_reordering_the_log() {
    let input = [
        "=== RUN   TestZ",
        "--- SKIP: TestZ (0.00s)",
        "=== RUN   TestA/猫",
        "--- FAIL: TestA/猫 (0.01s)",
        "=== RUN   TestZ",
        "--- PASS: TestZ (0.00s)",
        "=== RUN   TestM",
        "=== RUN   TestB",
        "    hidden passing detail",
        "--- PASS: TestB (0.00s)",
    ];
    let log = lines(&input);
    let keep = super::collect_go_keep_names(&log);
    assert_eq!(
        keep.into_iter().map(str_from_u16_lossy).collect::<Vec<_>>(),
        ["TestA/猫", "TestM", "TestZ"]
    );
    let mut expected = input.to_vec();
    expected.drain(7..9);
    assert_eq!(text(&go_verbose(lines(&input))), expected);
}

#[test]
fn r_a_tap_block_that_never_closes_is_kept() {
    let input = [
        "ok 1 - parses config",
        "  ---",
        "  duration_ms: 1.2",
        "Error: boom",
    ];
    assert_eq!(text(&drop_tap_passes(lines(&input))), input[1..]);
}

#[test]
fn tap_diagnostics_can_contain_blank_lines_and_indented_markers() {
    let input = [
        "ok 1 - first",
        "  ---",
        "  not okay: false",
        "  message: |",
        "    first",
        "",
        "    ...",
        "    last",
        "  ...",
        "not ok 2 - second",
    ];
    assert_eq!(text(&drop_tap_passes(lines(&input))), input[9..]);
}

#[test]
fn tap_block_at_the_test_line_depth_is_kept() {
    for (test, pad) in [("ok 1 - first", ""), ("    ok 1 - nested", "    ")] {
        let input = [
            test.to_string(),
            format!("{pad}---"),
            format!("{pad}duration_ms: 1"),
            format!("{pad}panic: runtime error"),
            format!("{pad}..."),
            format!("{pad}ok 2 - second"),
        ];
        let input: Vec<&str> = input.iter().map(String::as_str).collect();
        assert_eq!(text(&drop_tap_passes(lines(&input))), input[1..5]);
    }
    // A block shallower than its test line belongs to something else.
    let input = ["    ok 1 - nested", "  ---", "  duration_ms: 1", "  ..."];
    assert_eq!(text(&drop_tap_passes(lines(&input))), input[1..]);
}

#[test]
fn tap_pass_cannot_consume_the_next_failure() {
    for boundary in [
        "not ok 2 - fails",
        "    not ok - nested",
        "  Bail out! stopped",
        "  bail out! stopped",
        "  not ok\t2 - tabbed",
        "  ---",
        "  ok 2 - next",
        "  ok",
        "  not ok",
        "Error: interrupted",
    ] {
        let input = [
            "ok 1 - first",
            "  ---",
            "  duration_ms: 1",
            boundary,
            "  message: still needed",
            "  ...",
        ];
        let out = drop_tap_passes(lines(&input));
        assert_eq!(out[0], u16_from_str("  ---"));
        assert_eq!(out[out.len() - 2], u16_from_str(input[4]));
        if !boundary.starts_with("  ok ") {
            assert_eq!(text(&out), input[1..]);
        }
    }
}

#[test]
fn tap_skip_and_todo_lines_are_kept() {
    let input = [
        "ok 1 - first",
        "ok 2 - second # SKIP no database",
        "ok 3 - third #SKIP",
        "ok 4 - fourth #  Skipped",
        "ok 5 - fifth # todo not written",
        "  ---",
        "  duration_ms: 1",
        "  ...",
    ];
    assert_eq!(text(&drop_tap_passes(lines(&input))), input[1..]);
}

#[test]
fn node_custom_todo_reasons_survive_even_when_they_contain_a_duration() {
    for (line, dropped) in [
        ("  \u{2714} name (0.08ms) # needs a fixture", false),
        ("\u{2714} delay (5ms) # comments (0.08ms)", false),
        ("\u{2714} retry (0.08ms) # flaky (50ms) on Windows", false),
        ("\u{2714} exports issue #123 (0.08ms)", true),
        ("\u{2714} parses # comments (0.08ms)", true),
        ("\u{2714} name # needs a fixture", false),
    ] {
        assert_eq!(matches_test_drop(&u16_from_str(line)), dropped, "{line:?}");
    }
}

#[test]
fn passing_go_frame_keeps_nested_test_directives() {
    let input = [
        "=== RUN   TestPartial",
        "    ordinary log",
        "    ok 3 - item # TODO integration",
        "    ok 4 - second # SKIP unavailable",
        "    more noise",
        "--- PASS: TestPartial (0.00s)",
    ];
    assert_eq!(
        text(&go_verbose(lines(&input))),
        [input[2], input[3], input[5]]
    );
}

#[test]
fn go_verbose_leaves_non_verbose_output_alone() {
    let input = ["ok  \texample.com/widget\t0.012s", "=== RUN"];
    assert_eq!(text(&go_verbose(lines(&input))), input);
    let input = ["=== CONT  TestParse", "    log line"];
    assert_eq!(text(&go_verbose(lines(&input))), input);
}

#[test]
fn go_frame_headers_need_a_tag_and_a_name() {
    let parse =
        |l: &str| parse_go_frame_header(&u16_from_str(l)).map(|(p, n)| (p, str_from_u16_lossy(n)));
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
        "ok  - parses config",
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
            "ok  - parses config",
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
fn cargo_failure_list_needs_four_space_names() {
    for name in ["  tests::rejects_empty", "tests::rejects_empty", "    "] {
        let input = ["failures:", name];
        assert_eq!(text(&compact_cargo(lines(&input))), input, "name: {name:?}");
    }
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
fn nameless_zero_counter_is_kept() {
    let input = ["test result: ok. 1 passed; 0 ; finished in 0.01s"];
    assert_eq!(
        text(&compact_cargo(lines(&input))),
        ["test result: ok. 1 passed; 0  (0.01s)"]
    );
}

#[test]
fn malformed_cargo_result_lines_are_not_rewritten() {
    for line in [
        "test result: ok",
        "test result: . 3 passed; finished in 0.01s",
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

#[test]
fn failure_marks_followed_by_a_space_are_kept() {
    let out = crate::filters::filter_command(
        &u16_from_str("npm test"),
        &u16_from_str("\u{2713} saves a draft\n\u{2715} rejects a blank title\n\u{d7} renders\n"),
        None,
    )
    .map(|v| str_from_u16_lossy(&v));
    assert_eq!(
        out.as_deref(),
        Some("\u{2715} rejects a blank title\n\u{d7} renders")
    );
}
