//! Boundary inputs for the test-runner filters: one character either side of each rule.

use super::{compact_cargo, drop_tap_passes, go_verbose, matches_test_drop};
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
fn near_miss_pass_lines_are_kept() {
    for line in [
        // A pytest node id needs a file before its `::`.
        "::test_login PASSED",
        // ... and a test name after it.
        "a:: PASSED",
        // A progress line with no result characters.
        "tests/test_api.py                                            [ 50%]",
        // A PASSED node with no gap before the percentage.
        "tests/test_api.py::test_login PASSED[ 25%]",
        // Cargo prints no count-less `running` line or nameless test.
        "running  tests",
        "test  ... ok",
    ] {
        assert!(!matches_test_drop(&u16_from_str(line)), "line: {line:?}");
    }
}

#[test]
fn output_without_a_go_run_line_is_left_alone() {
    let input = ["=== CONT  TestParse", "    log line"];
    assert_eq!(text(&go_verbose(lines(&input))), input);
}

#[test]
fn tap_pass_needs_a_test_number() {
    let input = ["ok  - parses config"];
    assert_eq!(text(&drop_tap_passes(lines(&input))), input);
}

#[test]
fn cargo_failure_list_needs_four_space_names() {
    for name in ["  tests::rejects_empty", "tests::rejects_empty", "    "] {
        let input = ["failures:", name];
        assert_eq!(text(&compact_cargo(lines(&input))), input, "name: {name:?}");
    }
}

#[test]
fn malformed_cargo_result_lines_are_kept() {
    for (line, expected) in [
        ("test result: ok", "test result: ok"),
        (
            "test result: . 3 passed; finished in 0.01s",
            "test result: . 3 passed; finished in 0.01s",
        ),
        // A counter with no name is not a zero counter.
        (
            "test result: ok. 1 passed; 0 ; finished in 0.01s",
            "test result: ok. 1 passed; 0  (0.01s)",
        ),
    ] {
        assert_eq!(
            text(&compact_cargo(lines(&[line]))),
            [expected],
            "line: {line:?}"
        );
    }
}
