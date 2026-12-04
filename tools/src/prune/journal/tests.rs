use super::*;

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

/// What the check left in `root`: a file replaced by a link, links retargeted,
/// removed and made, a link replaced by a file, and a folder replaced by a
/// link; and the journal that records them.
#[cfg(unix)]
fn links_a_check_left(root: &Path) {
    use std::os::unix::fs::symlink;
    let link = |t: &'static str| -> Saved<'static> { (t.as_bytes(), true) };
    symlink("elsewhere", root.join("f")).expect("f");
    symlink("t2", root.join("l")).expect("l");
    symlink("made", root.join("n")).expect("n");
    fs::write(root.join("k"), "k file").expect("k");
    symlink("outside", root.join("sub")).expect("sub");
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
}

/// `n` in `root` as one word: absent, a link and its target, a folder or a file and its text.
#[cfg(unix)]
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
#[cfg(unix)]
#[test]
fn an_undo_stopped_at_any_step_can_be_run_again_with_links() {
    let want =
        "f=file:f before l=link:t1 m=link:t1 n=absent k=link:t1 sub=dir sub/a.txt=file:sub a";
    let mut bad = Vec::new();
    let mut steps = 0;
    for crash_at in 0..400 {
        let d = tempfile::tempdir().expect("temp dir");
        let root = d.path();
        links_a_check_left(root);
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
#[cfg(unix)]
#[test]
fn a_link_swapped_after_the_stop_is_refused_and_left_alone() {
    let (d, mut j) = plain_fixture();
    let root = d.path();
    std::os::unix::fs::symlink("made", root.join("n")).expect("link");
    j.record("n", None, Some((b"made".as_slice(), true)))
        .expect("record");
    fs::remove_file(root.join("n")).expect("rm");
    std::os::unix::fs::symlink("swapped", root.join("n")).expect("swap");
    let err = undo(root).expect_err("refused");
    assert!(err.contains("edited since prune wrote them: n"), "{err}");
    assert_eq!(
        fs::read_link(root.join("n")).expect("link"),
        Path::new("swapped")
    );
}

/// Safety property: an atomic replace over a link never follows it and never
/// leaves the path absent: at each step it holds the link or the new bytes.
#[cfg(unix)]
#[test]
fn replacing_a_link_never_follows_it_nor_leaves_the_path_absent() {
    let mut done = false;
    for crash_at in 0..20 {
        let d = tempfile::tempdir().expect("temp dir");
        let outside = d.path().join("outside.txt");
        fs::write(&outside, "outside").expect("write");
        let f = d.path().join("f");
        std::os::unix::fs::symlink(&outside, &f).expect("link");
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
#[cfg(unix)]
#[test]
fn a_link_above_a_recorded_file_that_is_not_journalled_stops_undo() {
    let (d, mut j) = plain_fixture();
    let root = d.path();
    j.record("sub/a.txt", Some(file(b"a")), None)
        .expect("record");
    std::os::unix::fs::symlink("elsewhere", root.join("sub")).expect("link");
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
#[cfg(unix)]
#[test]
fn a_leftover_temporary_link_does_not_block_putting_a_link_back() {
    let (d, mut j) = plain_fixture();
    let root = d.path();
    j.record("l", Some((b"target".as_slice(), true)), None)
        .expect("record");
    std::os::unix::fs::symlink("stale", root.join(".l.puritanical-prune.tmp")).expect("tmp");
    assert_eq!(undo(root), Ok(1));
    assert_eq!(
        fs::read_link(root.join("l")).expect("link"),
        Path::new("target")
    );
    assert!(fs::symlink_metadata(root.join(".l.puritanical-prune.tmp")).is_err());
}

/// Safety property: undo never writes through a link, even one the journal
/// lists as there before the run: a file beneath it is refused, and nothing
/// outside the repository is touched.
#[cfg(unix)]
#[test]
fn a_kept_link_above_a_recorded_file_is_never_written_through() {
    let (d, mut j) = plain_fixture();
    let outside = tempfile::tempdir().expect("outside");
    let target = outside.path().to_str().expect("utf8").as_bytes().to_vec();
    std::os::unix::fs::symlink(outside.path(), d.path().join("l")).expect("link");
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
