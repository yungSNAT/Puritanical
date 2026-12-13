#![forbid(unsafe_code)]

//! Port of `hooks/puritanical-command-filters.js`.

mod classify;
mod git_branch;
mod git_diff;
mod git_log;
mod git_status;
mod ls_wc_grep;
mod progress;
mod shell;
mod tests_filter;

pub use classify::{
    KIND_GIT_BRANCH, KIND_GIT_DIFF, KIND_GIT_LOG, KIND_GIT_STATUS, KIND_GREP, KIND_LS,
    KIND_PROGRESS, KIND_TEST, KIND_WC, kinds_for, kinds_for_csv, wrappable,
};
pub use shell::env_assign_end;

use crate::compress::strip_ansi;
use crate::utf16::{find_ascii, join_u16, split_lf};
use classify::classified_command;
use git_branch::compact_branches;
use git_diff::{compact_diff, compact_stat};
use git_log::compact_git_log;
use git_status::short_status;
pub(crate) use ls_wc_grep::parse_grep_match;
use ls_wc_grep::{
    collapse_blank_and_trim_newlines, compact_ls, compact_wc, group_grep, trim_newlines,
};
use progress::should_drop_line;
use tests_filter::{compact_cargo, drop_tap_passes, go_verbose};

pub(crate) fn is_ascii_digit(u: u16) -> bool {
    matches!(u, 0x0030..=0x0039)
}

pub(crate) fn is_ascii_alpha(u: u16) -> bool {
    matches!(u, 0x0041..=0x005A | 0x0061..=0x007A)
}

pub(crate) fn is_ascii_hex_lower(u: u16) -> bool {
    matches!(u, 0x0030..=0x0039 | 0x0061..=0x0066)
}

fn normalise_cr_lines(clean: &[u16]) -> Vec<Vec<u16>> {
    split_lf(clean)
        .into_iter()
        .map(|l| {
            let t = l.strip_suffix(&[0x000D]).unwrap_or(l);
            if t.contains(&0x000D) {
                t.split(|&u| u == 0x000D)
                    .rfind(|p| !p.is_empty())
                    .unwrap_or(&[])
                    .to_vec()
            } else {
                t.to_vec()
            }
        })
        .collect()
}

fn apply_filters(
    kinds: u16,
    mut lines: Vec<Vec<u16>>,
    patch: bool,
    all_remotes: bool,
    keep_date: bool,
    me: Option<&[u16]>,
) -> Vec<Vec<u16>> {
    if kinds & KIND_TEST != 0 {
        lines = go_verbose(drop_tap_passes(lines));
    }
    lines.retain(|l| !should_drop_line(kinds, l));
    if kinds & KIND_TEST != 0 {
        lines = compact_cargo(lines);
    }
    if kinds & KIND_GIT_STATUS != 0 {
        lines = short_status(lines);
    }
    if kinds & KIND_GIT_DIFF != 0 {
        lines = compact_diff(lines);
        // Context in a hunk can read like a `--stat` line.
        if !patch {
            lines = compact_stat(lines);
        }
    }
    if kinds & KIND_GIT_LOG != 0 {
        lines = compact_git_log(lines);
    }
    if kinds & KIND_GIT_BRANCH != 0 {
        lines = compact_branches(lines, all_remotes);
    }
    if kinds & KIND_LS != 0 {
        lines = compact_ls(lines, keep_date, me);
    }
    if kinds == KIND_WC {
        lines = compact_wc(lines);
    }
    if kinds == KIND_GREP {
        lines = group_grep(lines);
    }
    lines
}

#[must_use]
pub fn filter_command(command: &[u16], text: &[u16], me: Option<&[u16]>) -> Option<Vec<u16>> {
    if text.is_empty() {
        return None;
    }
    let c = classified_command(command)?;
    let kinds = c.kinds;
    let clean = strip_ansi(text);
    // Git prints no terminal progress here, so a carriage return is content. So
    // are the empty context lines that end a patch. `@@ -` is found anywhere, so
    // it also matches a combined header (`@@@ -`) and one after a graph prefix.
    let patch = kinds & KIND_GIT_DIFF != 0
        && (find_ascii(&clean, b"@@ -").is_some()
            || find_ascii(&clean, b"GIT binary patch").is_some());
    if kinds & KIND_GIT_DIFF != 0 && clean.contains(&0x000D)
        || patch && clean.ends_with(&[0x000A, 0x000A])
    {
        return None;
    }
    let lines = normalise_cr_lines(&clean);
    let filtered = apply_filters(
        kinds,
        lines,
        patch,
        c.has_flag(b"r") || c.has_flag(b"--remotes"),
        c.has_flag(b"t"),
        me,
    );
    let refs: Vec<&[u16]> = filtered.iter().map(Vec::as_slice).collect();
    let joined = join_u16(&refs, 0x000A);
    // Under `diff.suppressBlankEmpty` a patch's blank context lines are empty.
    let out = if kinds & KIND_GIT_DIFF == 0 {
        collapse_blank_and_trim_newlines(&joined)
    } else {
        trim_newlines(&joined).to_vec()
    };
    (out.len() < trim_newlines(text).len()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::{
        KIND_GIT_STATUS, env_assign_end, filter_command, kinds_for, kinds_for_csv, wrappable,
    };
    use crate::utf16::{str_from_u16_lossy, u16_from_str};

    #[test]
    fn basic_filter_checks() {
        assert_eq!(env_assign_end(&u16_from_str("FOO=1 BAR=\"a\" cmd"), 0), 14);
        assert_eq!(kinds_for(&u16_from_str("git status")), KIND_GIT_STATUS);
        assert_eq!(
            str_from_u16_lossy(&kinds_for_csv(&u16_from_str("cd app && cargo test")).unwrap()),
            "test,progress"
        );
        assert!(wrappable(&u16_from_str("cargo test")));
        assert!(!wrappable(&u16_from_str("git push")));
        let out = filter_command(
            &u16_from_str("git status"),
            &u16_from_str("On branch main\nChanges not staged for commit:\n\tmodified:   x.js\n"),
            None,
        )
        .unwrap();
        assert_eq!(str_from_u16_lossy(&out), "* main\n M x.js");
        let pip_out = filter_command(
            &u16_from_str("pip install x"),
            &u16_from_str("   \u{2501}\u{2501}\u{2501} 10.2/10.2 MB 5.1 MB/s\nInstalled x\n"),
            None,
        )
        .unwrap();
        assert_eq!(str_from_u16_lossy(&pip_out), "Installed x");
        let cargo_out = filter_command(
            &u16_from_str("cargo test"),
            &u16_from_str(
                "test result: ok. 1 passed; 0 failed; finished in 0.01s; finished in 0.02s\n",
            ),
            None,
        )
        .unwrap();
        assert!(str_from_u16_lossy(&cargo_out).ends_with("(0.02s)"));
        let ls_out = filter_command(
            &u16_from_str("ls -lt"),
            &u16_from_str(
                "drwxr-xr-x 2 alice staff 64 Jan 5 10:20 dir\ndrw-r--r-- 1 bob staff 420 2026-03-01 12:00:00 file.txt\ndrwsr-sr-t+ 2 alice wheel 64 2026-01-01 ..\n",
            ),
            None,
        )
        .unwrap();
        assert!(!str_from_u16_lossy(&ls_out).contains(".."));
    }

    fn r_filter(command: &str, text: &str) -> Option<String> {
        filter_command(&u16_from_str(command), &u16_from_str(text), None)
            .map(|v| str_from_u16_lossy(&v))
    }

    #[test]
    fn r_empty_output_and_unknown_commands_are_not_filtered() {
        assert_eq!(r_filter("git status", ""), None);
        assert_eq!(r_filter("echo done", "done\n"), None);
        assert_eq!(r_filter("cd app\n\n\n", "done\n\n\n"), None);
    }

    #[test]
    fn r_carriage_return_redraws_keep_only_the_last_frame() {
        let out = r_filter(
            "git clone https://example.com/acme/widget.git",
            "Cloning into 'widget'...\n\
             remote: Enumerating objects: 1000, done.\n\
             Receiving objects:  45% (450/1000)\r\
             error: RPC failed; curl 92 HTTP/2 stream 5 was not closed cleanly\r\n\
             fatal: early EOF\n",
        );
        assert_eq!(
            out.as_deref(),
            Some(
                "Cloning into 'widget'...\n\
                 error: RPC failed; curl 92 HTTP/2 stream 5 was not closed cleanly\n\
                 fatal: early EOF"
            )
        );
    }

    #[test]
    fn r_git_diff_output_goes_through_the_diff_compactor() {
        let out = r_filter(
            "git diff",
            "diff --git a/src/app.rs b/src/app.rs\n\
             index 3f2a1bc..9d8e7f0 100644\n\
             --- a/src/app.rs\n\
             +++ b/src/app.rs\n\
             @@ -1,3 +1,3 @@\n \
             fn main() {\n\
             -    run(1);\n\
             +    run(2);\n \
             }",
        );
        assert_eq!(
            out.as_deref(),
            Some("src/app.rs\n@@ -1,3 +1,3 @@\n fn main() {\n-    run(1);\n+    run(2);\n }")
        );
    }

    #[test]
    fn r_git_log_output_goes_through_the_log_compactor() {
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let text = format!(
            "commit {a}\n\
             Author: Casey Demo <casey@example.net>\n\
             Date:   Wed Jan 7 08:30:00 2026 +1000\n\
             \n    Bump version\n\
             \n\
             commit {b}\n\
             Author: Casey Demo <casey@example.net>\n\
             Date:   Thu Dec 31 23:59:59 2025 +1000\n\
             \n    Initial commit"
        );
        let expected = format!(
            "(all by Casey Demo)\n{} Bump version (2026-01-07)\n{} Initial commit (2025-12-31)",
            &a[..10],
            &b[..10]
        );
        assert_eq!(r_filter("git log", &text), Some(expected));
    }

    #[test]
    fn r_another_command_in_the_call_leaves_the_output_unfiltered() {
        let status = "On branch main\nChanges not staged for commit:\n\tmodified:   x.js\n";
        let file = "import os\n\n\ndef f():\n    return 1\n";
        assert_eq!(
            r_filter("git status && cat m.py", &format!("{status}{file}")),
            None
        );
        assert_eq!(
            r_filter("cd app && git status", status).as_deref(),
            Some("* main\n M x.js")
        );
    }

    fn log_commit(c: &str, subject: &str, rest: &str) -> String {
        format!(
            "commit {}\nAuthor: Ada <ada@example.com>\n\
             Date:   Tue Nov 17 09:15:02 2026 +1100\n\n    {subject}\n\n{rest}",
            c.repeat(40)
        )
    }

    #[test]
    fn r_commands_with_other_filters_leave_the_output_unfiltered() {
        let log = log_commit("a", "Subject a", "") + &log_commit("b", "Subject b", "");
        let file = "import os\n\n\ndef f():\n    return 1\n";
        assert_eq!(
            r_filter("git log -2 && git show HEAD:m.py", &format!("{log}{file}")),
            None
        );
        let status = "On branch main\nChanges not staged for commit:\n\tmodified:   x.js\n";
        let diff = "diff --git a/notes.txt b/notes.txt\n--- a/notes.txt\n+++ b/notes.txt\n\
                    @@ -1,2 +1,2 @@\n   (use \"git add <file>...\" to update)\n-old\n+new\n";
        assert_eq!(
            r_filter("git status && git diff", &format!("{status}{diff}")),
            None
        );
    }

    #[test]
    fn r_patches_keep_their_blank_context_lines() {
        // One space, or an empty line under `diff.suppressBlankEmpty`.
        for blank in [" ", ""] {
            let hunk = format!("@@ -1,4 +1,4 @@\n a\n{blank}\n{blank}\n-old\n+new");
            let patch = format!(
                "diff --git a/x.js b/x.js\nindex 1111111..2222222 100644\n\
                 --- a/x.js\n+++ b/x.js\n{hunk}\n"
            );
            let text =
                log_commit("a", "Subject a", &patch) + "\n" + &log_commit("b", "Subject b", &patch);
            assert_eq!(
                r_filter("git log -p -2", &text),
                Some(format!(
                    "(all by Ada)\naaaaaaaaaa Subject a (2026-11-17)\nx.js\n{hunk}\n\
                     bbbbbbbbbb Subject b (2026-11-17)\nx.js\n{hunk}"
                )),
                "blank: {blank:?}"
            );
            assert_eq!(
                r_filter("git diff", &patch),
                Some(format!("x.js\n{hunk}")),
                "blank: {blank:?}"
            );
        }
    }

    #[test]
    fn keep_literal_carriage_returns_and_terminal_blank_context() {
        for hunk in [
            "@@ -1 +1 @@\n-old\rvalue\n+new\rvalue\n",
            "@@ -1 +1 @@\n-old\r\n+new\r\n",
            "GIT binary patch\nliteral 4\nLc$abc\n\n",
            "@@@ -1,2 -1,2 +1,2 @@@\n  keep\n--old\n++new\n\n\n",
            "| @@@@ -1,2 -1,2 -1,2 +1,2 @@@@\n|    keep\n| ---old\n| +++new\n\n\n",
            "@@ -1,3 +1,3 @@\n-old\n+new\n\n\n",
            "@@ -1,2 +1,2 @@\n-old\n+new\n\n\u{1b}[0m",
        ] {
            let patch = format!("diff --git a/a b/a\n--- a/a\n+++ b/a\n{hunk}");
            for command in ["git diff", "git log -p -2", "git show HEAD"] {
                assert_eq!(r_filter(command, &patch), None);
            }
        }
    }

    #[test]
    fn a_merge_with_no_patch_is_still_compacted() {
        let merge = "commit 1a2b3c4d5e6f7a8b9c0d1a2b3c4d5e6f7a8b9c0d\nMerge: 1111111 2222222\nAuthor: Ada <ada@example.com>\nDate:   Tue Nov 17 10:00:00 2026 +1100\n\n    Merge branch x\n\n";
        assert!(r_filter("git show HEAD", merge).is_some());
    }

    #[test]
    fn patch_context_that_reads_like_a_stat_line_is_kept() {
        let context = " a.js | 3 ++-\n 1 file changed, 3 insertions(+)\n";
        let patch = format!(
            "diff --git a/notes.txt b/notes.txt\nindex 1111111..2222222 100644\n--- a/notes.txt\n+++ b/notes.txt\n@@ -1,3 +1,3 @@\n{context}-old\n+new\n"
        );
        let out = r_filter("git diff", &patch).unwrap();
        assert!(out.contains(context), "{out}");
        let combined = patch.replace("@@ -1,3 +1,3 @@", "@@@ -1,3 -1,3 +1,3 @@@");
        let out = r_filter("git show HEAD", &combined).unwrap();
        assert!(out.contains(context), "{out}");
    }

    #[test]
    fn r_git_branch_all_folds_remote_branches() {
        let out = r_filter(
            "git branch -a",
            "* (HEAD detached at 1a2b3c4)\n  \
             main\n  \
             feature/login\n  \
             remotes/origin/HEAD -> origin/main\n  \
             remotes/origin/main\n  \
             remotes/origin/feature/login\n  \
             remotes/upstream/main\n  \
             remotes/upstream/release/2.0",
        );
        assert_eq!(
            out.as_deref(),
            Some(
                "* (HEAD detached at 1a2b3c4)\n  main\n  feature/login\n\
                 origin/: HEAD -> main, main, feature/login\n\
                 upstream/: main, release/2.0"
            )
        );
    }

    #[test]
    fn r_wc_and_grep_output_go_through_their_compactors() {
        let wc = r_filter(
            "wc -l src/main.rs src/lib.rs",
            "  120 src/main.rs\n   45 src/lib.rs\n  165 total",
        );
        assert_eq!(
            wc.as_deref(),
            Some("src/\n120 main.rs\n45 lib.rs\n165 total")
        );
        let grep = r_filter(
            "grep -rn parse src",
            "src/lib.rs-11-// helpers\n\
             src/lib.rs:12:fn parse(input: &str) -> Ast {\n\
             src/lib.rs-13-    let tokens = lex(input);\n\
             src/lib.rs:14:    parse_tokens(&tokens)\n\
             --\n\
             src/main.rs:3:use widget::parse;\n\
             src/main.rs-4-\n\
             src/main.rs-notes\n\
             grep: build: Is a directory",
        );
        assert_eq!(
            grep.as_deref(),
            Some(
                "src/lib.rs-11-// helpers\n\
                 src/lib.rs\n\
                 12:fn parse(input: &str) -> Ast {\n\
                 13-    let tokens = lex(input);\n\
                 14:    parse_tokens(&tokens)\n\
                 --\n\
                 src/main.rs\n\
                 3:use widget::parse;\n\
                 4-\n\
                 src/main.rs-notes\n\
                 grep: build: Is a directory"
            )
        );
    }
}
