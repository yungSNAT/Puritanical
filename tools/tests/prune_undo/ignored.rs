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

#[test]
fn removing_cachedir_tag_does_not_delete_existing_cache_files_and_oversized_file_stops_safely() {
    let ignore = "/target\nCargo.lock\ncache/\nbig.bin\n";
    let d = repo(&[
        ("Cargo.toml", MANIFEST),
        (".gitignore", ignore),
        ("src/lib.rs", LIB_D),
        ("src/util.rs", UTIL_D),
    ]);
    let dir = d.path();
    write(&dir.join("cache/CACHEDIR.TAG"), "Signature");
    write(&dir.join("cache/keep.dat"), "precious");
    std::fs::write(dir.join("big.bin"), vec![b'x'; 1024 * 1024 + 1]).expect("big");

    let ok = once_cut(dir, "rm cache/CACHEDIR.TAG");
    assert_eq!(ok.code, 0, "{}", ok.stderr);
    assert_eq!(prune(dir, &["undo"]).code, 0);
    assert_eq!(read(dir, "cache/keep.dat"), "precious");
    clean(dir);

    let big = once_cut(dir, "echo small > big.bin");
    assert!(
        big.stderr.contains("big.bin") && big.stderr.contains("exceeds snapshot size limit"),
        "{}",
        big.stderr
    );
    assert_eq!(prune(dir, &["undo"]).code, 0);
    assert_eq!(read(dir, "big.bin"), "small\n");
    clean(dir);
}

#[cfg(unix)]
#[test]
fn unix_journal_is_private_and_preserves_env_mode() {
    use std::os::unix::fs::PermissionsExt;

    let d = ignored_repo();
    let dir = d.path();
    let env_path = dir.join(".env");
    std::fs::set_permissions(&env_path, std::fs::Permissions::from_mode(0o600)).expect("chmod");

    for script in ["rm .env", "chmod 644 .env"] {
        let out = once_cut(dir, script);
        assert!(out.stderr.contains(".env"), "{script}: {}", out.stderr);
        let jdir = dir.join(".puritanical-prune");
        assert_eq!(
            std::fs::symlink_metadata(&jdir)
                .expect("jdir")
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(prune(dir, &["undo"]).code, 0, "{script}");
        assert_eq!(read(dir, ".env"), "SECRET=1\n", "{script}");
        assert_eq!(
            std::fs::symlink_metadata(&env_path)
                .expect("env")
                .permissions()
                .mode()
                & 0o777,
            0o600,
            "{script}"
        );
        clean(dir);
    }
}

#[cfg(unix)]
#[test]
fn unix_fifo_replacement_does_not_block_and_restores_after_removal() {
    let d = ignored_repo();
    let dir = d.path();
    let env_path = dir.join(".env");

    let fifo = once_cut(dir, "rm .env && mkfifo .env");
    assert!(
        fifo.stderr
            .contains("a special file where a file or link was"),
        "{}",
        fifo.stderr
    );
    assert_ne!(prune(dir, &["undo"]).code, 0);
    std::fs::remove_file(&env_path).expect("rm fifo");
    assert_eq!(prune(dir, &["undo"]).code, 0);
    assert_eq!(read(dir, ".env"), "SECRET=1\n");
    clean(dir);
}

#[cfg(unix)]
#[test]
fn unix_unreadable_ignored_file_still_records_tracked_edits() {
    use std::os::unix::fs::PermissionsExt;

    let d = ignored_repo();
    let dir = d.path();
    let locked = dir.join("local/locked.txt");
    let unlock = || {
        let _ = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o600));
        let _ = std::fs::remove_file(&locked);
    };

    let unreadable = once_cut(
        dir,
        "echo T >> other.txt && echo secret > local/locked.txt && chmod 000 local/locked.txt",
    );
    assert!(
        unreadable.stderr.contains("other.txt")
            && unreadable.stderr.contains("checking ignored files failed"),
        "{}",
        unreadable.stderr
    );
    unlock();
    assert_eq!(prune(dir, &["undo"]).code, 0);
    assert_eq!(read(dir, "other.txt"), "x\n");
    clean(dir);

    let only_unreadable = once_cut(
        dir,
        "echo secret > local/locked.txt && chmod 000 local/locked.txt",
    );
    assert!(
        only_unreadable
            .stderr
            .contains("checking ignored files failed"),
        "{}",
        only_unreadable.stderr
    );
    unlock();
    clean(dir);
}

#[cfg(unix)]
#[test]
fn unix_baseline_unreadable_ignored_file_reports_error() {
    use std::os::unix::fs::PermissionsExt;

    let d = ignored_repo();
    let dir = d.path();
    let locked = dir.join("local/locked.txt");
    let out = prune(
        dir,
        &[
            "--apply",
            "--",
            "git",
            "-c",
            "alias.chk=!echo secret > local/locked.txt && chmod 000 local/locked.txt; echo 'test result: ok. 1 passed;'",
            "chk",
        ],
    );
    assert!(
        out.stderr.contains("checking ignored files failed"),
        "{}",
        out.stderr
    );
    let _ = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o600));
    let _ = std::fs::remove_file(&locked);
    clean(dir);
}
