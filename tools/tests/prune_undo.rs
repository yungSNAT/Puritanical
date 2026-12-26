// SPDX-License-Identifier: Apache-2.0

//! `prune` when its check changes files: the run stops, prune puts back
//! its own edits, and `undo` restores the rest; and the journal after a crash.

mod prune_support;
mod support;
#[cfg(unix)]
#[path = "prune_undo/unix_names.rs"]
mod unix_names;

use prune_support::{IGNORE, MANIFEST, clean, commit, git, prune, read, repo};
use puritanical_tools::Out;
use puritanical_tools::prune::journal::{self, Journal};
use std::fs;
use std::path::Path;
use support::write;
use tempfile::TempDir;

const LIB_D: &str = "mod util;\n\npub fn live() -> u32 {\n    util::used()\n}\n\nfn plain() {}\n";
const UTIL_D: &str = "pub fn used() -> u32 {\n    1\n}\n\npub fn dead() {}\n";

/// 2 files with a dead item each, and a file prune never cuts.
fn repo_d() -> TempDir {
    repo(&[
        ("Cargo.toml", MANIFEST),
        (".gitignore", IGNORE),
        ("src/lib.rs", LIB_D),
        ("src/util.rs", UTIL_D),
        ("other.txt", "x\n"),
    ])
}

/// `prune --apply` with a check (a Git alias, so it runs on every system)
/// that runs `script` once `plain` is cut, then prints a libtest count.
fn once_cut(dir: &Path, script: &str) -> Out {
    let alias = format!(
        "alias.chk=!grep -q 'fn plain' src/lib.rs || {{ {script}; }}; echo 'test result: ok. 1 passed;'"
    );
    prune(dir, &["--apply", "--", "git", "-c", &alias, "chk"])
}

fn stopped(paths: &str, tail: &str) -> String {
    format!("prune: the check changed files itself, so the run stopped: {paths}; {tail}\n")
}

const FOR_UNDO: &str = "prune undid its own edits; `prune undo` puts back the other changed files";

#[test]
fn a_check_that_edits_a_cut_file_stops_the_run_and_undo_puts_back_every_byte() {
    let d = repo_d();
    let dir = d.path();
    let made = prune(
        dir,
        &[
            "--apply",
            "--",
            "git",
            "-c",
            "alias.chk=!echo z > new.txt; echo 'test result: ok. 1 passed;'",
            "chk",
        ],
    );
    assert_eq!(
        made.stderr,
        "prune: after the baseline check, the working tree is not clean: new.txt; `prune undo` puts back the files the check changed\n"
    );
    assert_eq!(prune(dir, &["undo"]).code, 0);
    clean(dir);

    let out = once_cut(dir, "echo y >> src/lib.rs");
    assert_eq!(out.stderr, stopped("src/lib.rs", FOR_UNDO));
    // The other file prune cut is back; the one the check edited waits for undo.
    assert_eq!(read(dir, "src/util.rs"), UTIL_D);
    let left = LIB_D.replace("\nfn plain() {}\n", "") + "y\n";
    assert_eq!(read(dir, "src/lib.rs"), left);
    assert!(prune(dir, &["keep"]).stderr.contains("did not finish"));

    // An edit made after the stop is never overwritten.
    write(&dir.join("src/lib.rs"), "// mine\n");
    let refused = prune(dir, &["undo"]);
    assert!(
        refused
            .stderr
            .contains("edited since prune wrote them: src/lib.rs"),
        "{}",
        refused.stderr
    );
    assert_eq!(
        (read(dir, "src/lib.rs"), read(dir, "src/util.rs")),
        ("// mine\n".into(), UTIL_D.into())
    );
    write(&dir.join("src/lib.rs"), &left);
    assert_eq!(prune(dir, &["undo"]).code, 0);
    clean(dir);
}

#[test]
fn a_check_that_deletes_or_makes_files_or_harms_the_journal_is_undone_too() {
    let d = repo_d();
    let dir = d.path();
    let gone = once_cut(dir, "rm other.txt");
    assert_eq!(gone.stderr, stopped("other.txt", FOR_UNDO));
    assert_eq!(
        (read(dir, "src/lib.rs"), read(dir, "src/util.rs")),
        (LIB_D.into(), UTIL_D.into())
    );
    assert!(!dir.join("other.txt").exists());
    assert_eq!(prune(dir, &["undo"]).code, 0);
    clean(dir);
    assert_eq!(read(dir, "other.txt"), "x\n");

    let made = once_cut(dir, "echo z > made.txt");
    assert_eq!(made.stderr, stopped("made.txt", FOR_UNDO));
    // A file the check made and the user then removed: undo removes it anyway.
    fs::remove_file(dir.join("made.txt")).expect("rm");
    assert_eq!(prune(dir, &["undo"]).code, 0);
    clean(dir);

    // The check removes or overwrites part of the journal, or all of it:
    // prune rebuilds it from memory.
    for script in [
        "echo bad > .puritanical-prune/orig/0",
        "rm .puritanical-prune/orig/0",
        "echo bad > .puritanical-prune/wrote/0",
        "rm .puritanical-prune/journal.json",
        "rm .puritanical-prune/.gitignore",
        "rm -r .puritanical-prune",
    ] {
        let lost = once_cut(dir, script);
        let want = stopped(".puritanical-prune", "prune's edits were undone");
        assert_eq!(lost.stderr, want);
        clean(dir);
    }
    // The rebuilt journal also records what else the check changed.
    let both = once_cut(dir, "rm -r .puritanical-prune; echo y >> other.txt");
    assert_eq!(
        both.stderr,
        stopped("other.txt, .puritanical-prune", FOR_UNDO)
    );
    assert_eq!(prune(dir, &["undo"]).code, 0);
    clean(dir);
    assert_eq!(read(dir, "other.txt"), "x\n");
}

#[test]
fn undo_restores_what_the_run_began_with_whatever_the_check_staged() {
    let d = repo_d();
    let dir = d.path();
    // With `-z`, a rename's original path has no status prefix: a short one
    // must not be taken for padding.
    write(&dir.join("ab"), "s\n");
    commit(dir);
    for script in [
        "echo y >> other.txt; git add other.txt",
        "git rm -q other.txt",
        "git mv other.txt moved.txt",
        "git mv ab ba; echo y >> other.txt",
        // A rename only in the work tree has its `R` in the second column.
        "mv ab ba; git add -N ba; echo y >> other.txt",
    ] {
        let out = once_cut(dir, script);
        assert!(
            out.stderr.ends_with(&format!("{FOR_UNDO}\n")),
            "{script}: {}",
            out.stderr
        );
        assert_eq!(prune(dir, &["undo"]).code, 0, "{script}");
        // Undo puts back the files; the check's staging is the user's to drop.
        git(dir, &["reset", "-q"]);
        assert_eq!(read(dir, "other.txt"), "x\n", "{script}");
        assert_eq!(read(dir, "ab"), "s\n", "{script}");
        clean(dir);
    }
}

/// Safety property: a symbolic link a check makes is journalled as a link
/// (never followed), and `undo` removes it, leaving the tree as it began.
#[cfg(unix)]
#[test]
fn a_link_the_check_makes_is_journalled_and_undo_removes_it() {
    let d = repo_d();
    let dir = d.path();
    let out = once_cut(dir, "ln -s other.txt link.txt");
    assert_eq!(out.stderr, stopped("link.txt", FOR_UNDO));
    let undo = prune(dir, &["undo"]);
    assert_eq!(undo.code, 0, "{}", undo.stderr);
    assert!(fs::symlink_metadata(dir.join("link.txt")).is_err());
    clean(dir);
}

const NOT_JOURNALLED: &str = "a submodule in Git, which prune does not journal";

/// Safety property: a tracked symbolic link the check removes or retargets
/// comes back as the same link (its target from Git), never as a file holding
/// the target's bytes, and `undo` leaves nothing for `git status`.
#[cfg(unix)]
#[test]
fn a_tracked_link_the_check_changes_is_put_back_as_a_link() {
    let d = repo_d();
    let dir = d.path();
    std::os::unix::fs::symlink("other.txt", dir.join("link.txt")).expect("symlink");
    commit(dir);
    for script in ["rm link.txt", "ln -sfn src/lib.rs link.txt"] {
        let out = once_cut(dir, script);
        assert_eq!(out.stderr, stopped("link.txt", FOR_UNDO), "{script}");
        let undo = prune(dir, &["undo"]);
        assert_eq!(undo.code, 0, "{script}: {}", undo.stderr);
        let target = fs::read_link(dir.join("link.txt")).expect("still a link");
        assert_eq!(target, Path::new("other.txt"), "{script}");
        clean(dir);
    }
}

#[test]
fn a_submodule_the_check_changes_is_named_and_undo_still_runs() {
    let inner = repo(&[("a.txt", "a\n")]);
    let d = repo_d();
    let dir = d.path();
    let url = inner.path().display().to_string();
    let allow = "protocol.file.allow=always";
    git(
        dir,
        &["-c", allow, "submodule", "add", "-q", url.as_str(), "sub"],
    );
    commit(dir);
    let out = once_cut(dir, "echo b >> sub/a.txt");
    let tail = format!("recording them failed: sub: {NOT_JOURNALLED}; {FOR_UNDO}");
    assert_eq!(out.stderr, stopped("sub", &tail));
    let undo = prune(dir, &["undo"]);
    assert_eq!(undo.code, 0, "{}", undo.stderr);
    // The submodule keeps the check's edit for the user to inspect.
    assert!(read(dir, "sub/a.txt").ends_with("b\n"));
    git(&dir.join("sub"), &["checkout", "--", "a.txt"]);
    clean(dir);
}

#[cfg(unix)]
#[test]
fn what_a_passing_check_leaves_running_is_stopped_with_it() {
    let d = repo_d();
    let dir = d.path();
    let check = "(sleep 1; echo late >> other.txt) & echo 'test result: ok. 1 passed;'";
    let out = prune(dir, &["--apply", "--", "sh", "-c", check]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert_eq!(read(dir, "other.txt"), "x\n");
}

#[cfg(unix)]
#[test]
fn when_prune_cannot_put_its_files_back_undo_can() {
    let d = repo_d();
    let dir = d.path();
    // The first trial fails and locks the journal, so the next write fails.
    let out = once_cut(dir, "chmod a-w .puritanical-prune/wrote; exit 1");
    assert!(
        out.stderr.contains("; putting the files back failed: ")
            && out.stderr.ends_with("; run `prune undo`\n"),
        "{}",
        out.stderr
    );
    std::process::Command::new("chmod")
        .args(["u+w", ".puritanical-prune/wrote"])
        .current_dir(dir)
        .status()
        .expect("chmod");
    assert_eq!(prune(dir, &["undo"]).code, 0);
    clean(dir);
}

#[test]
fn the_journal_restores_original_bytes_after_a_crash_at_any_step() {
    let d = tempfile::tempdir().expect("temp dir");
    let root = d.path();
    let j_dir = root.join(journal::DIR);
    write(&root.join("a.rs"), "orig\r\n\u{e9}");
    write(&root.join("b.rs"), "b");

    let mut j = Journal::create(root).expect("create");
    assert!(Journal::create(root).is_err());
    assert!(j.write("../x", b"no").is_err());
    j.write("a.rs", b"v1").expect("write");
    j.write("a.rs", b"v2").expect("write again");
    j.write("b.rs", b"b").expect("unchanged bytes");
    // Crash after the replace, before `wrote/0.new` became `wrote/0`, with a temp file left.
    write(&j_dir.join("wrote/0.new"), "v3");
    write(&root.join("a.rs"), "v3");
    write(&root.join(".a.rs.puritanical-prune.tmp"), "partial");
    assert!(journal::keep(root).unwrap_err().contains("did not finish"));
    assert_eq!(journal::undo(root), Ok(2));
    assert_eq!(
        fs::read(root.join("a.rs")).expect("a"),
        "orig\r\n\u{e9}".as_bytes()
    );
    // The journal cannot prove who created this sibling from its name alone.
    assert_eq!(read(root, ".a.rs.puritanical-prune.tmp"), "partial");
    assert!(!j_dir.exists(), "undo left the recovered journal behind");

    let mut j = Journal::create(root).expect("create");
    j.write("a.rs", b"v1").expect("write");
    j.finish().expect("finish");
    fs::remove_file(root.join("a.rs")).expect("rm");
    assert!(
        journal::undo(root)
            .unwrap_err()
            .contains("edited since prune wrote them: a.rs")
    );
    write(&root.join("a.rs"), "v1");
    assert_eq!(journal::keep(root), Ok(()));
    assert_eq!(fs::read_to_string(root.join("a.rs")).expect("a"), "v1");

    // A crash as the run began: a journal folder with no index and no copy.
    fs::create_dir_all(j_dir.join("orig")).expect("dir");
    assert_eq!(journal::undo(root), Ok(0));
    assert!(!j_dir.exists());

    let j = Journal::create(root).expect("create");
    j.discard().expect("discard");
    assert!(!j_dir.exists());
    Journal::create(root).expect("create");
    write(&j_dir.join("journal.json"), "{\"files\": [1]}");
    assert!(
        journal::keep(root)
            .unwrap_err()
            .contains("not a prune journal")
    );
}

#[test]
fn a_corrupted_journal_index_is_detected_and_repaired() {
    let d = repo_d();
    let dir = d.path();
    let empty = r#"printf '{"complete":false,"files":[]}' > .puritanical-prune/journal.json"#;
    let lost = once_cut(dir, empty);
    assert_eq!(
        lost.stderr,
        stopped(".puritanical-prune", "prune's edits were undone")
    );
    clean(dir);

    let forged = r#"printf '{"complete":false,"files":["src/lib.rs"],"created":[0]}' > .puritanical-prune/journal.json; echo y >> other.txt"#;
    let both = once_cut(dir, forged);
    assert_eq!(
        both.stderr,
        stopped("other.txt, .puritanical-prune", FOR_UNDO)
    );
    assert_eq!(prune(dir, &["undo"]).code, 0);
    assert_eq!(read(dir, "src/lib.rs"), LIB_D);
    assert_eq!(read(dir, "other.txt"), "x\n");
    clean(dir);

    let bad_ignore = "printf '' > .puritanical-prune/.gitignore";
    let lost = once_cut(dir, bad_ignore);
    assert_eq!(
        lost.stderr,
        stopped(".puritanical-prune", "prune's edits were undone")
    );
    clean(dir);
}

#[cfg(unix)]
#[test]
fn journal_repair_never_follows_symlinked_subfolders_or_files() {
    let d = repo_d();
    let dir = d.path();
    let ext = tempfile::tempdir().expect("ext dir");
    let sentinel = ext.path().join("0");
    write(&sentinel, "SENTINEL");

    let script = format!(
        "rm -rf .puritanical-prune/orig && ln -s '{}' .puritanical-prune/orig && echo y >> other.txt",
        ext.path().display()
    );
    let out = once_cut(dir, &script);
    assert_eq!(
        out.stderr,
        stopped("other.txt, .puritanical-prune", FOR_UNDO)
    );
    assert_eq!(fs::read_to_string(&sentinel).expect("sentinel"), "SENTINEL");
    assert_eq!(prune(dir, &["undo"]).code, 0);
    assert_eq!(read(dir, "other.txt"), "x\n");
    clean(dir);

    let script = format!(
        "rm .puritanical-prune/orig/0 && ln -s '{}' .puritanical-prune/orig/0",
        sentinel.display()
    );
    let out = once_cut(dir, &script);
    assert_eq!(
        out.stderr,
        stopped(".puritanical-prune", "prune's edits were undone")
    );
    assert_eq!(fs::read_to_string(&sentinel).expect("sentinel"), "SENTINEL");
    clean(dir);
}

#[cfg(unix)]
#[test]
fn undo_refuses_a_symlinked_journal_file() {
    let d = repo_d();
    let dir = d.path();
    let ext = tempfile::tempdir().expect("ext dir");
    let sentinel = ext.path().join("0");
    write(&sentinel, "SENTINEL");
    let mut j = Journal::create(dir).expect("create");
    j.write("other.txt", b"y\n").expect("write");
    fs::remove_file(dir.join(".puritanical-prune/journal.json")).expect("rm index");
    std::os::unix::fs::symlink(&sentinel, dir.join(".puritanical-prune/journal.json"))
        .expect("symlink");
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

#[cfg(unix)]
#[test]
fn replacing_an_existing_file_with_a_symlink_restores_it_and_removes_the_link() {
    let d = repo_d();
    let dir = d.path();
    for (script, target, expect) in [
        (
            "rm other.txt && ln -s src/lib.rs other.txt",
            "other.txt",
            "x\n",
        ),
        (
            "rm src/lib.rs && ln -s other.txt src/lib.rs",
            "src/lib.rs",
            LIB_D,
        ),
    ] {
        let out = once_cut(dir, script);
        assert_eq!(out.stderr, stopped(target, FOR_UNDO), "{script}");
        // The link goes and the file beneath it returns.
        let undo = prune(dir, &["undo"]);
        assert_eq!(undo.code, 0, "{script}: {}", undo.stderr);
        assert_eq!(read(dir, target), expect, "{script}");
        clean(dir);
    }
}

#[cfg(unix)]
#[test]
fn replacing_a_tracked_directory_with_a_symlink_or_file_restores_it() {
    let d = repo(&[
        ("Cargo.toml", MANIFEST),
        (".gitignore", IGNORE),
        ("src/lib.rs", LIB_D),
        ("src/util.rs", UTIL_D),
        ("sub/a.txt", "a\n"),
    ]);
    let dir = d.path();

    let out = once_cut(dir, "rm -rf sub && ln -s src sub");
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

#[cfg(unix)]
#[test]
fn baseline_error_is_preserved_when_journal_clear_refuses_a_symlink() {
    let d = repo_d();
    let dir = d.path();
    let ext = tempfile::tempdir().expect("ext dir");
    let sentinel = ext.path().join("0");
    write(&sentinel, "SENTINEL");
    let alias = format!(
        "alias.chk=!rm -rf .puritanical-prune/orig && ln -s '{}' .puritanical-prune/orig && exit 1",
        ext.path().display()
    );
    let out = prune(dir, &["--apply", "--", "git", "-c", &alias, "chk"]);
    assert!(
        out.stderr.contains("the check fails before any cut")
            && out.stderr.contains("is not a plain folder"),
        "{}",
        out.stderr
    );
    assert_eq!(fs::read_to_string(&sentinel).expect("sentinel"), "SENTINEL");
}

#[test]
fn a_check_that_changes_files_whilst_the_builds_are_rechecked_is_undone_too() {
    // Cutting `helper` breaks the all-features build, so the kept cuts are
    // searched again; the check writes `new.txt` when `plain` alone is cut.
    let lib = "#[cfg(feature = \"extra\")]\nfn old() {\n    helper()\n}\n\nfn helper() {}\n\nfn plain() {}\n";
    let d = repo(&[
        ("Cargo.toml", MANIFEST),
        (".gitignore", IGNORE),
        ("src/lib.rs", lib),
    ]);
    let dir = d.path();
    let alias = "alias.chk=!grep -q 'fn helper' src/lib.rs && ! grep -q 'fn plain' src/lib.rs && echo z > new.txt; echo 'test result: ok. 1 passed;'";
    let out = prune(dir, &["--apply", "--", "git", "-c", alias, "chk"]);
    assert_eq!(out.stderr, stopped("new.txt", FOR_UNDO));
    assert_eq!(read(dir, "src/lib.rs"), lib);
    assert_eq!(prune(dir, &["undo"]).code, 0);
    clean(dir);
}

#[test]
fn a_build_that_changes_files_whilst_the_cuts_are_rechecked_stops_the_run() {
    // The build script writes `new.txt` once `plain` is cut; the check runs no build.
    // Cargo reruns `build.rs` only when `src/lib.rs` is newer than its last run, so
    // on a file system with 1-second times the cut must land in a later second than
    // the finder's last build.
    let build = "fn main() {\n    let lib = std::fs::read_to_string(\"src/lib.rs\").unwrap();\n    if !lib.contains(\"fn plain\") {\n        std::fs::write(\"new.txt\", \"z\").unwrap();\n    }\n}\n";
    let lib = "fn plain() {}\n";
    let d = repo(&[
        ("Cargo.toml", MANIFEST),
        (".gitignore", IGNORE),
        ("build.rs", build),
        ("src/lib.rs", lib),
    ]);
    let dir = d.path();
    let out = prune(dir, &["--apply", "--uncounted", "--", "git", "status"]);
    assert_eq!(
        out.stderr,
        format!(
            "prune: a build prune reran changed files itself, so the run stopped: new.txt; {FOR_UNDO}\n"
        )
    );
    assert_eq!(read(dir, "src/lib.rs"), lib);
    assert_eq!(prune(dir, &["undo"]).code, 0);
    clean(dir);
}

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
