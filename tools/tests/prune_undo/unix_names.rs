// SPDX-License-Identifier: Apache-2.0

//! Undo for literal Unix filenames and journals recorded by older versions.

use super::{
    FOR_UNDO, Journal, clean, commit, fs, journal, once_cut, prune, read, repo_d, stopped, write,
};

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
