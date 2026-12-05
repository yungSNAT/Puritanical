// SPDX-License-Identifier: Apache-2.0

//! Undo for literal Unix filenames and journals recorded by older versions.

use super::{
    FOR_UNDO, Journal, clean, commit, fs, journal, once_cut, prune, read, repo_d, stopped, write,
};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

#[test]
fn baseline_and_preflight_name_the_raw_file_without_losing_other_changes() {
    let fixture = repo_d();
    let dir = fixture.path();
    let alias = r#"alias.chk=!printf new > plain.txt; printf raw > "new-$(printf '\376')"; echo 'test result: ok. 1 passed;'"#;
    let run = prune(dir, &["--apply", "--", "git", "-c", alias, "chk"]);
    assert_ne!(run.code, 0);
    assert!(run.stderr.contains(r#"b"new-\xfe""#), "{}", run.stderr);
    assert!(run.stderr.contains("puts back the recorded files"));
    assert_eq!(prune(dir, &["undo"]).code, 0);
    assert!(!dir.join("plain.txt").exists());

    let refused = prune(dir, &["--apply", "--", "git", "status"]);
    assert_ne!(refused.code, 0);
    assert!(refused.stderr.contains(r#"b"new-\xfe""#));
    assert!(!dir.join(journal::DIR).exists());
}

#[test]
fn a_check_names_raw_paths_separately_and_undo_restores_the_recorded_files() {
    let fixture = repo_d();
    let dir = fixture.path();
    let normal = "notes.txt";
    let lookalike = "report-�";
    write(&dir.join(normal), "before\n");
    write(&dir.join(lookalike), "separate\n");
    commit(dir);

    let run = once_cut(
        dir,
        r#"printf changed > notes.txt; printf raw > "report-$(printf '\377')""#,
    );
    assert_ne!(run.code, 0);
    assert!(run.stderr.contains(r#"b"report-\xff""#), "{}", run.stderr);
    assert!(run.stderr.contains("non-UTF-8"));
    let undone = prune(dir, &["undo"]);
    assert_eq!(undone.code, 0, "{}", undone.stderr);
    assert_eq!(read(dir, normal), "before\n");
    assert_eq!(read(dir, lookalike), "separate\n");
    assert_eq!(
        fs::read(dir.join(OsStr::from_bytes(b"report-\xff"))).unwrap(),
        b"raw"
    );
}

#[test]
fn undo_restores_the_literal_backslash_in_a_unix_filename() {
    let fixture = repo_d();
    let dir = fixture.path();
    let name = r"src/report\notes.txt";
    let original = "old\r\né\n";
    write(&dir.join(name), original);
    write(&dir.join("src/report/notes.txt"), "separate file\n");
    commit(dir);

    let stopped_run = once_cut(dir, &format!("printf 'changed\\n' > '{name}'"));
    assert_eq!(stopped_run.stderr, stopped(name, FOR_UNDO));
    assert_eq!(read(dir, name), "changed\n");

    let undone = prune(dir, &["undo"]);
    assert_eq!(undone.code, 0, "{}", undone.stderr);
    assert_eq!(fs::read(dir.join(name)).unwrap(), original.as_bytes());
    assert_eq!(read(dir, "src/report/notes.txt"), "separate file\n");
    assert!(!dir.join(journal::DIR).exists());
    clean(dir);
}

#[test]
fn an_older_journal_keeps_both_files_when_it_recorded_the_wrong_after_image() {
    let fixture = repo_d();
    let dir = fixture.path();
    let name = r"src/report\notes.txt";
    let other = "src/report/notes.txt";
    write(&dir.join(name), "original\n");
    write(&dir.join(other), "separate\n");
    commit(dir);
    write(&dir.join(name), "changed\n");

    // The older walker read the other file when recording what the check left.
    let mut journal = Journal::create(dir).unwrap();
    journal
        .record(
            name,
            Some((b"original\n", false)),
            Some((b"separate\n", false)),
        )
        .unwrap();
    let saved = dir.join(journal::DIR);
    let index = fs::read(saved.join("journal.json")).unwrap();
    let refused = prune(dir, &["undo"]);
    assert_ne!(refused.code, 0);
    assert!(
        refused
            .stderr
            .contains(&format!("edited since prune wrote them: {name}"))
    );
    assert_eq!(read(dir, name), "changed\n");
    assert_eq!(read(dir, other), "separate\n");
    assert_eq!(fs::read(saved.join("journal.json")).unwrap(), index);
    assert_eq!(fs::read(saved.join("orig/0")).unwrap(), b"original\n");
    assert_eq!(fs::read(saved.join("wrote/0")).unwrap(), b"separate\n");

    write(&dir.join(name), "original\n");
    assert_eq!(prune(dir, &["undo"]).code, 0);
    assert!(!saved.exists());
    clean(dir);
}
