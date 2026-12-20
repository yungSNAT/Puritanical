use super::super::{BUDGET, Journal, ONE_SHOT, exists, undo};
use super::{SUFFIX, TRIES};
use std::fs;
use std::path::Path;

/// The names in `dir` a temporary sibling has, old or new.
fn temps(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("read dir")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(SUFFIX))
        .collect();
    names.sort();
    names
}

fn leftover(k: usize) -> String {
    format!(".{k}{SUFFIX}")
}

/// Leftovers beside `a.rs`: a sibling of this version and one of an older version.
fn leftovers() -> [String; 2] {
    [leftover(0), format!(".a.rs{SUFFIX}")]
}

/// A name of `len` bytes ending in `.rs`.
fn long_name(len: usize) -> String {
    format!("{}.rs", "a".repeat(len - 3))
}

/// Regression: the sibling's name no longer grows with the file's, so a file
/// whose name is near the 255-byte limit is cut and then put back.
#[test]
fn a_name_up_to_the_limit_is_written_and_undone() {
    for len in [4, 250, 255] {
        let d = tempfile::tempdir().expect("temp dir");
        let (root, name) = (d.path(), long_name(len));
        fs::write(root.join(&name), "orig").expect("write");
        let mut j = Journal::create(root).expect("create");
        j.write(&name, b"cut").expect("write");
        j.finish().expect("finish");
        assert_eq!(fs::read(root.join(&name)).expect("cut"), b"cut", "{len}");
        assert_eq!(undo(root), Ok(1), "{len}");
        assert_eq!(fs::read(root.join(&name)).expect("orig"), b"orig");
        assert!(temps(root).is_empty() && !exists(root), "{len}");
    }
}

/// Runs prune's write of a 250-byte name with a failure injected at
/// `fail_at`, once or for good, and returns whether the write went through.
fn write_failing_at(root: &Path, name: &str, fail_at: usize, once: bool) -> bool {
    ONE_SHOT.with(|o| o.set(once));
    BUDGET.with(|b| b.set(fail_at));
    let ran = Journal::create(root).and_then(|mut j| {
        j.write(name, b"cut")?;
        j.finish()
    });
    BUDGET.with(|b| b.set(usize::MAX));
    ONE_SHOT.with(|o| o.set(false));
    ran.is_ok()
}

/// Safety property: whichever step of the write fails, once or for good, the
/// file holds its original or its new bytes, the sibling made for it is gone,
/// and `undo` puts the original back.
#[test]
fn a_failure_at_any_step_never_loses_the_original() {
    let name = long_name(250);
    for once in [false, true] {
        let (mut steps, mut done) = (0, false);
        for fail_at in 0..100 {
            let d = tempfile::tempdir().expect("temp dir");
            let root = d.path();
            fs::write(root.join(&name), "orig").expect("write");
            let ok = write_failing_at(root, &name, fail_at, once);
            let at = format!("failure at step {fail_at}, once {once}");
            let now = fs::read(root.join(&name)).expect(&at);
            assert!(now == b"orig" || now == b"cut", "{at}");
            assert!(temps(root).is_empty(), "{at}: {:?}", temps(root));
            if exists(root) {
                assert!(undo(root).is_ok(), "{at}: undo");
            }
            assert_eq!(fs::read(root.join(&name)).expect(&at), b"orig", "{at}");
            steps = fail_at;
            if ok {
                done = true;
                break;
            }
        }
        assert!(done && steps > 5, "done {done} after {steps} steps");
    }
}

/// A missing destination must never serve as its own temporary file.
#[test]
fn a_temporary_name_is_distinct_from_the_destination() {
    let path = leftover(0);
    let (tmp, ()) = super::fresh(Path::new(&path), |_| Ok(())).expect("free name");
    assert_eq!(tmp, Path::new(&leftover(1)));
}

/// Only collisions justify trying another name. Preserve all other errors.
#[test]
fn a_failed_create_reports_the_first_error() {
    let err = super::fresh(Path::new("a.rs"), |_| {
        Err::<(), _>(std::io::Error::other("disk full"))
    })
    .expect_err("create failed");
    assert_eq!(err, format!("{}: disk full", leftover(0)));
}

/// Neither a write nor undo owns any file that was already there.
#[test]
fn a_leftover_file_survives_the_write_and_undo() {
    let d = tempfile::tempdir().expect("temp dir");
    let root = d.path();
    fs::write(root.join("a.rs"), "orig").expect("write");
    let others = [
        ".keep",
        "x.puritanical-prune.tmp",
        ".notes.puritanical-prune.tmp",
    ];
    for n in others {
        fs::write(root.join(n), "user").expect("other");
    }
    for n in leftovers() {
        fs::write(root.join(n), "partial").expect("leftover");
    }
    let mut j = Journal::create(root).expect("create");
    j.write("a.rs", b"cut").expect("write");
    for n in leftovers() {
        assert_eq!(fs::read(root.join(&n)).expect(&n), b"partial");
    }
    assert_eq!(temps(root).len(), 4);
    assert_eq!(fs::read(root.join("a.rs")).expect("a"), b"cut");
    assert_eq!(undo(root), Ok(1));
    assert_eq!(fs::read(root.join("a.rs")).expect("a"), b"orig");
    for n in leftovers() {
        assert_eq!(fs::read(root.join(&n)).expect(&n), b"partial");
    }
    assert_eq!(temps(root).len(), 4);
    for n in others {
        assert_eq!(fs::read(root.join(n)).expect(n), b"user", "{n}");
    }
}

/// Safety property: a leftover sibling that is a link is never followed, by
/// the write or by `undo`. Both the link and its target survive.
#[cfg(unix)]
#[test]
fn a_leftover_link_is_never_followed() {
    let d = tempfile::tempdir().expect("temp dir");
    let outside = tempfile::tempdir().expect("outside");
    let target = outside.path().join("target.txt");
    fs::write(&target, "outside").expect("target");
    let root = d.path();
    fs::write(root.join("a.rs"), "orig").expect("write");
    for n in leftovers() {
        std::os::unix::fs::symlink(&target, root.join(n)).expect("link");
    }
    let mut j = Journal::create(root).expect("create");
    j.write("a.rs", b"cut").expect("write");
    for n in leftovers() {
        assert_eq!(fs::read_link(root.join(&n)).expect(&n), target);
    }
    assert_eq!(fs::read(&target).expect("target"), b"outside");
    assert_eq!(fs::read(root.join("a.rs")).expect("a"), b"cut");
    assert_eq!(undo(root), Ok(1));
    for n in leftovers() {
        assert_eq!(fs::read_link(root.join(&n)).expect(&n), target);
    }
    assert_eq!(fs::read(&target).expect("target"), b"outside");
    assert_eq!(fs::read(root.join("a.rs")).expect("a"), b"orig");
}

/// Safety property: a folder with a temporary name is passed over by the
/// write and left in place by `undo`.
#[cfg(unix)]
#[test]
fn a_leftover_folder_is_passed_over_and_kept() {
    let d = tempfile::tempdir().expect("temp dir");
    let root = d.path();
    fs::write(root.join("a.rs"), "orig").expect("write");
    fs::create_dir(root.join(leftover(0))).expect("dir");
    let mut j = Journal::create(root).expect("create");
    j.write("a.rs", b"cut").expect("write");
    assert_eq!(undo(root), Ok(1));
    assert!(root.join(leftover(0)).is_dir(), "undo removed the folder");
    assert_eq!(temps(root), [leftover(0)]);
}

/// Safety property: when every temporary name is taken, the write is refused
/// with a reason and nothing changes.
#[test]
fn every_name_taken_refuses_the_write_and_changes_nothing() {
    let d = tempfile::tempdir().expect("temp dir");
    let root = d.path();
    fs::write(root.join("a.rs"), "orig").expect("write");
    for k in 0..TRIES {
        fs::write(root.join(leftover(k)), "partial").expect("leftover");
    }
    let mut j = Journal::create(root).expect("create");
    let err = j.write("a.rs", b"cut").expect_err("refused");
    assert!(err.contains("no free temporary name"), "{err}");
    assert_eq!(fs::read(root.join("a.rs")).expect("a"), b"orig");
    assert_eq!(temps(root).len(), TRIES);
    for n in temps(root) {
        assert_eq!(fs::read(root.join(&n)).expect(&n), b"partial", "{n}");
    }
}
