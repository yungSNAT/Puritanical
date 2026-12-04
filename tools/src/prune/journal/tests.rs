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

fn file(bytes: &[u8]) -> Copy<'_> {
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
