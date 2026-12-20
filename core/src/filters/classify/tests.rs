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

fn assert_kinds(cases: &[(&str, u16)]) {
    for &(cmd, kinds) in cases {
        assert_eq!(kinds_for(&u16_from_str(cmd)), kinds, "command: {cmd:?}");
    }
}

#[test]
fn r_a_chain_is_filtered_only_when_each_command_that_prints_is_recognised() {
    assert_kinds(&[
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
        ("cd \"-\" && git status", 0),
        ("cd '-' && git status", 0),
        ("cd \\- && git status", 0),
        ("cd app \\- && git status", 0),
        ("cd app | cat m.py && git status", 0),
        ("export -p; git status", 0),
        ("export; git status", 0),
        ("git status && : x", 0),
        // An even run of backslashes before a newline ends the line, and a
        // backslash does not continue a comment.
        ("git status \\\\\ncat m.py", 0),
        ("git status \\\n  && cat m.py", 0),
        ("git status # note \\\ncat m.py", 0),
        // An escaped quote outside quotes pairs with no quote.
        ("git log --grep=\\' ; cat m.py ; git log --grep=\\'", 0),
        ("git status \\\"; cat m.py; \\\"", 0),
        // ANSI-C quoting pairs its quotes unlike `strip_quotes`.
        ("echo $'it\\'s'", 0),
        ("git status $'it\\'s'", 0),
        ("git status $'a'", 0),
        // A quote in a comment opens no quoted run.
        ("git status # don't\ncat m.py # it's here", 0),
        ("git status # \"draft\ncat m.py", 0),
    ]);
}

#[test]
fn r_a_chain_is_filtered_only_when_one_command_prints() {
    assert_kinds(&[
        ("git log -3 && git show HEAD:m.py", 0),
        ("git status && git diff", 0),
        ("npm test && git log -3", 0),
        ("cargo build && cargo test", 0),
        ("cargo test && git status", 0),
        // Filters that read across lines would treat 2 outputs as one.
        ("git log -1 && git show HEAD", 0),
        ("go test -v ./... ; cargo test", 0),
        ("cargo test && cargo test --doc", 0),
        ("cd app && cargo test", KIND_TEST | KIND_PROGRESS),
    ]);
}

#[test]
fn r_git_show_is_filtered_only_when_it_prints_a_commit() {
    let log = KIND_GIT_LOG | KIND_GIT_DIFF;
    assert_kinds(&[
        ("git show", log),
        ("git show HEAD~1", log),
        ("git show --stat main^2 v1.2..v1.3 @{1}", log),
        ("git show 0123abc~1", log),
        ("git -C \"my repo\" show HEAD~1", log),
        ("git show --date=format:%F HEAD~1", log),
        // A file, a tree, a hash that may name a blob, or an unknown word.
        ("git show HEAD:m.py", 0),
        ("git show \"HEAD:my file.py\"", 0),
        ("git show HEAD^{tree}", 0),
        ("git show 0123abc", 0),
        ("git show DEADBEEF", 0),
        ("git show $spec", 0),
        ("git show `cat ref`", 0),
        ("git show 'HEAD'", 0),
    ]);
}

#[test]
fn r_silent_commands_quotes_and_continued_lines_keep_a_call_filtered() {
    assert_kinds(&[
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
        ("git log --grep \"it\\'s\" -3", KIND_GIT_LOG | KIND_GIT_DIFF),
    ]);
}

#[test]
fn r_kind_names_list_each_kind_once_in_first_seen_order() {
    let csv = |cmd: &str| kinds_for_csv(&u16_from_str(cmd)).map(|v| str_from_u16_lossy(&v));
    assert_eq!(csv("  "), None);
    assert_eq!(csv("echo hello"), None);
    assert_eq!(csv("git status && cat m.py"), None);
    assert_eq!(csv("cd services/api && cargo build && cargo test"), None);
    assert_eq!(
        csv("cd services/api && cargo test && cargo test --doc"),
        None
    );
    assert_eq!(
        csv("cd services/api && cargo test").as_deref(),
        Some("test,progress")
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
        ("npm test $'it\\'s'", false),
    ];
    for &(cmd, expected) in cases {
        assert_eq!(wrappable(&u16_from_str(cmd)), expected, "command: {cmd:?}");
    }
}
