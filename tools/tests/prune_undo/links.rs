// SPDX-License-Identifier: Apache-2.0

//! Symlink journalling and undo safety tests across Unix and Windows.

use super::{
    FOR_UNDO, IGNORE, Journal, LIB_D, MANIFEST, TempDir, UTIL_D, clean, commit, fs, git, once_cut,
    prune, read, repo, repo_d, stopped, write,
};
use std::path::{Path, PathBuf};

#[cfg(unix)]
fn make_symlink(target: impl AsRef<Path>, link: impl AsRef<Path>, _is_dir: bool) -> bool {
    std::os::unix::fs::symlink(target, link).expect("symlink");
    true
}

#[cfg(windows)]
fn make_symlink(target: impl AsRef<Path>, link: impl AsRef<Path>, is_dir: bool) -> bool {
    let made = if is_dir {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    };
    made.is_ok()
}

fn symlink_repo() -> Option<TempDir> {
    let probe = tempfile::tempdir().expect("probe");
    if !make_symlink("t", probe.path().join("l"), false) {
        return None;
    }
    let d = repo_d();
    git(d.path(), &["config", "core.symlinks", "true"]);
    Some(d)
}

fn sentinel() -> (TempDir, PathBuf) {
    let ext = tempfile::tempdir().expect("ext dir");
    let file = ext.path().join("0");
    write(&file, "SENTINEL");
    (ext, file)
}

/// Safety property: a symbolic link a check makes is journalled as a link
/// (never followed), and `undo` removes it, leaving the tree as it began.
#[test]
fn a_link_the_check_makes_is_journalled_and_undo_removes_it() {
    let Some(d) = symlink_repo() else {
        return;
    };
    let dir = d.path();
    let out = once_cut(
        dir,
        "MSYS=winsymlinks:nativestrict ln -s other.txt link.txt",
    );
    assert_eq!(out.stderr, stopped("link.txt", FOR_UNDO));
    let undo = prune(dir, &["undo"]);
    assert_eq!(undo.code, 0, "{}", undo.stderr);
    assert!(fs::symlink_metadata(dir.join("link.txt")).is_err());
    clean(dir);
}

/// Safety property: a tracked symbolic link the check removes or retargets
/// comes back as the same link (its target from Git), never as a file holding
/// the target's bytes, and `undo` leaves nothing for `git status`.
#[test]
fn a_tracked_link_the_check_changes_is_put_back_as_a_link() {
    let Some(d) = symlink_repo() else {
        return;
    };
    let dir = d.path();
    let nested = if cfg!(windows) {
        "src\\lib.rs"
    } else {
        "src/lib.rs"
    };
    assert!(make_symlink(nested, dir.join("link.txt"), false));
    commit(dir);
    for script in [
        "rm link.txt",
        "rm link.txt && MSYS=winsymlinks:nativestrict ln -s other.txt link.txt",
    ] {
        let out = once_cut(dir, script);
        assert_eq!(out.stderr, stopped("link.txt", FOR_UNDO), "{script}");
        let undo = prune(dir, &["undo"]);
        assert_eq!(undo.code, 0, "{script}: {}", undo.stderr);
        let target = fs::read_link(dir.join("link.txt")).expect("still a link");
        assert_eq!(target, Path::new(nested), "{script}");
        assert_eq!(read(dir, "link.txt"), LIB_D, "{script}");
        clean(dir);
    }
}

/// Safety property: tracked directory symlinks to absolute or chained targets
/// keep their directory kind across `prune undo` on Windows as well as Unix.
#[test]
fn tracked_directory_links_keep_their_kind_across_undo() {
    let Some(d) = symlink_repo() else {
        return;
    };
    let dir = d.path();
    let ext = tempfile::tempdir().expect("ext dir");
    fs::create_dir_all(ext.path().join("deep")).expect("deep");
    write(&ext.path().join("hello.txt"), "hello\n");
    write(&ext.path().join("deep/inner.txt"), "inner\n");
    let through = if cfg!(windows) {
        "ext_dir\\deep"
    } else {
        "ext_dir/deep"
    };
    assert!(make_symlink(ext.path(), dir.join("ext_dir"), true));
    assert!(make_symlink("ext_dir", dir.join("chain_dir"), true));
    assert!(make_symlink(through, dir.join("through_dir"), true));
    commit(dir);
    for script in [
        "rm ext_dir chain_dir through_dir",
        "rm ext_dir chain_dir through_dir && MSYS=winsymlinks:nativestrict ln -s other.txt ext_dir && MSYS=winsymlinks:nativestrict ln -s other.txt chain_dir && MSYS=winsymlinks:nativestrict ln -s other.txt through_dir",
    ] {
        let out = once_cut(dir, script);
        assert!(
            out.stderr.ends_with(&format!("{FOR_UNDO}\n")),
            "{script}: {}",
            out.stderr
        );
        let undo = prune(dir, &["undo"]);
        assert_eq!(undo.code, 0, "{script}: {}", undo.stderr);
        assert_eq!(
            fs::read_to_string(dir.join("ext_dir/hello.txt")).expect("ext_dir"),
            "hello\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("chain_dir/hello.txt")).expect("chain_dir"),
            "hello\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("through_dir/inner.txt")).expect("through_dir"),
            "inner\n"
        );
        clean(dir);
    }
}

#[test]
fn journal_repair_never_follows_symlinked_subfolders_or_files() {
    let Some(d) = symlink_repo() else {
        return;
    };
    let dir = d.path();
    let (ext, file) = sentinel();

    let ext_s = ext.path().display().to_string().replace('\\', "/");
    let script = format!(
        "rm -rf .puritanical-prune/orig && MSYS=winsymlinks:nativestrict ln -s '{ext_s}' .puritanical-prune/orig && echo y >> other.txt"
    );
    let out = once_cut(dir, &script);
    assert_eq!(
        out.stderr,
        stopped("other.txt, .puritanical-prune", FOR_UNDO)
    );
    assert_eq!(fs::read_to_string(&file).expect("sentinel"), "SENTINEL");
    assert_eq!(prune(dir, &["undo"]).code, 0);
    assert_eq!(read(dir, "other.txt"), "x\n");
    clean(dir);

    let sent_s = file.display().to_string().replace('\\', "/");
    let script = format!(
        "rm .puritanical-prune/orig/0 && MSYS=winsymlinks:nativestrict ln -s '{sent_s}' .puritanical-prune/orig/0"
    );
    let out = once_cut(dir, &script);
    assert_eq!(
        out.stderr,
        stopped(".puritanical-prune", "prune's edits were undone")
    );
    assert_eq!(fs::read_to_string(&file).expect("sentinel"), "SENTINEL");
    clean(dir);
}

#[test]
fn undo_refuses_a_symlinked_journal_file() {
    let Some(d) = symlink_repo() else {
        return;
    };
    let dir = d.path();
    let (_ext, file) = sentinel();
    let mut j = Journal::create(dir).expect("create");
    j.write("other.txt", b"y\n").expect("write");
    fs::remove_file(dir.join(".puritanical-prune/journal.json")).expect("rm index");
    assert!(make_symlink(
        &file,
        dir.join(".puritanical-prune/journal.json"),
        false
    ));
    assert!(prune(dir, &["undo"]).stderr.contains("is not a plain file"));
    fs::remove_file(dir.join(".puritanical-prune/journal.json")).expect("rm link");
    j.repair(
        &std::collections::BTreeMap::from([("other.txt".into(), "x\n".into())]),
        &std::collections::BTreeMap::from([("other.txt".into(), "y\n".into())]),
    )
    .expect("repair");
    assert_eq!(prune(dir, &["undo"]).code, 0);
    clean(dir);
}

#[test]
fn replacing_an_existing_file_with_a_symlink_restores_it_and_removes_the_link() {
    let Some(d) = symlink_repo() else {
        return;
    };
    let dir = d.path();
    for (script, target, expect) in [
        (
            "rm other.txt && MSYS=winsymlinks:nativestrict ln -s src/lib.rs other.txt",
            "other.txt",
            "x\n",
        ),
        (
            "rm src/lib.rs && MSYS=winsymlinks:nativestrict ln -s other.txt src/lib.rs",
            "src/lib.rs",
            LIB_D,
        ),
    ] {
        let out = once_cut(dir, script);
        assert_eq!(out.stderr, stopped(target, FOR_UNDO), "{script}");
        let undo = prune(dir, &["undo"]);
        assert_eq!(undo.code, 0, "{script}: {}", undo.stderr);
        assert_eq!(read(dir, target), expect, "{script}");
        clean(dir);
    }
}

#[test]
fn replacing_a_tracked_directory_with_a_symlink_or_file_restores_it() {
    if symlink_repo().is_none() {
        return;
    }
    let d = repo(&[
        ("Cargo.toml", MANIFEST),
        (".gitignore", IGNORE),
        ("src/lib.rs", LIB_D),
        ("src/util.rs", UTIL_D),
        ("sub/a.txt", "a\n"),
    ]);
    let dir = d.path();
    git(dir, &["config", "core.symlinks", "true"]);

    let out = once_cut(
        dir,
        "rm -rf sub && MSYS=winsymlinks:nativestrict ln -s src sub",
    );
    assert_eq!(out.stderr, stopped("sub/a.txt, sub", FOR_UNDO));
    let undo = prune(dir, &["undo"]);
    assert_eq!(undo.code, 0, "{}", undo.stderr);
    assert_eq!(read(dir, "sub/a.txt"), "a\n");
    clean(dir);

    let out = once_cut(dir, "rm -rf sub && echo hi > sub");
    assert!(
        out.stderr.ends_with(&format!("{FOR_UNDO}\n")),
        "{}",
        out.stderr
    );
    let undo = prune(dir, &["undo"]);
    assert_eq!(undo.code, 0, "{}", undo.stderr);
    assert_eq!(read(dir, "sub/a.txt"), "a\n");
    clean(dir);
}

#[test]
fn baseline_error_is_preserved_when_journal_clear_refuses_a_symlink() {
    let Some(d) = symlink_repo() else {
        return;
    };
    let dir = d.path();
    let (ext, file) = sentinel();
    let ext_s = ext.path().display().to_string().replace('\\', "/");
    let alias = format!(
        "alias.chk=!rm -rf .puritanical-prune/orig && MSYS=winsymlinks:nativestrict ln -s '{ext_s}' .puritanical-prune/orig && exit 1"
    );
    let out = prune(dir, &["--apply", "--", "git", "-c", &alias, "chk"]);
    assert!(
        out.stderr.contains("the check fails before any cut")
            && out.stderr.contains("is not a plain folder"),
        "{}",
        out.stderr
    );
    assert_eq!(fs::read_to_string(&file).expect("sentinel"), "SENTINEL");
}
