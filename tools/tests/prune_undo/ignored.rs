// SPDX-License-Identifier: Apache-2.0

//! Regression tests for gitignored non-build files changed by a `prune` check.

use super::{LIB_D, MANIFEST, TempDir, UTIL_D, clean, git, once_cut, prune, read, repo, write};

fn ignored_repo() -> TempDir {
    let ignore = "/target\nCargo.lock\n.env\n.env.new\nlocal/\n";
    let d = repo(&[
        ("Cargo.toml", MANIFEST),
        (".gitignore", ignore),
        ("src/lib.rs", LIB_D),
        ("src/util.rs", UTIL_D),
        ("other.txt", "x\n"),
    ]);
    write(&d.path().join(".env"), "SECRET=1\n");
    write(&d.path().join("local/notes.txt"), "keep\n");
    d
}

#[test]
fn baseline_check_mutating_ignored_and_tracked_files_stops_and_undoes() {
    let d = ignored_repo();
    let dir = d.path();
    let base = prune(
        dir,
        &[
            "--apply",
            "--",
            "git",
            "-c",
            "alias.chk=!echo T >> other.txt && git add -f .env && echo BAD > .env && echo N > local/notes.txt; echo 'test result: ok. 1 passed;'",
            "chk",
        ],
    );
    assert!(
        base.stderr.contains("other.txt")
            && base.stderr.contains(".env")
            && base.stderr.contains("local/notes.txt")
            && base.stderr.matches(".env").count() == 1,
        "{}",
        base.stderr
    );
    assert_eq!(prune(dir, &["undo"]).code, 0);
    git(dir, &["reset", "-q"]);
    assert_eq!(read(dir, "other.txt"), "x\n");
    assert_eq!(read(dir, ".env"), "SECRET=1\n");
    assert_eq!(read(dir, "local/notes.txt"), "keep\n");
    clean(dir);
}

#[test]
fn ignored_non_build_files_changed_by_a_check_stop_and_undo_whilst_target_is_allowed() {
    let d = ignored_repo();
    let dir = d.path();
    for (script, expected) in [
        ("echo MUTATED > .env", &[".env"][..]),
        ("rm .env", &[".env"]),
        ("echo NEW > .env.new", &[".env.new"]),
        ("echo CHANGED > local/notes.txt", &["local/notes.txt"]),
        (
            "echo T >> other.txt && git add -f .env && echo STAGED > .env && echo N > local/notes.txt",
            &["other.txt", ".env", "local/notes.txt"],
        ),
    ] {
        let out = once_cut(dir, script);
        for name in expected {
            assert!(out.stderr.contains(name), "{script}: {}", out.stderr);
        }
        if expected.contains(&".env") {
            assert_eq!(
                out.stderr.matches(".env").count(),
                1,
                "{script}: {}",
                out.stderr
            );
        }
        assert_eq!(prune(dir, &["undo"]).code, 0, "{script}");
        git(dir, &["reset", "-q"]);
        assert_eq!(read(dir, "other.txt"), "x\n", "{script}");
        assert_eq!(read(dir, ".env"), "SECRET=1\n", "{script}");
        assert_eq!(read(dir, "local/notes.txt"), "keep\n", "{script}");
        assert!(!dir.join(".env.new").exists(), "{script}");
        clean(dir);
    }
    let ok = once_cut(
        dir,
        "mkdir -p target/extra && echo ok > target/extra/out.txt",
    );
    assert_eq!(ok.code, 0, "{}", ok.stderr);
    assert_eq!(prune(dir, &["undo"]).code, 0);
    clean(dir);
}
