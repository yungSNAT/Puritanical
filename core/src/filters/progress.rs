#![forbid(unsafe_code)]

//! Line-drop filters for git status hints, install/build/git progress and tests.

use super::classify::{KIND_GIT_STATUS, KIND_PROGRESS, KIND_TEST};
use super::tests_filter::matches_test_drop;
use super::{is_ascii_digit, is_ascii_hex_lower};
use crate::utf16::{
    eq_ascii, find_ascii_ci, is_js_whitespace, starts_with_ascii, trim, trim_start,
};

fn is_pipeline_safe(line: &[u16]) -> bool {
    const TERMS: &[&[u8]] = &[
        b"error",
        b"fail",
        b"warn",
        b"denied",
        b"fatal",
        b"panic",
        b"exception",
        b"traceback",
    ];
    TERMS.iter().any(|t| find_ascii_ci(line, t).is_some())
}

pub(crate) fn should_drop_line(kinds: u16, line: &[u16]) -> bool {
    let safe_allow = is_pipeline_safe(line);
    if kinds & KIND_GIT_STATUS != 0 && matches_git_status_hint(line) && !safe_allow {
        return true;
    }
    if kinds & KIND_PROGRESS != 0 && !safe_allow && matches_progress_drop(line) {
        return true;
    }
    kinds & KIND_TEST != 0 && matches_test_drop(line)
}

fn matches_git_status_hint(l: &[u16]) -> bool {
    let s = trim_start(l);
    if s.first() != Some(&u16::from(b'(')) {
        return false;
    }
    let after_open = &s[1..];
    if !(starts_with_ascii(after_open, b"use \"git ")
        || starts_with_ascii(after_open, b"commit or discard "))
    {
        return false;
    }
    after_open
        .iter()
        .position(|&u| u == u16::from(b')'))
        .is_some_and(|close| trim(&after_open[close + 1..]).is_empty())
}

fn matches_git_progress(l: &[u16]) -> bool {
    let no_remote = l.strip_prefix(&[
        b'r' as u16,
        b'e' as u16,
        b'm' as u16,
        b'o' as u16,
        b't' as u16,
        b'e' as u16,
        b':' as u16,
        b' ' as u16,
    ]);
    let after = no_remote.unwrap_or(l);
    const PREFIXES: &[&[u8]] = &[
        b"Enumerating objects:",
        b"Counting objects:",
        b"Compressing objects:",
        b"Writing objects:",
        b"Receiving objects:",
        b"Unpacking objects:",
        b"Resolving deltas:",
    ];
    if PREFIXES.iter().any(|&p| starts_with_ascii(after, p)) {
        return true;
    }
    if starts_with_ascii(after, b"Total ") {
        let mut k = 6;
        while k < after.len() && is_ascii_digit(after[k]) {
            k += 1;
        }
        if k > 6 && starts_with_ascii(&after[k..], b" (delta") {
            return true;
        }
    }
    no_remote.is_none()
        && (starts_with_ascii(l, b"Delta compression using")
            || starts_with_ascii(l, b"Updating files:")
            || starts_with_ascii(l, b"Checking out files:"))
}

fn matches_npm_progress(l: &[u16]) -> bool {
    let k = l.iter().take_while(|&&u| is_ascii_digit(u)).count();
    if k > 0
        && [
            &b" package is looking for funding"[..],
            b" packages are looking for funding",
            b" package are looking for funding",
            b" packages is looking for funding",
        ]
        .iter()
        .any(|&suf| eq_ascii(&l[k..], suf))
    {
        return true;
    }
    if eq_ascii(trim_start(l), b"run `npm fund` for details") {
        return true;
    }
    if starts_with_ascii(l, b"Progress: resolved ") && l.get(19).is_some_and(|&u| is_ascii_digit(u))
    {
        return true;
    }
    l.len() >= 5 && l.iter().all(|&u| u == u16::from(b'+'))
}

fn matches_pip_progress(l: &[u16]) -> bool {
    if starts_with_ascii(l, b"Requirement already satisfied: ") {
        return true;
    }
    let ws = trim_start(l);
    // Original JS `/^\s*━+/` matches any line whose non-whitespace content starts with U+2501.
    if ws.first() == Some(&0x2501) {
        return true;
    }
    [
        &b"Collecting "[..],
        b"Downloading ",
        b"Using cached ",
        b"Obtaining ",
    ]
    .iter()
    .any(|&w| starts_with_ascii(ws, w) && ws.get(w.len()).is_some_and(|&u| !is_js_whitespace(u)))
}

fn matches_cargo_go_progress(l: &[u16]) -> bool {
    if !l.is_empty() && is_js_whitespace(l[0]) {
        let ws = trim_start(l);
        if eq_ascii(ws, b"Updating crates.io index") {
            return true;
        }
        let hit = [
            &b"Compiling "[..],
            b"Checking ",
            b"Downloaded ",
            b"Downloading ",
            b"Fresh ",
            b"Locking ",
            b"Adding ",
            b"Blocking ",
        ]
        .iter()
        .any(|&w| {
            starts_with_ascii(ws, w) && ws.get(w.len()).is_some_and(|&u| !is_js_whitespace(u))
        });
        if hit {
            return true;
        }
    }
    starts_with_ascii(l, b"go: downloading ")
        || starts_with_ascii(l, b"go: finding ")
        || starts_with_ascii(l, b"go: extracting ")
}

fn is_buildkit_sha_transfer(r: &[u16]) -> bool {
    if !starts_with_ascii(r, b"sha256:") {
        return false;
    }
    let mut h = 7;
    while h < r.len() && is_ascii_hex_lower(r[h]) {
        h += 1;
    }
    if h == 7 || r.get(h) != Some(&u16::from(b' ')) {
        return false;
    }
    let mut n = h + 1;
    while n < r.len() && (is_ascii_digit(r[n]) || r[n] == u16::from(b'.')) {
        n += 1;
    }
    if n == h + 1 {
        return false;
    }
    n += usize::from(matches!(r.get(n), Some(0x006B | 0x004D | 0x0047)));
    starts_with_ascii(&r[n..], b"B /")
}

fn matches_docker_progress(l: &[u16]) -> bool {
    if l.len() >= 14
        && l[..12].iter().all(|&u| is_ascii_hex_lower(u))
        && starts_with_ascii(&l[12..], b": ")
    {
        let msgs: &[&[u8]] = &[
            b"Pulling fs layer",
            b"Waiting",
            b"Verifying Checksum",
            b"Download complete",
            b"Pull complete",
            b"Already exists",
            b"Downloading",
            b"Extracting",
        ];
        if msgs.iter().any(|&m| starts_with_ascii(&l[14..], m)) {
            return true;
        }
    }
    if l.first() == Some(&u16::from(b'#')) {
        let mut k = 1;
        while k < l.len() && is_ascii_digit(l[k]) {
            k += 1;
        }
        if k > 1 && l.get(k) == Some(&u16::from(b' ')) {
            let r = &l[k + 1..];
            return starts_with_ascii(r, b"transferring ")
                || starts_with_ascii(r, b"extracting sha256:")
                || is_buildkit_sha_transfer(r);
        }
    }
    false
}

fn matches_progress_drop(l: &[u16]) -> bool {
    matches_git_progress(l)
        || matches_npm_progress(l)
        || matches_pip_progress(l)
        || matches_cargo_go_progress(l)
        || matches_docker_progress(l)
}

#[cfg(test)]
mod tests {
    use super::{KIND_GIT_STATUS, KIND_PROGRESS, KIND_TEST, should_drop_line};
    use crate::utf16::u16_from_str;

    fn check(kinds: u16, cases: &[(&str, bool)]) {
        for &(line, dropped) in cases {
            assert_eq!(
                should_drop_line(kinds, &u16_from_str(line)),
                dropped,
                "line: {line:?}"
            );
        }
    }

    #[test]
    fn git_status_hints_are_dropped_and_other_parentheses_kept() {
        check(
            KIND_GIT_STATUS,
            &[
                (
                    "  (use \"git add <file>...\" to update what will be committed)",
                    true,
                ),
                ("  (use \"git push\" to publish your local commits)", true),
                (
                    "  (commit or discard the untracked or modified content in submodules)",
                    true,
                ),
                ("  (all conflicts fixed: run \"git commit\")", false),
                ("  (use \"git restore <file>...\") then retry", false),
                ("nothing to commit, working tree clean", false),
            ],
        );
    }

    #[test]
    fn git_transfer_progress_is_dropped() {
        check(
            KIND_PROGRESS,
            &[
                ("remote: Enumerating objects: 42, done.", true),
                (
                    "Receiving objects: 100% (42/42), 18.20 KiB | 3.64 MiB/s, done.",
                    true,
                ),
                (
                    "Total 42 (delta 10), reused 30 (delta 5), pack-reused 0",
                    true,
                ),
                (
                    "remote: Total 42 (delta 10), reused 30 (delta 5), pack-reused 0",
                    true,
                ),
                ("Total 3 files", false),
                ("Delta compression using up to 8 threads", true),
                ("remote: Delta compression using up to 8 threads", false),
            ],
        );
    }

    #[test]
    fn package_manager_noise_is_dropped() {
        check(
            KIND_PROGRESS,
            &[
                ("3 packages are looking for funding", true),
                ("1 package is looking for funding", true),
                ("  run `npm fund` for details", true),
                (
                    "Progress: resolved 120, reused 118, downloaded 2, added 120, done",
                    true,
                ),
                ("++++++++++", true),
                ("2 vulnerabilities (1 moderate, 1 high)", false),
                (
                    "Requirement already satisfied: requests in ./venv/lib/python3.12/site-packages (2.32.3)",
                    true,
                ),
                ("Collecting requests", true),
                ("Successfully installed requests-2.32.3", false),
            ],
        );
    }

    #[test]
    fn cargo_and_go_progress_is_dropped() {
        check(
            KIND_PROGRESS,
            &[
                ("    Updating crates.io index", true),
                ("   Compiling serde v1.0.210", true),
                ("  Downloaded tokio v1.40.0", true),
                (
                    "    Finished `release` profile [optimized] target(s) in 12.34s",
                    false,
                ),
                ("go: downloading github.com/example/widget v1.2.3", true),
            ],
        );
    }

    #[test]
    fn docker_layer_and_buildkit_transfers_are_dropped() {
        check(
            KIND_PROGRESS,
            &[
                ("a1b2c3d4e5f6: Pull complete", true),
                ("a1b2c3d4e5f6: Mounted from library/node", false),
                ("#5 transferring context: 2.1kB done", true),
                (
                    "#7 extracting sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08 0.5s done",
                    true,
                ),
                ("#7 sha256:9f86d081884c 12.58MB / 29.15MB 0.6s", true),
                ("#7 sha256:ABCDEF 1.2MB / 3.4MB 0.1s", false),
                ("#7 sha256:9f86d081884c done", false),
                ("#7 resolve docker.io/library/node:22", false),
                ("#12 DONE 0.4s", false),
                ("#hashtag", false),
            ],
        );
    }

    #[test]
    fn test_kind_delegates_to_the_test_runner_drops() {
        check(
            KIND_TEST,
            &[
                ("test parser::tests::parses_empty_input ... ok", true),
                ("test parser::tests::rejects_bad_input ... FAILED", false),
            ],
        );
    }
}
