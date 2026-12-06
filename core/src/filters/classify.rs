#![forbid(unsafe_code)]

//! Shell command classification, ordered `KIND_RULES` matching and `wrappable`.

use super::shell::{env_assign_end, split_segments, split_ws, strip_quotes, strip_runners};
use super::{is_ascii_alpha, is_ascii_digit};
use crate::utf16::{
    contains_ascii_word, eq_ascii, eq_ascii_ci, is_js_whitespace, is_js_word, push_ascii,
    starts_with_ascii, trim,
};

pub const KIND_GIT_STATUS: u16 = 1 << 0;
pub const KIND_PROGRESS: u16 = 1 << 1;
pub const KIND_GIT_LOG: u16 = 1 << 2;
pub const KIND_GIT_DIFF: u16 = 1 << 3;
pub const KIND_GIT_BRANCH: u16 = 1 << 4;
pub const KIND_LS: u16 = 1 << 5;
pub const KIND_WC: u16 = 1 << 6;
pub const KIND_GREP: u16 = 1 << 7;
pub const KIND_TEST: u16 = 1 << 8;

const TEST_PROGRAMS: &[&[u8]] = &[
    b"pytest", b"py.test", b"jest", b"vitest", b"mocha", b"ava", b"tap", b"rspec", b"phpunit",
];
const PKG_MANAGERS: &[&[u8]] = &[b"npm", b"pnpm", b"yarn", b"bun"];

pub(crate) struct Classified {
    pub kinds: u16,
    pub ordered_kinds: Vec<&'static str>,
    pub prog: Vec<u16>,
    pub sub: Vec<u16>,
    pub flags: Vec<Vec<u16>>,
    pub text: Vec<u16>,
}

impl Classified {
    pub fn has_flag(&self, flag: &[u8]) -> bool {
        self.flags.iter().any(|f| eq_ascii(f, flag))
    }

    pub fn prog_eq(&self, name: &[u8]) -> bool {
        eq_ascii(&self.prog, name)
    }

    pub fn sub_in(&self, names: &[&[u8]]) -> bool {
        names.iter().any(|&n| eq_ascii(&self.sub, n))
    }
}

pub(crate) fn cmd_has_flag(segs: &[Classified], flag: &[u8]) -> bool {
    segs.iter().any(|c| c.has_flag(flag))
}

fn extract_prog(words: &[&[u16]]) -> Vec<u16> {
    let raw = words.first().copied().unwrap_or(&[]);
    let after_sep = match raw
        .iter()
        .rposition(|&u| u == u16::from(b'/') || u == u16::from(b'\\'))
    {
        Some(idx) => &raw[idx + 1..],
        None => raw,
    };
    let n = after_sep.len();
    if n >= 4
        && (eq_ascii_ci(&after_sep[n - 4..], b".exe") || eq_ascii_ci(&after_sep[n - 4..], b".cmd"))
    {
        after_sep[..n - 4].to_vec()
    } else {
        after_sep.to_vec()
    }
}

fn extract_subcommand_and_flags(words: &[&[u16]]) -> (Vec<u16>, Vec<Vec<u16>>) {
    let mut sub = Vec::new();
    let mut i = 1;
    while i < words.len() {
        let w = words[i];
        if w.len() == 2 && w[0] == u16::from(b'-') && matches!(w[1], 0x0043 | 0x0063) {
            i += 2;
            continue;
        }
        if !w.starts_with(&[u16::from(b'-')]) {
            sub = w.to_vec();
            break;
        }
        i += 1;
    }

    let mut flags = Vec::new();
    for &w in words.iter().skip(1) {
        if w.len() >= 3 && w[0] == u16::from(b'-') && w[1] == u16::from(b'-') && is_js_word(w[2]) {
            let eq_end = w
                .iter()
                .position(|&u| u == u16::from(b'='))
                .unwrap_or(w.len());
            flags.push(w[..eq_end].to_vec());
        } else if w.len() >= 2
            && w[0] == u16::from(b'-')
            && w[1..].iter().all(|&u| is_ascii_alpha(u))
        {
            flags.extend(w[1..].iter().map(|&ch| vec![ch]));
        }
    }
    (sub, flags)
}

pub(crate) fn classify(segment: &[u16]) -> Option<Classified> {
    let parts: Vec<&[u16]> = segment.split(|&u| u == u16::from(b'|')).map(trim).collect();
    for p in parts.iter().skip(1) {
        let first = p.split(|&u| is_js_whitespace(u)).next().unwrap_or(&[]);
        if !eq_ascii(first, b"head") && !eq_ascii(first, b"tail") {
            return None;
        }
    }
    let text = strip_runners(parts[0]);
    let words: Vec<&[u16]> = split_ws(&text)
        .into_iter()
        .filter(|w| {
            !w.is_empty()
                && !matches!(w[0], 0x003C | 0x003E | 0x0026)
                && !(is_ascii_digit(w[0]) && w.get(1) == Some(&0x003E))
        })
        .collect();
    let prog = extract_prog(&words);
    if eq_ascii(&prog, b"rtk") {
        return None;
    }
    let (sub, flags) = extract_subcommand_and_flags(&words);
    let mut c = Classified {
        kinds: 0,
        ordered_kinds: Vec::new(),
        prog,
        sub,
        flags,
        text,
    };
    compute_kinds(&mut c);
    (c.kinds != 0).then_some(c)
}

fn contains_ws_flag(text: &[u16], flag: &[u8]) -> bool {
    (1..text.len()).any(|i| {
        is_js_whitespace(text[i - 1])
            && starts_with_ascii(&text[i..], flag)
            && (i + flag.len() == text.len() || !is_js_word(text[i + flag.len()]))
    })
}

fn has_git_log_skip_flag(text: &[u16]) -> bool {
    [&b"--format"[..], b"--pretty", b"--oneline", b"--graph"]
        .iter()
        .any(|pat| {
            (0..text.len()).any(|i| {
                starts_with_ascii(&text[i..], pat)
                    && (i + pat.len() == text.len() || !is_js_word(text[i + pat.len()]))
            })
        })
}

fn is_pip_prog(prog: &[u16]) -> bool {
    if !starts_with_ascii(prog, b"pip") {
        return false;
    }
    let rest = &prog[3..];
    if rest.is_empty() || rest.iter().all(|&u| is_ascii_digit(u)) {
        return true;
    }
    rest.iter()
        .position(|&u| u == u16::from(b'.'))
        .is_some_and(|dot| {
            rest[..dot].iter().all(|&u| is_ascii_digit(u))
                && !rest[dot + 1..].is_empty()
                && rest[dot + 1..].iter().all(|&u| is_ascii_digit(u))
        })
}

fn is_pkg_run_test(c: &Classified) -> bool {
    if !PKG_MANAGERS.iter().any(|&p| c.prog_eq(p)) || !c.sub_in(&[b"run", b"run-script"]) {
        return false;
    }
    (1..c.text.len()).any(|i| {
        if !is_js_whitespace(c.text[i - 1]) {
            return false;
        }
        let r = &c.text[i..];
        let after = if starts_with_ascii(r, b"run-script") {
            10
        } else if starts_with_ascii(r, b"run") {
            3
        } else {
            0
        };
        if after == 0 || !r.get(after).is_some_and(|&u| is_js_whitespace(u)) {
            return false;
        }
        let mut k = after;
        while k < r.len() && is_js_whitespace(r[k]) {
            k += 1;
        }
        starts_with_ascii(&r[k..], b"test")
    })
}

fn is_test_cmd(c: &Classified) -> bool {
    if TEST_PROGRAMS.iter().any(|&p| c.prog_eq(p))
        || (c.prog_eq(b"node") && contains_ws_flag(&c.text, b"--test"))
        || is_pkg_run_test(c)
    {
        return true;
    }
    if c.prog_eq(b"go") || c.prog_eq(b"deno") || c.prog_eq(b"dotnet") {
        c.sub_in(&[b"test"])
    } else if PKG_MANAGERS.iter().any(|&p| c.prog_eq(p)) {
        c.sub_in(&[b"test", b"t"])
    } else if c.prog_eq(b"cargo") {
        c.sub_in(&[b"test", b"nextest"])
    } else if c.prog_eq(b"make") {
        contains_ascii_word(&c.sub, b"test") || contains_ascii_word(&c.sub, b"check")
    } else {
        false
    }
}

fn is_progress_cmd(c: &Classified) -> bool {
    if c.prog_eq(b"docker-compose") || is_pip_prog(&c.prog) {
        return true;
    }
    if PKG_MANAGERS.iter().any(|&p| c.prog_eq(p)) {
        c.sub_in(&[b"install", b"i", b"ci", b"add", b"update", b"upgrade"])
    } else if c.prog_eq(b"uv") {
        c.sub_in(&[b"pip", b"sync", b"add"])
    } else if c.prog_eq(b"poetry") {
        c.sub_in(&[b"install", b"add", b"update"])
    } else if c.prog_eq(b"cargo") {
        c.sub_in(&[
            b"build", b"check", b"run", b"test", b"nextest", b"clippy", b"install", b"update",
            b"fetch", b"doc",
        ])
    } else if c.prog_eq(b"go") {
        c.sub_in(&[
            b"build", b"test", b"get", b"mod", b"run", b"install", b"vet",
        ])
    } else if c.prog_eq(b"docker") {
        c.sub_in(&[b"build", b"pull", b"compose", b"buildx"])
    } else if c.prog_eq(b"bundle") || c.prog_eq(b"composer") {
        c.sub_in(&[b"install", b"update"])
    } else {
        false
    }
}

fn is_grep_cmd(c: &Classified) -> bool {
    c.prog_eq(b"rg")
        || ((c.prog_eq(b"grep") || c.prog_eq(b"egrep"))
            && (c.has_flag(b"n") || c.has_flag(b"--line-number"))
            && (c.has_flag(b"r")
                || c.has_flag(b"R")
                || c.has_flag(b"H")
                || c.has_flag(b"--recursive")))
}

fn push_kind(c: &mut Classified, bit: u16, name: &'static str) {
    c.kinds |= bit;
    debug_assert!(!c.ordered_kinds.contains(&name));
    c.ordered_kinds.push(name);
}

fn compute_git_kinds(c: &mut Classified) {
    if !c.prog_eq(b"git") {
        return;
    }
    if c.sub_in(&[b"status"])
        && !c.has_flag(b"s")
        && !c.has_flag(b"--short")
        && !c.has_flag(b"--porcelain")
    {
        push_kind(c, KIND_GIT_STATUS, "git-status");
    }
    if c.sub_in(&[b"push", b"pull", b"fetch", b"clone"]) {
        push_kind(c, KIND_PROGRESS, "progress");
    }
    if c.sub_in(&[b"log", b"show"]) && !has_git_log_skip_flag(&c.text) {
        push_kind(c, KIND_GIT_LOG, "git-log");
    }
    if c.sub_in(&[b"diff", b"show", b"log"]) {
        push_kind(c, KIND_GIT_DIFF, "git-diff");
    }
    if c.sub_in(&[b"branch"]) && !c.has_flag(b"v") && !c.has_flag(b"--verbose") {
        push_kind(c, KIND_GIT_BRANCH, "git-branch");
    }
}

/// Evaluates rules in exact JS `KIND_RULES` order so `Set` insertion order matches verbatim.
fn compute_kinds(c: &mut Classified) {
    compute_git_kinds(c);
    if c.prog_eq(b"ls") && c.has_flag(b"l") {
        push_kind(c, KIND_LS, "ls");
    }
    if c.prog_eq(b"wc") {
        push_kind(c, KIND_WC, "wc");
    }
    if is_grep_cmd(c) {
        push_kind(c, KIND_GREP, "grep");
    }
    if is_test_cmd(c) {
        push_kind(c, KIND_TEST, "test");
    }
    if is_progress_cmd(c) {
        push_kind(c, KIND_PROGRESS, "progress");
    }
}

/// A segment that prints nothing when it succeeds: `true`, `:`, `cd` other
/// than `cd -`, `export NAME`, or assignments alone.
fn is_silent(seg: &[u16]) -> bool {
    let words = split_ws(seg);
    match words.as_slice() {
        [w] if eq_ascii(w, b"true") || eq_ascii(w, b":") => true,
        [cd, rest @ ..] if eq_ascii(cd, b"cd") => !rest.iter().any(|w| eq_ascii(w, b"-")),
        [export, names @ ..] if eq_ascii(export, b"export") => {
            !names.is_empty()
                && names
                    .iter()
                    .all(|w| is_ascii_alpha(w[0]) || w[0] == u16::from(b'_'))
        }
        _ => {
            let mut s = seg.to_vec();
            s.push(u16::from(b' '));
            env_assign_end(&s, 0) == s.len()
        }
    }
}

/// Blanks each backslash-newline, which continues a line, so it does not
/// split a segment. An even run of backslashes escapes itself instead.
fn join_continued_lines(s: &mut [u16]) {
    let mut from = 0;
    while let Some(p) = s[from..].iter().position(|&u| u == 0x000A) {
        let lf = from + p;
        let end = lf - usize::from(lf > 0 && s[lf - 1] == 0x000D);
        let slashes = s[..end].iter().rev().take_while(|&&u| u == 0x005C).count();
        if !slashes.is_multiple_of(2) {
            s[end - 1..=lf].fill(u16::from(b' '));
        }
        from = lf + 1;
    }
}

/// The classified segments of `command`, or `None` when a segment that
/// prints is not recognised: the filters run over the whole call's output
/// and would rewrite that segment's lines too. A command substitution can
/// print from any segment, so with one no segment counts as silent.
pub(crate) fn classified_segments(command: &[u16]) -> Option<Vec<Classified>> {
    let substitutes =
        command.contains(&0x0060) || command.windows(2).any(|w| w == [0x0024, 0x0028]);
    let mut stripped = strip_quotes(command);
    join_continued_lines(&mut stripped);
    let mut segs = Vec::new();
    for seg in split_segments(&stripped) {
        let t = trim(seg);
        if t.is_empty() || (!substitutes && is_silent(t)) {
            continue;
        }
        segs.push(classify(t)?);
    }
    Some(segs)
}

#[must_use]
pub fn kinds_for(command: &[u16]) -> u16 {
    classified_segments(command).map_or(0, |segs| segs.iter().fold(0, |k, c| k | c.kinds))
}

#[must_use]
pub fn kinds_for_csv(command: &[u16]) -> Option<Vec<u16>> {
    let mut names: Vec<&'static str> = Vec::new();
    for c in classified_segments(command)? {
        for name in c.ordered_kinds {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    if names.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for (i, name) in names.iter().enumerate() {
        if i > 0 {
            out.push(u16::from(b','));
        }
        push_ascii(&mut out, name);
    }
    Some(out)
}

#[must_use]
pub fn wrappable(segment: &[u16]) -> bool {
    let stripped = strip_quotes(segment);
    let Some(c) = classify(trim(&stripped)) else {
        return false;
    };
    let has_watch = (0..c.text.len()).any(|i| {
        starts_with_ascii(&c.text[i..], b"--watch")
            && (i + 7 == c.text.len() || !is_js_word(c.text[i + 7]))
    });
    if has_watch {
        return false;
    }
    if c.kinds & KIND_TEST != 0 {
        return true;
    }
    (c.kinds & KIND_PROGRESS != 0)
        && !c.prog_eq(b"git")
        && !c.prog_eq(b"docker")
        && !c.prog_eq(b"docker-compose")
        && !eq_ascii(&c.sub, b"run")
}

#[cfg(test)]
mod tests {
    use super::{
        KIND_GIT_BRANCH, KIND_GIT_DIFF, KIND_GIT_LOG, KIND_GIT_STATUS, KIND_GREP, KIND_PROGRESS,
        KIND_TEST, KIND_WC, kinds_for, kinds_for_csv, wrappable,
    };
    use crate::utf16::{str_from_u16_lossy, u16_from_str};

    #[test]
    fn r_commands_map_to_their_filter_kinds() {
        let log = KIND_GIT_LOG | KIND_GIT_DIFF;
        let cases: &[(&str, u16)] = &[
            // Program paths, Windows suffixes and git's `-C`/`-c` options.
            ("/usr/bin/git status", KIND_GIT_STATUS),
            ("C:\\Tools\\Git\\cmd\\git.exe log -3", log),
            ("npm.cmd ci", KIND_PROGRESS),
            ("git -C services/api status", KIND_GIT_STATUS),
            ("git -c core.pager=cat branch", KIND_GIT_BRANCH),
            // Flags that opt out of a compactor.
            ("git status --porcelain=v2", 0),
            ("git status -s", 0),
            ("git branch --verbose", 0),
            ("git branch -a", KIND_GIT_BRANCH),
            ("git diff --stat", KIND_GIT_DIFF),
            ("git show --stat HEAD~1", log),
            ("git log --oneline -10", KIND_GIT_DIFF),
            ("git log --format=%h%x09%s", KIND_GIT_DIFF),
            ("git log --graph --all", KIND_GIT_DIFF),
            // Pipes: only `head` and `tail` keep a command filterable.
            ("git log -5 | head -n 40", log),
            ("git log | grep fixup", 0),
            ("cargo test 2>&1 | tail -n 20", KIND_TEST | KIND_PROGRESS),
            ("rtk git status", 0),
        ];
        for &(cmd, kinds) in cases {
            assert_eq!(kinds_for(&u16_from_str(cmd)), kinds, "command: {cmd:?}");
        }
    }

    #[test]
    fn r_runner_installer_and_search_commands_map_to_their_filter_kinds() {
        let cases: &[(&str, u16)] = &[
            // Test runners.
            ("node --test tests/", KIND_TEST),
            ("node scripts/build.js", 0),
            ("pytest -x tests/", KIND_TEST),
            ("npx vitest run", KIND_TEST),
            ("npm run test", KIND_TEST),
            ("npm run-script test:unit", KIND_TEST),
            ("pnpm run  test", KIND_TEST),
            ("npm run build", 0),
            ("npm run", 0),
            ("pnpm t", KIND_TEST),
            ("yarn test", KIND_TEST),
            ("make check", KIND_TEST),
            ("make test-unit", KIND_TEST),
            ("make build", 0),
            ("deno test", KIND_TEST),
            ("go test ./...", KIND_TEST | KIND_PROGRESS),
            ("uv run pytest -q", KIND_TEST),
            // Installers and builds that print progress.
            ("go vet ./...", KIND_PROGRESS),
            ("npm ci", KIND_PROGRESS),
            ("yarn add left-pad", KIND_PROGRESS),
            ("pip3.12 install requests", KIND_PROGRESS),
            ("python -m pip install requests", KIND_PROGRESS),
            ("pipx install black", 0),
            ("pip3.x install black", 0),
            ("uv pip sync requirements.txt", KIND_PROGRESS),
            ("poetry install", KIND_PROGRESS),
            ("docker build -t widget .", KIND_PROGRESS),
            ("docker run widget", 0),
            ("composer install", KIND_PROGRESS),
            ("bundle install", KIND_PROGRESS),
        ];
        for &(cmd, kinds) in cases {
            assert_eq!(kinds_for(&u16_from_str(cmd)), kinds, "command: {cmd:?}");
        }
    }

    #[test]
    fn r_search_and_count_commands_map_to_their_filter_kinds() {
        let cases: &[(&str, u16)] = &[
            // Searches and counts.
            ("grep -rn TODO src", KIND_GREP),
            ("grep --line-number --recursive TODO src", KIND_GREP),
            ("grep -nH TODO notes.md", KIND_GREP),
            ("egrep -n TODO notes.md", 0),
            ("grep TODO notes.md", 0),
            ("rg TODO", KIND_GREP),
            ("wc -l src/main.rs src/lib.rs", KIND_WC),
            // Segments that print nothing are skipped.
            ("cd services/api && npm test", KIND_TEST),
            ("npm test &&", KIND_TEST),
            ("   ", 0),
        ];
        for &(cmd, kinds) in cases {
            assert_eq!(kinds_for(&u16_from_str(cmd)), kinds, "command: {cmd:?}");
        }
    }

    #[test]
    fn r_a_chain_is_filtered_only_when_each_command_that_prints_is_recognised() {
        let cases: &[(&str, u16)] = &[
            // Another command's output would go through the filter too.
            ("git status && cat m.py", 0),
            ("cat m.py; git status", 0),
            ("git diff; cat fix.patch", 0),
            ("git status\ncat m.py", 0),
            ("npm test || echo FAILED", 0),
            ("git status | cat && git log -3", 0),
            ("git status & cat m.py", 0),
            ("git status -s && git log -3", 0),
            // Subshells, groups and substitutions do not classify.
            ("(cd app && git status)", 0),
            ("{ git status; cat m.py; }", 0),
            ("cd \"$(git rev-parse --show-toplevel)\" && git status", 0),
            ("cd `git rev-parse --show-toplevel` && git status", 0),
            // Silent forms that print after all.
            ("cd - && git status", 0),
            ("export -p; git status", 0),
            ("export; git status", 0),
            ("git status && : x", 0),
            // An even run of backslashes before a newline ends the line.
            ("git status \\\\\ncat m.py", 0),
            ("git status \\\n  && cat m.py", 0),
            // Quoted separators, silent segments and continued lines.
            (
                "git log --grep \"a; cat b\" -3",
                KIND_GIT_LOG | KIND_GIT_DIFF,
            ),
            ("cd app && git status", KIND_GIT_STATUS),
            ("cd \"my app\"; git status;", KIND_GIT_STATUS),
            ("cd && git status", KIND_GIT_STATUS),
            ("export CI=1 NODE_ENV=test && npm test", KIND_TEST),
            ("CI=1; NAME=\"a b\"; npm test", KIND_TEST),
            ("git status && true", KIND_GIT_STATUS),
            ("git status; :", KIND_GIT_STATUS),
            ("git status &", KIND_GIT_STATUS),
            ("npm test &> out.log; cd ..", KIND_TEST),
            ("npm test 2>&1 | tail -n 5", KIND_TEST),
            ("pytest tests/ \\\n  -k foo -q", KIND_TEST),
            ("git status \\\r\n  --long", KIND_GIT_STATUS),
            (
                "cargo test && git status",
                KIND_TEST | KIND_PROGRESS | KIND_GIT_STATUS,
            ),
        ];
        for &(cmd, kinds) in cases {
            assert_eq!(kinds_for(&u16_from_str(cmd)), kinds, "command: {cmd:?}");
        }
    }

    #[test]
    fn r_kind_names_list_each_kind_once_in_first_seen_order() {
        let csv = |cmd: &str| kinds_for_csv(&u16_from_str(cmd)).map(|v| str_from_u16_lossy(&v));
        assert_eq!(csv("  "), None);
        assert_eq!(csv("echo hello"), None);
        assert_eq!(csv("git status && cat m.py"), None);
        assert_eq!(
            csv("cd services/api && cargo build && cargo test").as_deref(),
            Some("progress,test")
        );
        assert_eq!(csv("git show HEAD").as_deref(), Some("git-log,git-diff"));
        assert_eq!(
            csv("go test ./... | tail -n 30").as_deref(),
            Some("test,progress")
        );
    }

    #[test]
    fn r_only_tests_and_plain_installs_are_wrappable() {
        let cases: &[(&str, bool)] = &[
            ("echo hello", false),
            ("ls -la | grep notes", false),
            ("jest --watch", false),
            ("vitest --watchAll=false", true),
            ("uv run pytest -q", true),
            ("npm install", true),
            ("docker build -t widget .", false),
            ("docker-compose pull", false),
            ("cargo run --release", false),
            ("grep -rn TODO src", false),
        ];
        for &(cmd, expected) in cases {
            assert_eq!(wrappable(&u16_from_str(cmd)), expected, "command: {cmd:?}");
        }
    }
}
