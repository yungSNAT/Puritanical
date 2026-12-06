use super::{collapse_blank_and_trim_newlines, compact_ls, compact_wc, group_grep, parse_ls_row};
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
fn ls_la_names_the_main_owner_once_and_marks_the_others() {
    let out = compact_ls(
        lines(&[
            "total 24",
            "drwxr-xr-x  4 alice staff  128 Mar  3 09:15 .",
            "drwxr-xr-x 12 alice staff  384 Mar  1 18:02 ..",
            "-rw-r--r--  1 alice staff 1024 Mar  3 09:15 README.md",
            "-rwxr-xr-x@ 1 alice staff 2048 Feb 28  2025 build.sh",
            "lrwxr-xr-x  1 alice staff    8 Mar  2 11:40 latest -> build.sh",
            "drwxr-xr-x  3 bob   staff   96 Mar  3 09:15 src",
        ]),
        false,
        None,
    );
    assert_eq!(
        text(&out),
        [
            "(owner alice:staff unless shown)",
            "755 ./",
            "644 1024 README.md",
            "755@ 2048 build.sh",
            "755 8 latest -> build.sh",
            "755 bob:staff src/",
        ]
    );
}

#[test]
fn ls_device_files_keep_type_major_minor_and_full_iso_dates() {
    let out = compact_ls(
        lines(&[
            "crw-rw-rw- 1 root root 1, 3 2026-03-01 18:02:11.123456789 +1000 null",
            "brw-rw---- 1 root disk 8, 0 2026-03-01 18:02:10.000000000 +1000 sda",
            "srw-rw-rw- 1 root root 0 2026-03-01 18:02:09.500000000 +1000 log",
            "drwxrwxrwt 2 root root 40 2026-03-01 18:02:00.000000000 +1000 shm",
        ]),
        true,
        None,
    );
    assert_eq!(
        text(&out),
        [
            "(owner root:root unless shown)",
            "c666 1, 3 2026-03-01 18:02:11.123456789 +1000 null",
            "b660 8, 0 root:disk 2026-03-01 18:02:10.000000000 +1000 sda",
            "s666 0 2026-03-01 18:02:09.500000000 +1000 log",
            "1777 2026-03-01 18:02:00.000000000 +1000 shm/",
        ]
    );
}

#[test]
fn ls_by_the_current_user_drops_the_owner_line_and_keeps_errors() {
    let me = u16_from_str("alice");
    let out = compact_ls(
        lines(&[
            "ls: cannot access 'missing.txt': No such file or directory",
            "total 8",
            "-rw-r--r--. 1 alice alice  220 Mar  3 09:15 notes.txt",
            "-rw-rw-r--+ 1 alice alice 4096 Jan 12  2025 shared.txt",
            "-rwsr-xr-x  1 alice alice 1.5K Mar  1 18:02 helper",
        ]),
        true,
        Some(me.as_slice()),
    );
    assert_eq!(
        text(&out),
        [
            "ls: cannot access 'missing.txt': No such file or directory",
            "644 220 Mar 3 09:15 notes.txt",
            "664+ 4096 Jan 12 2025 shared.txt",
            "4755 1.5K Mar 1 18:02 helper",
        ]
    );
}

/// Each bad row next to a row that differs only in the field it names, so
/// the bad one fails at that field's check and no earlier one.
fn assert_rejected_at(pairs: &[(&str, &str)]) {
    for &(bad, good) in pairs {
        assert!(
            parse_ls_row(&u16_from_str(good)).is_some(),
            "line: {good:?}"
        );
        assert!(parse_ls_row(&u16_from_str(bad)).is_none(), "line: {bad:?}");
    }
}

#[test]
fn ls_rows_with_a_malformed_field_are_not_parsed() {
    assert_rejected_at(&[
        (
            "-rw-r--r--1 alice staff 10 Mar  3 09:15 a",
            "-rw-r--r-- 1 alice staff 10 Mar  3 09:15 a",
        ),
        (
            "drwxr-xr-x  x alice staff 64 Mar  3 09:15 dir",
            "drwxr-xr-x  2 alice staff 64 Mar  3 09:15 dir",
        ),
        (
            "-rw-r--r--  1 alice staff big Mar  3 09:15 a",
            "-rw-r--r--  1 alice staff 10 Mar  3 09:15 a",
        ),
        (
            "-rw-r--r--  1 alice staff 8,x Mar  3 09:15 a",
            "-rw-r--r--  1 alice staff 8,1 Mar  3 09:15 a",
        ),
        (
            "-rw-r--r--  1 alice staff 10 yesterday a",
            "-rw-r--r--  1 alice staff 10 Mar  3 09:15 a",
        ),
        (
            "-rw-r--r--  1 alice staff 10 Mar xx 09:15 a",
            "-rw-r--r--  1 alice staff 10 Mar  3 09:15 a",
        ),
        (
            "-rw-r--r--  1 alice staff 10 Mar  3 123 a",
            "-rw-r--r--  1 alice staff 10 Mar  3 2025 a",
        ),
    ]);
}

#[test]
fn r_ls_by_one_other_owner_names_them_without_unless_shown() {
    let out = compact_ls(
        lines(&[
            "total 8",
            "-rw-r--r--  1 carol devs  512 Mar  4 10:00 plan.md",
            "drwxr-xr-x  2 carol devs   64 Mar  4 10:00 docs",
        ]),
        false,
        None,
    );
    assert_eq!(
        text(&out),
        ["(owner carol:devs)", "644 512 plan.md", "755 docs/"]
    );
}

#[test]
fn r_ls_without_entries_has_no_owner_line() {
    let out = compact_ls(
        lines(&[
            "ls: cannot open directory 'vault': Permission denied",
            "total 0",
        ]),
        false,
        None,
    );
    assert_eq!(
        text(&out),
        ["ls: cannot open directory 'vault': Permission denied"]
    );
}

#[test]
fn r_ls_rows_need_a_known_type_letter() {
    assert_rejected_at(&[
        (
            "?rw-r--r--  1 alice staff 10 Mar  3 09:15 a",
            "-rw-r--r--  1 alice staff 10 Mar  3 09:15 a",
        ),
        (
            "Mrw-r--r--  1 alice staff 10 Mar  3 09:15 a",
            "srw-r--r--  1 alice staff 10 Mar  3 09:15 a",
        ),
    ]);
}

#[test]
fn wc_lists_a_shared_directory_once() {
    let out = compact_wc(lines(&[
        "  120 src/main.rs",
        "   45 src/lib.rs",
        "  165 total",
    ]));
    assert_eq!(
        text(&out),
        ["src/", "120 main.rs", "45 lib.rs", "165 total"]
    );
}

#[test]
fn wc_keeps_paths_from_mixed_directories_and_single_files() {
    let nested = compact_wc(lines(&["  10 src/a.rs", "  20 src/sub/b.rs", "  30 total"]));
    assert_eq!(
        text(&nested),
        ["10 src/a.rs", "20 src/sub/b.rs", "30 total"]
    );
    let single = compact_wc(lines(&["  42 notes.txt", ""]));
    assert_eq!(text(&single), ["42 notes.txt", ""]);
    let flat = compact_wc(lines(&["  3 a.txt", "  4 b.txt", "  7 total"]));
    assert_eq!(text(&flat), ["3 a.txt", "4 b.txt", "7 total"]);
}

#[test]
fn grep_matches_and_context_group_under_their_file() {
    let out = group_grep(lines(&[
        "src/lib.rs-11-// helpers",
        "src/lib.rs:12:fn parse(input: &str) -> Ast {",
        "src/lib.rs-13-    let tokens = lex(input);",
        "src/lib.rs:14:    parse_tokens(&tokens)",
        "--",
        "src/main.rs:3:use widget::parse;",
        "src/main.rs-4-",
        "src/main.rs-notes",
        "grep: build: Is a directory",
    ]));
    assert_eq!(
        text(&out),
        [
            "src/lib.rs-11-// helpers",
            "src/lib.rs",
            "12:fn parse(input: &str) -> Ast {",
            "13-    let tokens = lex(input);",
            "14:    parse_tokens(&tokens)",
            "--",
            "src/main.rs",
            "3:use widget::parse;",
            "4-",
            "src/main.rs-notes",
            "grep: build: Is a directory",
        ]
    );
}

#[test]
fn blank_runs_collapse_to_one_empty_line_and_ends_are_trimmed() {
    let out = collapse_blank_and_trim_newlines(&u16_from_str("\n\nfirst\n\n\n\nsecond\n\n\n"));
    assert_eq!(str_from_u16_lossy(&out), "first\n\nsecond");
}
