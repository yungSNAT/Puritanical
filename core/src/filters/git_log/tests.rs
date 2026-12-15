use super::compact_git_log;
use crate::utf16::{str_from_u16_lossy, u16_from_str};

fn run(lines: &[&str]) -> Vec<String> {
    compact_git_log(lines.iter().copied().map(u16_from_str).collect())
        .iter()
        .map(Vec::as_slice)
        .map(str_from_u16_lossy)
        .collect()
}

#[test]
fn log_of_several_authors_caps_long_bodies() {
    let out = run(&[
        "commit 0123456789abcdef0123456789abcdef01234567 (HEAD -> main, origin/main)",
        "Merge: 1a2b3c4 5d6e7f8",
        "Author: Avery Example <avery@example.com>",
        "Date:   Tue Nov 17 09:15:02 2026 +1100",
        "",
        "    Merge branch 'feature/search'",
        "",
        "commit 1111111111111111111111111111111111111111",
        "Author: Blake Sample <blake@example.org>",
        "Date:   Mon Nov 2 18:04:59 2026 -0500",
        "",
        "    Add search index",
        "",
        "    First body line.",
        "    Second body line.",
        "    Third body line.",
        "    Fourth body line.",
        "    Fifth body line.",
        "",
        "commit 2222222222222222222222222222222222222222",
        "Author: Avery Example <avery@example.com>",
        "Date:   Sun Oct 25 07:00:00 2026 +0000",
        "",
        "    Fix typo",
    ]);
    assert_eq!(
        out,
        [
            "0123456789 (HEAD -> main, origin/main) merge 1a2b3c4 5d6e7f8 Merge branch 'feature/search' (2026-11-17 Avery Example)",
            "1111111111 Add search index (2026-11-02 Blake Sample)",
            "  First body line.",
            "  Second body line.",
            "  Third body line.",
            "  [+2 lines]",
            "2222222222 Fix typo (2026-10-25 Avery Example)",
        ]
    );
}

#[test]
fn capped_bodies_keep_their_trailers() {
    let out = run(&[
        "commit 1111111111111111111111111111111111111111",
        "Author: Blake Sample <blake@example.org>",
        "Date:   Mon Nov 2 18:04:59 2026 -0500",
        "",
        "    Add search index",
        "",
        "    First body line.",
        "    Second body line.",
        "    Third body line.",
        "    Fourth body line.",
        "    Fifth body line.",
        "",
        "    Fixes: #12",
        "    BREAKING CHANGE: remove legacy flags",
        "    Refs #9",
        "    Tested_on: Windows",
        "    Signed-off-by: Blake Sample <blake@example.org>",
        "    Co-authored-by: Avery Example <avery@example.com>",
        "",
        "commit 2222222222222222222222222222222222222222",
        "Author: Avery Example <avery@example.com>",
        "Date:   Sun Oct 25 07:00:00 2026 +0000",
        "",
        "    Fix typo",
        "",
        "    Reviewed-by: Casey Demo <casey@example.net>",
        "    Tested-by: Eden Trial <eden@example.test>",
    ]);
    assert_eq!(
        out,
        [
            "1111111111 Add search index (2026-11-02 Blake Sample)",
            "  First body line.",
            "  Second body line.",
            "  Third body line.",
            "  [+2 lines]",
            "  Fixes: #12",
            "  BREAKING CHANGE: remove legacy flags",
            "  Refs #9",
            "  Tested_on: Windows",
            "  Signed-off-by: Blake Sample <blake@example.org>",
            "  Co-authored-by: Avery Example <avery@example.com>",
            "2222222222 Fix typo (2026-10-25 Avery Example)",
            "  Reviewed-by: Casey Demo <casey@example.net>",
            "  Tested-by: Eden Trial <eden@example.test>",
        ]
    );
}

const ADA: [&str; 2] = [
    "Author: Ada <ada@example.com>",
    "Date:   Tue Nov 17 09:15:02 2026 +1100",
];

fn commit(c: &str, body: Vec<String>) -> Vec<String> {
    let mut lines = vec![
        format!("commit {}", c.repeat(40)),
        ADA[0].into(),
        ADA[1].into(),
    ];
    lines.push(String::new());
    lines.extend(
        body.into_iter()
            .map(|l| if l.is_empty() { l } else { format!("    {l}") }),
    );
    lines
}

fn acks(from: usize, to: usize) -> Vec<String> {
    (from..=to)
        .map(|i| format!("Acked-by: Dev {i} <dev{i}@example.com>"))
        .collect()
}

/// A squash commit with 3 body lines and `n` trailers, then another commit.
fn log_with_trailers(n: usize) -> Vec<String> {
    let mut body: Vec<String> = ["Squash", "", "One", "Two", "Three", ""]
        .map(String::from)
        .into();
    body.extend(acks(1, n));
    let mut input = commit("a", body);
    input.push(String::new());
    input.extend(commit("b", vec!["Fix typo".into()]));
    run(&input.iter().map(String::as_str).collect::<Vec<_>>())
}

const SQUASH: [&str; 5] = [
    "(all by Ada)",
    "aaaaaaaaaa Squash (2026-11-17)",
    "  One",
    "  Two",
    "  Three",
];

#[test]
fn a_run_of_twelve_trailers_is_kept_past_the_cap() {
    let mut expected: Vec<String> = SQUASH.map(String::from).into();
    expected.extend(acks(1, 12).iter().map(|a| format!("  {a}")));
    expected.push("bbbbbbbbbb Fix typo (2026-11-17)".into());
    assert_eq!(log_with_trailers(12), expected);
}

#[test]
fn trailers_before_the_last_twelve_count_as_body_lines() {
    let mut expected: Vec<String> = SQUASH.map(String::from).into();
    expected.push("  [+1 lines]".into());
    expected.extend(acks(2, 13).iter().map(|a| format!("  {a}")));
    expected.push("bbbbbbbbbb Fix typo (2026-11-17)".into());
    assert_eq!(log_with_trailers(13), expected);
}

#[test]
fn incomplete_footers_stay_in_the_body() {
    for line in [
        "",
        "Refs #",
        "Fixes:  ",
        "BREAKING CHANGES: typo",
        "plain prose",
    ] {
        assert!(!super::is_trailer(&u16_from_str(line)), "{line}");
    }
}

#[test]
fn a_line_opening_with_a_dash_is_not_a_trailer() {
    let out = run(&[
        "commit 3333333333333333333333333333333333333333",
        "Author: Avery Example <avery@example.com>",
        "Date:   Sat Oct 24 07:00:00 2026 +0000",
        "",
        "    Tidy notes",
        "",
        "    Body one",
        "    Body two",
        "    Body three",
        "    -x: not a trailer",
        "",
        "commit 4444444444444444444444444444444444444444",
        "Author: Blake Sample <blake@example.org>",
        "Date:   Fri Oct 23 07:00:00 2026 +0000",
        "",
        "    Fix typo",
    ]);
    assert_eq!(
        out,
        [
            "3333333333 Tidy notes (2026-10-24 Avery Example)",
            "  Body one",
            "  Body two",
            "  Body three",
            "  [+1 lines]",
            "4444444444 Fix typo (2026-10-23 Blake Sample)",
        ]
    );
}

/// Git prints a blank context line as one space, or as an empty line under
/// `diff.suppressBlankEmpty`; both forms are kept, runs included.
#[test]
fn several_commits_keep_blank_patch_context_lines() {
    for blank in [" ", ""] {
        let patch = [
            "diff --git a/x.js b/x.js",
            "@@ -1,4 +1,4 @@",
            " a",
            blank,
            blank,
            "-old",
            "+new",
            "",
        ];
        let mut input = Vec::new();
        for c in ["a", "b"] {
            input.extend(commit(c, vec![format!("Subject {c}"), String::new()]));
            input.extend(patch.map(String::from));
        }
        let hunk = &patch[..7];
        let mut expected = vec!["(all by Ada)", "aaaaaaaaaa Subject a (2026-11-17)"];
        expected.extend(hunk);
        expected.push("bbbbbbbbbb Subject b (2026-11-17)");
        expected.extend(hunk);
        assert_eq!(
            run(&input.iter().map(String::as_str).collect::<Vec<_>>()),
            expected
        );
    }
}

#[test]
fn log_by_one_author_names_them_once_and_drops_blank_lines() {
    let out = run(&[
        "commit aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "Author: Casey Demo <casey@example.net>",
        "Date:   Wed Jan 7 08:30:00 2026 +1000",
        "",
        "    Bump version",
        "",
        " Cargo.toml | 2 +-",
        " 1 file changed, 1 insertion(+), 1 deletion(-)",
        "",
        "commit bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        "Author: Casey Demo <casey@example.net>",
        "Date:   Thu Dec 31 23:59:59 2025 +1000",
        "",
        "    Initial commit",
    ]);
    assert_eq!(
        out,
        [
            "(all by Casey Demo)",
            "aaaaaaaaaa Bump version (2026-01-07)",
            " Cargo.toml | 2 +-",
            " 1 file changed, 1 insertion(+), 1 deletion(-)",
            "bbbbbbbbbb Initial commit (2025-12-31)",
        ]
    );
}

#[test]
fn single_commit_keeps_its_whole_body_and_unparsed_date() {
    let out = run(&[
        "commit 89abcdef0123456789abcdef0123456789abcdef (tag: v1.2.0)",
        "Author: build-robot",
        "Date:   2026-11-17 09:15:02 +1100",
        "",
        "    Release 1.2.0",
        "",
        "    - one",
        "    - two",
        "    - three",
        "    - four",
        "",
        "diff --git a/VERSION b/VERSION",
    ]);
    assert_eq!(
        out,
        [
            "89abcdef01 (tag: v1.2.0) Release 1.2.0 (2026-11-17 09:15:02 +1100 build-robot)",
            "  - one",
            "  - two",
            "  - three",
            "  - four",
            "diff --git a/VERSION b/VERSION",
        ]
    );
}

#[test]
fn log_keeps_odd_authors_dates_and_empty_messages() {
    let out = run(&[
        "warning: refname 'main' is ambiguous.",
        "commit fedcba9876543210fedcba9876543210fedcba98",
        "Author: Ops Team >ops@example.test>",
        "Date:   Fri Feb 27 12:00:00 2026 +0930",
        "",
        "commit 0a1b2c3d4e5f60718293a4b5c6d7e8f901234567",
        "Author: Eden Trial <eden@example.test>",
        "Date:   Tue Nov 17 noon 2026 +1100",
        "",
        "    Tidy imports",
    ]);
    assert_eq!(
        out,
        [
            "warning: refname 'main' is ambiguous.",
            "fedcba9876  (2026-02-27 Ops Team >ops@example.test>)",
            "0a1b2c3d4e Tidy imports (Tue Nov 17 noon 2026 +1100 Eden Trial)",
        ]
    );
}

#[test]
fn abbreviated_hashes_are_not_commit_headers() {
    let input = [
        "commit 1a2b3c4",
        "Author: Avery Example <avery@example.com>",
        "Date:   Tue Nov 17 09:15:02 2026 +1100",
        "",
        "    Short hash",
    ];
    assert_eq!(run(&input), input);
}
