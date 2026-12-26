use super::short_status;
use crate::filters::filter_command;
use crate::utf16::{str_from_u16_lossy, u16_from_str};

fn run(lines: &[&str]) -> Vec<String> {
    let input = lines.iter().copied().map(u16_from_str).collect();
    short_status(input)
        .iter()
        .map(Vec::as_slice)
        .map(str_from_u16_lossy)
        .collect()
}

#[test]
fn sections_fold_into_porcelain_rows_under_an_up_to_date_header() {
    let out = run(&[
        "On branch main",
        "Your branch is up to date with 'origin/main'.",
        "",
        "Changes to be committed:",
        "\tmodified:   src/app.rs",
        "\tnew file:   src/cache.rs",
        "",
        "Changes not staged for commit:",
        "\tmodified:   src/app.rs",
        "\tdeleted:    docs/notes.md",
        "",
        "Untracked files:",
        "\tscratch.log",
        "",
        "Ignored files:",
        "\ttarget/",
    ]);
    assert_eq!(
        out,
        [
            "* main...origin/main",
            "MM src/app.rs",
            "A  src/cache.rs",
            " D docs/notes.md",
            "?? scratch.log",
            "!! target/",
        ]
    );
}

#[test]
fn repeated_paths_keep_first_seen_order_and_staged_codes() {
    let out = run(&[
        "Changes to be committed:",
        "\tnew file:   z.rs",
        "\tmodified:   a.rs",
        "",
        "Changes not staged for commit:",
        "\tdeleted:    a.rs",
        "\tmodified:   z.rs",
        "",
        "Untracked files:",
        "\tz.rs",
        "\tz.rs",
        "",
        "Ignored files:",
        "\tz.rs",
    ]);
    assert_eq!(out, ["AM z.rs", "MD a.rs", "?? z.rs", "!! z.rs"]);
}

#[test]
fn unmerged_paths_use_two_letter_codes_under_an_ahead_header() {
    let out = run(&[
        "On branch feature/login",
        "Your branch is ahead of 'origin/feature/login' by 2 commits.",
        "You have unmerged paths.",
        "",
        "Unmerged paths:",
        "\tboth modified:   src/auth.rs",
        "\tdeleted by them: src/legacy.rs",
        "",
        "no changes added to commit (use \"git add\" and/or \"git commit -a\")",
    ]);
    assert_eq!(
        out,
        [
            "* feature/login...origin/feature/login [ahead 2]",
            "You have unmerged paths.",
            "UU src/auth.rs",
            "UD src/legacy.rs",
        ]
    );
}

#[test]
fn behind_and_diverged_headers_carry_their_counts() {
    let behind = run(&[
        "On branch main",
        "Your branch is behind 'origin/main' by 1 commit, and can be fast-forwarded.",
        "",
        "nothing to commit, working tree clean",
    ]);
    assert_eq!(
        behind,
        [
            "* main...origin/main [behind 1]",
            "nothing to commit, working tree clean",
        ]
    );
    let diverged = run(&[
        "On branch main",
        "Your branch and 'origin/main' have diverged,",
        "and have 3 and 5 different commits each, respectively.",
        "",
        "nothing to commit, working tree clean",
    ]);
    assert_eq!(
        diverged,
        [
            "* main...origin/main [ahead 3, behind 5]",
            "nothing to commit, working tree clean",
        ]
    );
}

#[test]
fn r_behind_by_several_commits_with_a_fast_forward_note() {
    let out = run(&[
        "On branch main",
        "Your branch is behind 'upstream/main' by 12 commits, and can be fast-forwarded.",
        "",
        "nothing to commit, working tree clean",
    ]);
    assert_eq!(
        out,
        [
            "* main...upstream/main [behind 12]",
            "nothing to commit, working tree clean",
        ]
    );
}

#[test]
fn unrecognised_entries_stay_verbatim_beside_known_ones() {
    let out = run(&[
        "On branch topic",
        "Changes not staged for commit:",
        "\tmodified:   README.md",
        "\ttypechange: bin/tool",
        "\tREADME.md",
        "\tModified: notes.txt",
        "\tmodified:notes.txt",
        "\tunknown: odd.txt",
    ]);
    assert_eq!(
        out,
        [
            "* topic",
            " M README.md",
            " T bin/tool",
            "\tREADME.md",
            "\tModified: notes.txt",
            "\tmodified:notes.txt",
            "\tunknown: odd.txt",
        ]
    );
}

#[test]
fn malformed_tracking_lines_leave_a_plain_branch_header() {
    let cases: &[(&[&str], &[&str])] = &[
        (&["On branch main"], &["* main"]),
        (
            &["On branch main", "Your branch is up to date with ''."],
            &["* main", "Your branch is up to date with ''."],
        ),
        (
            &[
                "On branch main",
                "Your branch is up to date with 'origin/main",
            ],
            &["* main", "Your branch is up to date with 'origin/main"],
        ),
        (
            &[
                "On branch main",
                "Your branch is ahead of 'origin/main' by several commits.",
            ],
            &[
                "* main",
                "Your branch is ahead of 'origin/main' by several commits.",
            ],
        ),
        (
            &["On branch main", "Your branch is behind 'origin/main'."],
            &["* main", "Your branch is behind 'origin/main'."],
        ),
        (
            &[
                "On branch main",
                "Your branch and 'origin/main have diverged,",
                "and have 1 and 2 different commits each, respectively.",
            ],
            &[
                "* main",
                "Your branch and 'origin/main have diverged,",
                "and have 1 and 2 different commits each, respectively.",
            ],
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(run(input), *expected, "input: {input:?}");
    }
}

#[test]
fn malformed_divergence_lines_leave_a_plain_branch_header() {
    let cases: &[(&[&str], &[&str])] = &[
        (
            &[
                "On branch main",
                "Your branch and 'origin/main' have split,",
                "and have 1 and 2 different commits each, respectively.",
            ],
            &[
                "* main",
                "Your branch and 'origin/main' have split,",
                "and have 1 and 2 different commits each, respectively.",
            ],
        ),
        (
            &[
                "On branch main",
                "Your branch and 'origin/main' have diverged,",
                "and have 3 different commits each, respectively.",
            ],
            &[
                "* main",
                "Your branch and 'origin/main' have diverged,",
                "and have 3 different commits each, respectively.",
            ],
        ),
        (
            &[
                "On branch main",
                "Your branch and 'origin/main' have diverged,",
                "and have 1 and 2 commits each.",
            ],
            &[
                "* main",
                "Your branch and 'origin/main' have diverged,",
                "and have 1 and 2 commits each.",
            ],
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(run(input), *expected, "input: {input:?}");
    }
}

#[test]
fn a_detached_head_header_passes_through() {
    let lines = [
        "HEAD detached at 1a2b3c4",
        "nothing to commit, working tree clean",
    ];
    assert_eq!(run(&lines), lines);
}

#[test]
fn git_status_command_drops_hints_and_folds_sections() {
    let text = "On branch main\n\
        Your branch is up to date with 'origin/main'.\n\
        \n\
        Changes not staged for commit:\n  \
        (use \"git add <file>...\" to update what will be committed)\n  \
        (use \"git restore <file>...\" to discard changes in working directory)\n\
        \tmodified:   src/app.rs\n\
        \n\
        Untracked files:\n  \
        (use \"git add <file>...\" to include in what will be committed)\n\
        \tscratch.log\n\
        \n\
        no changes added to commit (use \"git add\" and/or \"git commit -a\")\n";
    let out = filter_command(&u16_from_str("git status"), &u16_from_str(text), None).unwrap();
    assert_eq!(
        str_from_u16_lossy(&out),
        "* main...origin/main\n M src/app.rs\n?? scratch.log"
    );
}
