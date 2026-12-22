// SPDX-License-Identifier: Apache-2.0

//! Undo for literal Unix filenames and journals recorded by older versions.

use super::{
    FOR_UNDO, Journal, clean, commit, fs, journal, once_cut, prune, read, repo_d, stopped, write,
};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::process::Command;

/// Git's index can contain byte names even on filesystems that cannot materialise them.
fn stage_raw(name: &str) -> String {
    format!(
        r#"blob=$(printf raw | git hash-object -w --stdin) && printf '100644 %s\t{name}\0' "$blob" | git update-index -z --index-info"#
    )
}

#[test]
fn baseline_and_preflight_name_the_raw_file_without_losing_other_changes() {
    let fixture = repo_d();
    let dir = fixture.path();
    let alias = format!(
        "alias.chk=!printf new > plain.txt; {}; echo 'test result: ok. 1 passed;'",
        stage_raw(r"new-\376")
    );
    let run = prune(dir, &["--apply", "--", "git", "-c", &alias, "chk"]);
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

    let name = OsStr::from_bytes(b"report-\xff");
    let probe = tempfile::tempdir_in(dir).unwrap();
    let on_disk = fs::write(probe.path().join(name), b"raw").is_ok();
    drop(probe);
    let raw = if on_disk {
        r#"printf raw > "report-$(printf '\377')""#.to_owned()
    } else {
        stage_raw(r"report-\377")
    };
    let run = once_cut(dir, &format!("printf changed > notes.txt; {raw}"));
    assert_ne!(run.code, 0);
    assert!(run.stderr.contains(r#"b"report-\xff""#), "{}", run.stderr);
    assert!(run.stderr.contains("non-UTF-8"));
    assert!(
        run.stderr.contains("puts back the recorded files"),
        "{}",
        run.stderr
    );
    write(&dir.join(lookalike), "edited after stop\n");
    let undone = prune(dir, &["undo"]);
    assert_eq!(undone.code, 0, "{}", undone.stderr);
    assert_eq!(read(dir, normal), "before\n");
    assert_eq!(read(dir, lookalike), "edited after stop\n");
    if on_disk {
        assert_eq!(fs::read(dir.join(name)).unwrap(), b"raw");
    } else {
        let index = Command::new("git")
            .current_dir(dir)
            .args(["ls-files", "-z"])
            .output()
            .unwrap();
        assert!(index.status.success());
        assert!(
            index
                .stdout
                .split(|&b| b == 0)
                .any(|p| p == name.as_bytes())
        );
    }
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

    for (script, linked) in [
        (format!("printf 'changed\\n' > '{name}'"), false),
        (
            format!("rm '{name}' && ln -s report/notes.txt '{name}'"),
            true,
        ),
    ] {
        let stopped_run = once_cut(dir, &script);
        assert_eq!(stopped_run.stderr, stopped(name, FOR_UNDO), "{script}");
        assert_eq!(dir.join(name).is_symlink(), linked, "{script}");
        assert_eq!(
            read(dir, name),
            if linked {
                "separate file\n"
            } else {
                "changed\n"
            }
        );

        let undone = prune(dir, &["undo"]);
        assert_eq!(undone.code, 0, "{}", undone.stderr);
        assert!(!dir.join(name).is_symlink(), "undo left a link at {name}");
        assert_eq!(fs::read(dir.join(name)).unwrap(), original.as_bytes());
        assert_eq!(read(dir, "src/report/notes.txt"), "separate file\n");
        assert!(!dir.join(journal::DIR).exists());
        clean(dir);
    }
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
