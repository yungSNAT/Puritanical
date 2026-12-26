// SPDX-License-Identifier: Apache-2.0

//! Unit tests for ignored-file snapshotting, cache exclusions and caps.

use super::*;
use std::process::Command;

fn git_init(dir: &Path) {
    for args in [
        &["init", "-q"][..],
        &["config", "core.autocrlf", "false"],
        &["add", "-A"],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "init",
        ],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(dir)
                .status()
                .expect("git")
                .success()
        );
    }
}

fn write_files(root: &Path, items: &[(&str, &str)]) {
    for (rel, body) in items {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        fs::write(p, body).expect("write");
    }
}

#[cfg(unix)]
fn add_unix_links(root: &Path) {
    std::os::unix::fs::symlink("outside", root.join("link.ign")).expect("link");
    fs::create_dir_all(root.join("local/fake-cache")).expect("fake-cache");
    std::os::unix::fs::symlink(
        root.join("tracked.txt"),
        root.join("local/fake-cache/CACHEDIR.TAG"),
    )
    .expect("tag link");
    fs::write(root.join("local/fake-cache/secret"), "s").expect("secret");
    let _sock = std::os::unix::net::UnixListener::bind(root.join("local/sock")).expect("sock");
}

fn make_ignored_fixture() -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().expect("tempdir");
    let root = d.path().canonicalize().expect("canon");
    write_files(
        &root,
        &[
            (
                ".gitignore",
                "/target\n/custom-out\n.env\nbuild\nlocal/\nlink.ign\nsub/keep.ign\nsub/dist/gen.js\nsub/git~1/\nscratch/*.tmp\ndeep/cache/*.tmp\n.pytest_cache/\n",
            ),
            ("tracked.txt", "ok\n"),
            ("sub/tracked.txt", "t\n"),
            ("sub/dist/tracked.txt", "t\n"),
            ("scratch/tracked.txt", "t\n"),
            ("deep/cache/tracked.txt", "t\n"),
        ],
    );
    git_init(&root);
    write_files(
        &root,
        &[
            ("target/debug/out", "build"),
            ("custom-out/a", "x"),
            (".env", "K=1"),
            ("build", "user-script"),
            ("local/note.txt", "n"),
            ("local/dist/gen.js", "g"),
            ("local/cached/CACHEDIR.TAG", "Signature"),
            ("local/cached/tmp", "t"),
            ("local/.git/HEAD", "ref"),
            ("sub/keep.ign", "kept"),
            ("sub/dist/gen.js", "skip"),
            ("sub/git~1/HEAD", "ref"),
            ("scratch/CACHEDIR.TAG", "Signature"),
            ("scratch/output.tmp", "tmp"),
            ("deep/cache/CACHEDIR.TAG", "Signature"),
            ("deep/cache/nested.tmp", "tmp"),
            (".pytest_cache/v/cache", "py"),
        ],
    );
    #[cfg(unix)]
    add_unix_links(&root);
    (d, root)
}

#[test]
fn snapshot_protects_user_files_and_skips_build_and_dotgit_dirs() {
    let (_d, root) = make_ignored_fixture();
    let mut env: HashMap<String, String> = std::env::vars().collect();
    env.insert("CARGO_TARGET_DIR".into(), "custom-out".into());
    let snap = snapshot(&root, &env).expect("snapshot");
    for (k, v) in [
        (".env", &b"K=1"[..]),
        ("build", b"user-script"),
        ("local/note.txt", b"n"),
        ("sub/keep.ign", b"kept"),
    ] {
        assert_eq!(
            snap.entries.get(k),
            Some(&Entry::Saved(v.to_vec(), false)),
            "{k}"
        );
    }
    for skipped in [
        "target/debug/out",
        "custom-out/a",
        "local/dist/gen.js",
        "local/cached/tmp",
        "local/.git/HEAD",
        "sub/dist/gen.js",
        "sub/git~1/HEAD",
        "scratch/output.tmp",
        "deep/cache/nested.tmp",
        ".pytest_cache/v/cache",
    ] {
        assert!(!snap.entries.contains_key(skipped), "{skipped}");
    }
    assert!(snap.skipped_dirs.contains("local/cached"));
    assert!(snap.skipped_dirs.contains("scratch"));
    #[cfg(unix)]
    assert_eq!(
        snap.entries.get("local/fake-cache/secret"),
        Some(&Entry::Saved(b"s".to_vec(), false))
    );
    #[cfg(unix)]
    assert_eq!(
        snap.entries.get("link.ign"),
        Some(&Entry::Saved(b"outside".to_vec(), true))
    );
}

#[test]
fn cache_exclusions_stay_stable_and_ignore_show_untracked_no() {
    let (_d, root) = make_ignored_fixture();
    assert!(
        Command::new("git")
            .args(["config", "status.showUntrackedFiles", "no"])
            .current_dir(&root)
            .status()
            .expect("git")
            .success()
    );
    let env: HashMap<String, String> = std::env::vars().collect();
    let before = snapshot(&root, &env).expect("before");
    assert!(before.entries.contains_key(".env"));
    assert!(before.skipped_dirs.contains("local/cached"));
    assert!(before.skipped_dirs.contains("scratch"));
    fs::remove_file(root.join("local/cached/CACHEDIR.TAG")).expect("rm tag");
    fs::remove_file(root.join("scratch/CACHEDIR.TAG")).expect("rm scratch tag");
    let after = snapshot_with(&root, &env, &before.skipped_dirs).expect("after");
    assert!(!after.entries.contains_key("local/cached/tmp"));
    assert!(!after.entries.contains_key("scratch/output.tmp"));
    assert_eq!(diff(&before, &after, |_| false), Vec::<String>::new());
}

#[test]
fn size_caps_mark_oversized_files_without_reading_them() {
    let d = tempfile::tempdir().expect("tempdir");
    let root = d.path().canonicalize().expect("canon");
    write_files(&root, &[(".gitignore", "*.ign\n"), ("tracked.txt", "ok\n")]);
    git_init(&root);
    write_files(
        &root,
        &[
            ("a.ign", "12345"),
            ("b.ign", "123456"),
            ("c.ign", "1234"),
            ("d.ign", "1234"),
            ("e.ign", "1"),
        ],
    );
    let env: HashMap<String, String> = std::env::vars().collect();
    let snap = snapshot_with_caps(&root, &env, &BTreeSet::new(), 5, 10).expect("caps");
    assert_eq!(
        snap.entries.get("a.ign"),
        Some(&Entry::Saved(b"12345".to_vec(), false))
    );
    assert!(matches!(
        snap.entries.get("b.ign"),
        Some(Entry::TooLarge(6, _))
    ));
    assert_eq!(
        snap.entries.get("c.ign"),
        Some(&Entry::Saved(b"1234".to_vec(), false))
    );
    assert!(matches!(
        snap.entries.get("d.ign"),
        Some(Entry::TooLarge(4, _))
    ));
    assert_eq!(
        snap.entries.get("e.ign"),
        Some(&Entry::Saved(b"1".to_vec(), false))
    );
}

#[test]
fn walker_handles_abs_target_dir_and_missing_or_plain_link_paths() {
    let (_d, root) = make_ignored_fixture();
    let mut env: HashMap<String, String> = std::env::vars().collect();
    env.insert(
        "CARGO_TARGET_DIR".into(),
        root.join("custom-out").display().to_string(),
    );
    assert!(
        !snapshot(&root, &env)
            .expect("abs")
            .entries
            .contains_key("custom-out/a")
    );
    let empty = BTreeSet::new();
    let mut w = Walker {
        root: &root,
        extra_skip: None,
        prev_skipped: &empty,
        file_cap: MAX_FILE_BYTES,
        total_cap: MAX_TOTAL_BYTES,
        total_bytes: 0,
        snap: Snapshot::default(),
    };
    assert!(!w.ancestor_excluded("missing/file.tmp"));
    assert!(!w.ancestor_excluded("tracked.txt/child"));
    #[cfg(unix)]
    assert!(!w.ancestor_excluded("link.ign/child"));
    w.collect("does-not-exist").expect("missing");
    #[cfg(unix)]
    w.record_link("tracked.txt", &root.join("tracked.txt"));
    assert!(w.snap.entries.is_empty());
}

#[test]
fn diff_detects_edits_deletes_creations_modes_and_respects_skip() {
    let before = Snapshot {
        entries: BTreeMap::from([
            (".env".into(), Entry::Saved(b"K=1".to_vec(), false)),
            ("gone".into(), Entry::Saved(b"g".to_vec(), false)),
            ("mode".into(), Entry::Saved(b"m".to_vec(), false)),
        ]),
        skipped_dirs: BTreeSet::new(),
        modes: BTreeMap::from([("mode".into(), 0o600)]),
    };
    let after = Snapshot {
        entries: BTreeMap::from([
            (".env".into(), Entry::Saved(b"K=2".to_vec(), false)),
            ("added.ign".into(), Entry::Saved(b"a".to_vec(), false)),
            ("mode".into(), Entry::Saved(b"m".to_vec(), false)),
        ]),
        skipped_dirs: BTreeSet::new(),
        modes: BTreeMap::from([("mode".into(), 0o644)]),
    };
    assert_eq!(
        diff(&before, &after, |p| p == ".env"),
        vec!["gone", "mode", "added.ign"]
    );
    assert_eq!(
        diff(&before, &after, |_| false),
        vec![".env", "gone", "mode", "added.ign"]
    );
}
