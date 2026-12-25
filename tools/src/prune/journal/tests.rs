use super::*;

#[test]
fn an_unindexed_original_is_preserved_and_named() {
    let d = tempfile::tempdir().expect("temp dir");
    let root = d.path();
    let orig = root.join(DIR).join("orig");
    fs::create_dir_all(&orig).expect("originals");
    fs::write(orig.join("0"), b"before").expect("backup");
    fs::write(root.join("a.rs"), b"after").expect("file");
    let error = undo(root).expect_err("no paths without an index");
    assert!(
        error.contains("journal.json") && error.contains("orig"),
        "{error}"
    );
    assert_eq!(fs::read(orig.join("0")).expect("copy"), b"before");
    assert_eq!(fs::read(root.join("a.rs")).expect("file"), b"after");
    let wrote = root.join(DIR).join("wrote");
    fs::rename(&orig, &wrote).expect("only wrote remains");
    assert!(
        undo(root)
            .expect_err("retain written copies too")
            .contains("wrote")
    );
    assert_eq!(fs::read(wrote.join("0")).expect("copy"), b"before");
}

/// Only a missing index means nothing was recorded; one that cannot be read
/// is an error even when no copy is left.
#[test]
fn an_unreadable_index_is_an_error_and_not_an_empty_journal() {
    let d = tempfile::tempdir().expect("temp dir");
    let index = d.path().join(DIR).join("journal.json");
    fs::create_dir(d.path().join(DIR)).expect("journal");
    fs::write(&index, b"\xff").expect("index");
    let error = undo(d.path()).expect_err("not UTF-8");
    assert!(error.contains("journal.json"), "{error}");
    assert!(index.exists());
}

/// One whole run against `root`: the journal is created, prune edits `a.rs`
/// twice, a check's changes to `b.rs` (changed) and `c.rs` (made) are
/// recorded, `b.rs` is recorded again, and the run is marked finished.
fn run(root: &Path) -> Result<(), String> {
    let mut j = Journal::create(root)?;
    j.write("a.rs", b"cut once")?;
    j.write("a.rs", b"cut twice")?;
    j.record("b.rs", Some(file(b"b before")), Some(file(b"b after")))?;
    j.record("c.rs", None, Some(file(b"c made")))?;
    j.record("b.rs", Some(file(b"b before")), Some(file(b"b after")))?;
    j.finish()
}

fn file(bytes: &[u8]) -> Saved<'_> {
    (bytes, false)
}

fn stray_temp_files(root: &Path) -> Vec<String> {
    fs::read_dir(root)
        .expect("read dir")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".puritanical-prune.tmp"))
        .collect()
}

/// Safety property: whichever journal write step fails (and every step after
/// it, as in a crash), a restart finds either the index as it was or the
/// complete new one, so `undo` succeeds and puts back every file the journal
/// lists; a file edited by prune is always put back, and one the journal does
/// not yet list is untouched. Nothing is left in the repository but its files.
#[test]
fn a_crash_at_any_journal_write_step_leaves_a_journal_that_undoes() {
    let mut steps = 0;
    for crash_at in 0..500 {
        let d = tempfile::tempdir().expect("temp dir");
        let root = d.path();
        for (name, text) in [
            ("a.rs", "a before"),
            ("b.rs", "b after"),
            ("c.rs", "c made"),
        ] {
            fs::write(root.join(name), text).expect("write");
        }
        BUDGET.with(|b| b.set(crash_at));
        let ran = run(root);
        BUDGET.with(|b| b.set(usize::MAX));
        let at = format!("crash at step {crash_at}: {ran:?}");

        // The restart: only what is on disk.
        let listed = listed(&root.join(DIR)).map_or_else(|_| Vec::new(), |e| e.files);
        if exists(root) {
            assert!(undo(root).is_ok(), "{at}: undo");
        }
        let read = |n: &str| fs::read_to_string(root.join(n)).ok();
        assert_eq!(read("a.rs").as_deref(), Some("a before"), "{at}");
        let b = if listed.iter().any(|f| f == "b.rs") {
            "b before"
        } else {
            "b after"
        };
        assert_eq!(read("b.rs").as_deref(), Some(b), "{at}");
        let c = listed.iter().all(|f| f != "c.rs").then_some("c made");
        assert_eq!(read("c.rs").as_deref(), c, "{at}");
        assert!(!exists(root) && stray_temp_files(root).is_empty(), "{at}");
        steps = crash_at;
        if ran.is_ok() {
            break;
        }
    }
    // The run completed within the loop, and had many steps to crash at.
    assert!(steps > 30, "only {steps} steps");
}

#[cfg(unix)]
fn test_symlink(target: impl AsRef<Path>, link: impl AsRef<Path>, _is_dir: bool) -> bool {
    std::os::unix::fs::symlink(target, link).expect("symlink");
    true
}

#[cfg(windows)]
fn test_symlink(target: impl AsRef<Path>, link: impl AsRef<Path>, is_dir: bool) -> bool {
    let made = if is_dir {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    };
    made.is_ok()
}

/// What the check left in `root`: a file replaced by a link, links retargeted,
/// removed and made, a link replaced by a file, and a folder replaced by a
/// link; and the journal that records them. Returns `false` on Windows without
/// symbolic-link privilege.
#[cfg(any(unix, windows))]
fn links_a_check_left(root: &Path) -> bool {
    let link = |t: &'static str| -> Saved<'static> { (t.as_bytes(), true) };
    if !test_symlink("elsewhere", root.join("f"), false) {
        return false;
    }
    assert!(test_symlink("t2", root.join("l"), false));
    assert!(test_symlink("made", root.join("n"), false));
    fs::write(root.join("k"), "k file").expect("k");
    assert!(test_symlink("outside", root.join("sub"), false));
    let mut j = Journal::create(root).expect("create");
    let rows = [
        ("f", Some(file(b"f before")), Some(link("elsewhere"))),
        ("l", Some(link("t1")), Some(link("t2"))),
        ("m", Some(link("t1")), None),
        ("n", None, Some(link("made"))),
        ("k", Some(link("t1")), Some(file(b"k file"))),
        ("sub/a.txt", Some(file(b"sub a")), None),
        ("sub", None, Some(link("outside"))),
    ];
    for (rel, orig, now) in rows {
        j.record(rel, orig, now).expect(rel);
    }
    true
}

/// `n` in `root` as one word: absent, a link and its target, a folder or a file and its text.
#[cfg(any(unix, windows))]
fn node(root: &Path, n: &str) -> String {
    let at = root.join(n);
    match fs::symlink_metadata(&at) {
        Err(_) => format!("{n}=absent"),
        Ok(m) if m.file_type().is_symlink() => {
            format!("{n}=link:{}", fs::read_link(&at).expect("link").display())
        }
        Ok(m) if m.is_dir() => format!("{n}=dir"),
        Ok(_) => format!("{n}=file:{}", fs::read_to_string(&at).expect("read")),
    }
}

/// Safety property: `undo` stopped at any of its steps and run again finishes
/// with every file back, whichever links the check made, changed or removed.
#[cfg(any(unix, windows))]
#[test]
fn an_undo_stopped_at_any_step_can_be_run_again_with_links() {
    let want =
        "f=file:f before l=link:t1 m=link:t1 n=absent k=link:t1 sub=dir sub/a.txt=file:sub a";
    let mut bad = Vec::new();
    let mut steps = 0;
    for crash_at in 0..400 {
        let d = tempfile::tempdir().expect("temp dir");
        let root = d.path();
        if !links_a_check_left(root) {
            return;
        }
        BUDGET.with(|b| b.set(crash_at));
        let first = undo(root);
        BUDGET.with(|b| b.set(usize::MAX));
        let second = if exists(root) { undo(root) } else { Ok(0) };
        let state = ["f", "l", "m", "n", "k", "sub", "sub/a.txt"]
            .map(|n| node(root, n))
            .join(" ");
        if second.is_err() || state != want || exists(root) || !stray_temp_files(root).is_empty() {
            bad.push(format!("step {crash_at}: {second:?} {state}"));
        }
        steps = crash_at;
        if first.is_ok() {
            break;
        }
    }
    assert!(steps > 10, "only {steps} steps");
    assert!(bad.is_empty(), "undo cannot be rerun:\n{}", bad.join("\n"));
}

/// Safety property: a link swapped for another between the stop and `undo`
/// is not the link the check left: undo refuses and leaves it alone.
#[cfg(any(unix, windows))]
#[test]
fn a_link_swapped_after_the_stop_is_refused_and_left_alone() {
    let (d, mut j) = plain_fixture();
    let root = d.path();
    if !test_symlink("made", root.join("n"), false) {
        return;
    }
    j.record("n", None, Some((b"made".as_slice(), true)))
        .expect("record");
    fs::remove_file(root.join("n")).expect("rm");
    assert!(test_symlink("swapped", root.join("n"), false));
    let err = undo(root).expect_err("refused");
    assert!(err.contains("edited since prune wrote them: n"), "{err}");
    assert_eq!(
        fs::read_link(root.join("n")).expect("link"),
        Path::new("swapped")
    );
}

/// Safety property: an atomic replace over a link never follows it and never
/// leaves the path absent: at each step it holds the link or the new bytes.
#[cfg(any(unix, windows))]
#[test]
fn replacing_a_link_never_follows_it_nor_leaves_the_path_absent() {
    let mut done = false;
    for crash_at in 0..20 {
        let d = tempfile::tempdir().expect("temp dir");
        let outside = d.path().join("outside.txt");
        fs::write(&outside, "outside").expect("write");
        let f = d.path().join("f");
        if !test_symlink(&outside, &f, false) {
            return;
        }
        BUDGET.with(|b| b.set(crash_at));
        let r = replace(&f, b"new");
        BUDGET.with(|b| b.set(usize::MAX));
        assert!(
            fs::symlink_metadata(&f).is_ok(),
            "absent at step {crash_at}"
        );
        assert_eq!(fs::read(&outside).expect("outside"), b"outside");
        if r.is_ok() {
            assert_eq!(fs::read(&f).expect("f"), b"new");
            done = true;
            break;
        }
    }
    assert!(done);
}

fn plain_fixture() -> (tempfile::TempDir, Journal) {
    let d = tempfile::tempdir().expect("temp dir");
    let j = Journal::create(d.path()).expect("create");
    (d, j)
}

/// Safety property: a file prune wrote and the check then removed is recorded
/// as removed, and `undo` puts the original bytes back.
#[test]
fn a_file_the_check_removes_after_prune_cut_it_is_put_back() {
    let (d, mut j) = plain_fixture();
    let a = d.path().join("a.rs");
    fs::write(&a, "orig").expect("write");
    j.write("a.rs", b"cut").expect("write");
    fs::remove_file(&a).expect("rm");
    j.record("a.rs", Some(file(b"orig")), None).expect("record");
    assert_eq!(undo(d.path()), Ok(1));
    assert_eq!(fs::read_to_string(&a).expect("a"), "orig");
}

/// Safety property: undo never replaces what is not a file or link it knows:
/// a folder where the check left a file is refused, nothing changed.
#[test]
fn a_folder_where_a_file_was_is_refused_and_left_alone() {
    let (d, mut j) = plain_fixture();
    let b = d.path().join("b.rs");
    fs::write(&b, "b after").expect("write");
    j.record("b.rs", Some(file(b"b before")), Some(file(b"b after")))
        .expect("record");
    fs::remove_file(&b).expect("rm");
    fs::create_dir(&b).expect("dir");
    let err = undo(d.path()).expect_err("refused");
    assert!(err.contains("edited since prune wrote them: b.rs"), "{err}");
    assert!(b.is_dir());
}

/// Safety property: undo never reads or writes beneath a symbolic link it did
/// not journal: it refuses, naming the file, and changes nothing.
#[cfg(any(unix, windows))]
#[test]
fn a_link_above_a_recorded_file_that_is_not_journalled_stops_undo() {
    let (d, mut j) = plain_fixture();
    let root = d.path();
    j.record("sub/a.txt", Some(file(b"a")), None)
        .expect("record");
    if !test_symlink("elsewhere", root.join("sub"), false) {
        return;
    }
    assert_eq!(
        undo(root),
        Err("sub/a.txt: passes through a symbolic link".to_string())
    );
    assert!(
        fs::symlink_metadata(root.join("sub"))
            .expect("link")
            .is_symlink()
    );
}

/// Safety property: a leftover temporary link from a crashed `undo` never
/// stops a link being put back.
#[cfg(any(unix, windows))]
#[test]
fn a_leftover_temporary_link_does_not_block_putting_a_link_back() {
    let (d, mut j) = plain_fixture();
    let root = d.path();
    j.record("l", Some((b"target".as_slice(), true)), None)
        .expect("record");
    let siblings = [".l.puritanical-prune.tmp", ".0.puritanical-prune.tmp"];
    for name in siblings {
        if !test_symlink("stale", root.join(name), false) {
            return;
        }
    }
    assert_eq!(undo(root), Ok(1));
    assert_eq!(
        fs::read_link(root.join("l")).expect("link"),
        Path::new("target")
    );
    for name in siblings {
        assert_eq!(
            fs::read_link(root.join(name)).expect(name),
            Path::new("stale")
        );
    }
}

/// Safety property: undo never writes through a link, even one the journal
/// lists as there before the run: a file beneath it is refused, and nothing
/// outside the repository is touched.
#[cfg(any(unix, windows))]
#[test]
fn a_kept_link_above_a_recorded_file_is_never_written_through() {
    let (d, mut j) = plain_fixture();
    let outside = tempfile::tempdir().expect("outside");
    let target = outside.path().to_str().expect("utf8").as_bytes().to_vec();
    if !test_symlink(outside.path(), d.path().join("l"), true) {
        return;
    }
    j.record("l", Some((&target, true)), Some((&target, true)))
        .expect("link");
    j.record("l/planted.txt", Some(file(b"planted")), None)
        .expect("file");
    assert_eq!(
        undo(d.path()),
        Err("l/planted.txt: passes through a symbolic link".to_string())
    );
    assert!(!outside.path().join("planted.txt").exists());
}

/// Writes a journal by hand: its index and the copies of the files' originals.
fn handmade(root: &Path, index: &str, origs: &[(&str, &[u8])]) {
    let dir = root.join(DIR);
    fs::create_dir_all(dir.join("orig")).expect("orig");
    fs::create_dir_all(dir.join("wrote")).expect("wrote");
    for (n, bytes) in origs {
        fs::write(dir.join("orig").join(n), bytes).expect("copy");
    }
    fs::write(dir.join("journal.json"), index).expect("index");
}

/// Safety property: a link `undo` has just put back is never written through
/// either, so a journal that lists a file beneath a link it removed leaves the
/// outside of the repository alone.
#[cfg(any(unix, windows))]
#[test]
fn a_link_put_back_by_undo_is_never_written_through() {
    let (d, mut j) = plain_fixture();
    let outside = tempfile::tempdir().expect("outside");
    if !test_symlink(outside.path(), d.path().join("_probe"), true) {
        return;
    }
    let _ = fs::remove_dir(d.path().join("_probe"))
        .or_else(|_| fs::remove_file(d.path().join("_probe")));
    let target = outside.path().to_str().expect("utf8").as_bytes().to_vec();
    j.record("m", Some((&target, true)), None).expect("link");
    j.record("m/planted.txt", Some(file(b"planted")), None)
        .expect("file");
    assert_eq!(
        undo(d.path()),
        Err("m/planted.txt: passes through a symbolic link".to_string())
    );
    assert!(!outside.path().join("planted.txt").exists());
}

/// Safety property: a file the check made in a folder that is gone does not
/// stop `undo`; the rest of the tree is put back.
#[cfg(any(unix, windows))]
#[test]
fn a_folder_removed_by_hand_does_not_stop_undo() {
    let (d, mut j) = plain_fixture();
    let root = d.path();
    if !test_symlink("target", root.join("_probe"), false) {
        return;
    }
    let _ = fs::remove_file(root.join("_probe"));
    fs::write(root.join("keep.rs"), "after").expect("keep");
    j.record("m", Some((b"target".as_slice(), true)), None)
        .expect("link");
    j.record("m/x.txt", None, Some(file(b"x"))).expect("made");
    j.record("keep.rs", Some(file(b"before")), Some(file(b"after")))
        .expect("keep");
    assert_eq!(undo(root), Ok(3));
    assert_eq!(
        fs::read_link(root.join("m")).expect("link"),
        Path::new("target")
    );
    assert_eq!(
        fs::read_to_string(root.join("keep.rs")).expect("keep"),
        "before"
    );
}

/// Safety property: once the folder a check left where a tracked link was is
/// removed, an `undo` stopped after the link is back finishes on the next run
/// and puts every file back.
#[cfg(any(unix, windows))]
#[test]
fn an_undo_stopped_after_the_link_is_back_can_be_run_again() {
    let mut bad = Vec::new();
    for crash_at in 0..400 {
        let (d, mut j) = plain_fixture();
        let root = d.path();
        if crash_at == 0 {
            if !test_symlink("target", root.join("_probe"), false) {
                return;
            }
            let _ = fs::remove_file(root.join("_probe"));
        }
        fs::write(root.join("keep.rs"), "after").expect("keep");
        j.record("m", Some((b"target".as_slice(), true)), None)
            .expect("link");
        j.record("m/x.txt", None, Some(file(b"x"))).expect("made");
        j.record("keep.rs", Some(file(b"before")), Some(file(b"after")))
            .expect("keep");
        BUDGET.with(|b| b.set(crash_at));
        let first = undo(root);
        BUDGET.with(|b| b.set(usize::MAX));
        let second = if exists(root) { undo(root) } else { Ok(0) };
        let state = ["m", "keep.rs"].map(|n| node(root, n)).join(" ");
        if second.is_err() || exists(root) || state != "m=link:target keep.rs=file:before" {
            bad.push(format!("step {crash_at}: {first:?} {second:?} {state}"));
        }
        if first.is_ok() {
            break;
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// Safety property: a path part that Windows or HFS+ resolves to `.git` (a
/// trailing dot or space, other case, HFS+ ignorable characters or the short
/// name) is refused, so `undo` never writes into the repository's metadata.
#[test]
fn a_path_part_that_resolves_to_dot_git_is_never_written_to() {
    for rel in [
        ".git./hooks/p",
        ".GIT./hooks/p",
        ".git /p",
        "GIT~1/p",
        "git~1./p",
        ".g\u{200C}it/hooks/p",
        ".git.\u{FEFF}/hooks/p",
        "git~1\u{202E}/p",
    ] {
        let d = tempfile::tempdir().expect("temp dir");
        fs::create_dir_all(d.path().join(".git/hooks")).expect(".git");
        let index = format!(
            r#"{{"complete":false,"files":["{rel}"],"created":[],"deleted":[0],"orig_links":[],"now_links":[]}}"#
        );
        handmade(d.path(), &index, &[("0", b"planted")]);
        assert_eq!(
            undo(d.path()),
            Err(format!("{rel}: not a plain path inside the repository"))
        );
        assert!(!d.path().join(".git/p").exists() && !d.path().join(".git/hooks/p").exists());
    }
}

#[test]
fn hfs_ignorable_characters_are_stripped_before_dot_git() {
    let root = Path::new("r");
    let ignored_chars = ('\u{200C}'..='\u{200F}')
        .chain('\u{202A}'..='\u{202E}')
        .chain('\u{206A}'..='\u{206F}')
        .chain(std::iter::once('\u{FEFF}'));
    for ignored in ignored_chars {
        for bad in [
            format!(".g{ignored}it/config"),
            format!(".git.{ignored}/config"),
            format!("git~1{ignored}/config"),
        ] {
            assert!(
                super::super::safe_path(root, &bad).is_err(),
                "U+{:04X} ({bad:?})",
                ignored as u32
            );
        }
    }
    for neighbour in [
        '\u{200B}', '\u{2010}', '\u{2029}', '\u{202F}', '\u{2069}', '\u{2070}', '\u{FEFE}',
        '\u{FF00}',
    ] {
        let plain = format!(".g{neighbour}it/config");
        assert!(
            super::super::safe_path(root, &plain).is_ok(),
            "neighbour U+{:04X}",
            neighbour as u32
        );
    }
}
