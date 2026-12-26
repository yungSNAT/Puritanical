use super::*;

/// A trial fails if any of `bad` is active or when `needs` is
/// active without the cut it depends on.
fn oracle<'a>(
    bad: &'static [usize],
    needs: Option<(usize, usize)>,
    runs: &'a mut usize,
) -> impl FnMut(&[usize]) -> Result<Option<String>, String> + 'a {
    move |a| {
        *runs += 1;
        assert!(*runs < 100, "the search does not end");
        let dep = needs.is_some_and(|(x, y)| a.contains(&x) && !a.contains(&y));
        Ok((dep || a.iter().any(|i| bad.contains(i))).then(|| format!("run {runs}")))
    }
}

#[test]
fn bisection_rejects_only_the_cut_that_breaks_the_check() {
    let mut runs = 0;
    let (kept, rejected) = search(4, &mut oracle(&[2], None, &mut runs)).expect("search");
    assert_eq!((kept, rejected), (vec![0, 1, 3], vec![(2, "run 6".into())]));
    // all 4, then [0,1] passes, [2,3] fails, [2] fails, [3] passes; then 2 again.
    assert_eq!(runs, 6);
}

#[test]
fn a_cut_rejected_for_order_is_retried() {
    let mut runs = 0;
    // Cut 0 (a struct) fails whilst cut 1 (its only user) stays, and cut 2
    // always fails, so the first pass splits 0 from 1.
    let (mut kept, rejected) =
        search(3, &mut oracle(&[2], Some((0, 1)), &mut runs)).expect("search");
    kept.sort_unstable();
    assert_eq!(
        (kept, rejected, runs),
        (vec![0, 1], vec![(2, "run 9".into())], 9)
    );
    let mut fails = |_: &[usize]| Err("stop".into());
    assert_eq!(search(1, &mut fails).unwrap_err(), "stop");
}

#[test]
fn a_path_git_cannot_look_up_is_named_and_the_next_still_recorded() {
    let d = tempfile::tempdir().expect("temp dir");
    let root = d.path();
    let env: HashMap<String, String> = std::env::vars().collect();
    git(root, &env, &["init", "-q"]).expect("git init");
    std::fs::write(root.join("b.txt"), "b\n").expect("write");
    let mut journal = Journal::create(root).expect("journal");
    let empty = BTreeMap::new();
    // `git ls-tree` refuses a path outside the repository.
    let changed = [("../x".to_string(), false), ("b.txt".to_string(), false)];
    let tree = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
    let maps = (&empty, &empty);
    let err =
        record_stopped((root, &env, tree), &mut journal, maps, false, &changed).expect_err("../x");
    assert!(
        err.starts_with("../x: `git --literal-pathspecs ls-tree"),
        "{err}"
    );
    // `b.txt` was recorded as made by the check, so undo removes it.
    assert_eq!(journal::undo(root), Ok(1));
    assert!(!root.join("b.txt").exists());
}

/// A fixture repository, its journal and the empty tree, for `record_stopped`.
fn stopped_fixture() -> (tempfile::TempDir, HashMap<String, String>, Journal) {
    let d = tempfile::tempdir().expect("temp dir");
    let env: HashMap<String, String> = std::env::vars().collect();
    git(d.path(), &env, &["init", "-q"]).expect("git init");
    let journal = Journal::create(d.path()).expect("journal");
    (d, env, journal)
}

/// A run over `cuts` in `a.rs`, which holds `source`, that gives a check and
/// a build no time.
fn session<'a>(
    (root, env): (&'a Path, &'a HashMap<String, String>),
    journal: Journal,
    check: &'a [String],
    cuts: &'a [Cut],
    source: &str,
) -> Session<'a> {
    let orig = BTreeMap::from([("a.rs".to_string(), source.to_string())]);
    Session {
        root,
        env,
        check,
        cuts,
        journal,
        base: Counts::new(),
        limit: Duration::ZERO,
        build_limit: Duration::ZERO,
        disk: orig.clone(),
        orig,
        runs: 0,
        stopped: Vec::new(),
        has_non_utf8: false,
        tree: String::new(),
        all_features: true,
        ignored: IgnoredSnapshot::default(),
    }
}

const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// Safety property: a journal write that fails for one changed file never
/// stops prune recording the others, names the file it could not record, and
/// leaves the journal's index as it was, so no later entry inherits its number.
#[test]
fn a_journal_write_error_names_that_path_and_the_rest_are_still_recorded() {
    let (d, env, mut journal) = stopped_fixture();
    let root = d.path();
    std::fs::write(root.join("x"), "made by the check\n").expect("write");
    // The check deleted `y`; prune's copy of it holds the original.
    let orig = BTreeMap::from([("y".to_string(), "keep\n".to_string())]);
    // `wrote/0` is a folder, so recording the first entry fails at the rename.
    std::fs::create_dir(root.join(journal::DIR).join("wrote/0")).expect("block");
    let changed = [("x".to_string(), false), ("y".to_string(), true)];
    let maps = (&orig, &BTreeMap::new());
    let err = record_stopped(
        (root, &env, EMPTY_TREE),
        &mut journal,
        maps,
        false,
        &changed,
    )
    .expect_err("x cannot be recorded");
    assert!(err.starts_with("x: "), "{err}");
    assert!(!err.contains("y: "), "{err}");
    // `y` was recorded as it was before the run and as removed since, so
    // undo puts it back (a stale entry for `x` would have it removed).
    assert_eq!(journal::undo(root), Ok(1));
    assert_eq!(
        std::fs::read_to_string(root.join("y")).expect("y"),
        "keep\n"
    );
}

use super::journal::test_symlink;

/// Records the tracked `sub/a.txt`, which the check left beneath `sub`, a link
/// outside Git's view (so it is not amongst the changed paths), to a folder
/// holding another `a.txt`.
#[cfg(any(unix, windows))]
fn under_a_link() -> Option<(tempfile::TempDir, Result<(), String>)> {
    let (d, env, mut journal) = stopped_fixture();
    let outside = d.path().join("outside");
    std::fs::create_dir(&outside).expect("outside");
    std::fs::write(outside.join("a.txt"), "outside\n").expect("write");
    if !test_symlink(&outside, d.path().join("sub"), true) {
        return None;
    }
    let orig = BTreeMap::from([("sub/a.txt".to_string(), "a\n".to_string())]);
    let changed = [("sub/a.txt".to_string(), true)];
    let maps = (&orig, &BTreeMap::new());
    let at = (d.path(), &env, EMPTY_TREE);
    let recorded = record_stopped(at, &mut journal, maps, false, &changed);
    Some((d, recorded))
}

/// Safety property: a link above a changed file that Git does not list is
/// named at the stop, as `undo` will refuse it.
#[cfg(any(unix, windows))]
#[test]
fn a_link_git_does_not_list_above_a_changed_file_is_named_at_the_stop() {
    let Some((_d, recorded)) = under_a_link() else {
        return;
    };
    assert_eq!(
        recorded,
        Err("sub/a.txt: passes through a symbolic link".to_string())
    );
}

/// Safety property: on Windows a link the check made is journalled as a link
/// (never followed) and `undo` removes it cleanly.
#[cfg(windows)]
#[test]
fn a_link_the_check_made_on_windows_is_journalled_and_undone() {
    let (d, env, mut journal) = stopped_fixture();
    std::fs::write(d.path().join("t.txt"), "t").expect("write");
    if !test_symlink("t.txt", d.path().join("l.txt"), false) {
        return; // This account cannot make links.
    }
    let empty = BTreeMap::new();
    let changed = [("l.txt".to_string(), false)];
    let at = (d.path(), &env, EMPTY_TREE);
    assert_eq!(
        record_stopped(at, &mut journal, (&empty, &empty), false, &changed),
        Ok(())
    );
    assert_eq!(journal::undo(d.path()), Ok(1));
    assert!(std::fs::symlink_metadata(d.path().join("l.txt")).is_err());
    assert_eq!(
        std::fs::read_to_string(d.path().join("t.txt")).unwrap(),
        "t"
    );
}

/// Safety property: nothing beneath a link is read through it: the file is
/// recorded as removed, not as the other folder's bytes.
#[cfg(any(unix, windows))]
#[test]
fn a_path_beneath_a_link_is_never_read_through_it_when_recorded() {
    let Some((d, _)) = under_a_link() else {
        return;
    };
    assert!(!d.path().join(journal::DIR).join("wrote/0").exists());
}

/// Safety property: when the journal cannot be repaired, the stop message
/// names every path that was left unrecorded.
#[test]
fn a_journal_that_cannot_be_repaired_names_every_unrecorded_path() {
    let (d, env, mut journal) = stopped_fixture();
    let root = d.path();
    let ignore = root.join(journal::DIR).join(".gitignore");
    std::fs::remove_file(&ignore).expect("rm");
    std::fs::create_dir(&ignore).expect("block");
    let changed = [("x".to_string(), false), ("y".to_string(), false)];
    let empty = BTreeMap::new();
    let maps = (&empty, &empty);
    let err = record_stopped((root, &env, EMPTY_TREE), &mut journal, maps, true, &changed)
        .expect_err("repair fails");
    assert!(err.ends_with("; not recorded: x, y"), "{err}");
}

/// Safety property: a path that is not a plain path inside the repository is
/// named in the error, and the original prune holds for it is still kept.
#[test]
fn a_path_that_is_not_plain_is_named_and_its_original_kept() {
    let (d, env, mut journal) = stopped_fixture();
    let orig = BTreeMap::from([(
        "a/./b".to_string(),
        "keep
"
        .to_string(),
    )]);
    let changed = [("a/./b".to_string(), true)];
    let maps = (&orig, &BTreeMap::new());
    let err = record_stopped(
        (d.path(), &env, EMPTY_TREE),
        &mut journal,
        maps,
        false,
        &changed,
    )
    .expect_err("not plain");
    assert_eq!(err, "a/./b: not a plain path inside the repository");
    let kept = std::fs::read(d.path().join(journal::DIR).join("orig/0")).expect("orig copy");
    assert_eq!(
        kept,
        b"keep
"
    );
}

/// Safety property: a path that is not plain and had no original (the check
/// made it) is named in the error, and no journal entry is made for it.
#[test]
fn a_path_that_is_not_plain_and_was_not_there_before_is_named_not_journalled() {
    let (d, env, mut journal) = stopped_fixture();
    let empty = BTreeMap::new();
    let changed = [("a/./b".to_string(), false)];
    let err = record_stopped(
        (d.path(), &env, EMPTY_TREE),
        &mut journal,
        (&empty, &empty),
        false,
        &changed,
    )
    .expect_err("not plain");
    assert_eq!(err, "a/./b: not a plain path inside the repository");
    assert!(!d.path().join(journal::DIR).join("orig/0").exists());
}

#[test]
fn a_rerun_may_take_three_times_the_first_run_and_a_minute() {
    let limits = [0, 10].map(|s| limit_after(Duration::from_secs(s)).as_secs());
    assert_eq!(limits, [60, 90]);
}

/// Safety property: a trial check killed for running past its limit is never
/// read as 'the check failed without the cut': the run stops with the limit
/// named and prune's edit is put back.
#[test]
fn a_trial_check_that_times_out_stops_the_run_and_puts_the_file_back() {
    let (d, env, journal) = stopped_fixture();
    let source = "fn a() {}
";
    std::fs::write(d.path().join("a.rs"), source).expect("write");
    let cuts = [Cut {
        path: "a.rs".into(),
        ranges: vec![(0, 10)],
        kind: "function",
        name: "a".into(),
        line: 1,
        risky: None,
    }];
    let check = ["git", "--version"].map(str::to_string);
    let mut s = session((d.path(), &env), journal, &check, &cuts, source);
    let err = s.pass(&[0]).expect_err("a timeout is not a verdict");
    assert!(err.starts_with("a trial check ran past 0 s"), "{err}");
    let err = s
        .build_failure(&[0])
        .expect_err("a build timeout is not a verdict");
    assert!(
        err.contains("`cargo check --workspace --message-format=json --quiet` ran past 0 s"),
        "{err}"
    );
    // The builds have their own limit: this one ends by failing, as there is no crate.
    s.build_limit = limit_after(Duration::ZERO);
    let failed = s.build_failure(&[0]).expect("no timeout");
    assert!(failed.is_some_and(|b| b.starts_with("`cargo check")));
    assert_eq!(s.runs, 1);
    assert!(s.abandon().ends_with("prune's edits were undone"));
    let back = std::fs::read_to_string(d.path().join("a.rs")).expect("read");
    assert_eq!(back, source);
}

/// The cut of `fn a() {}` (the first 10 bytes) in `a.rs`.
fn cut_of_first_function() -> Cut {
    Cut {
        path: "a.rs".into(),
        ranges: vec![(0, 10)],
        kind: "function",
        name: "a".into(),
        line: 1,
        risky: None,
    }
}

/// Safety property: a journal step that fails as an error, whichever step of
/// a first write it is, loses nothing: the file is back as it was, or the
/// journal is kept and `undo` puts it back.
#[test]
fn a_journal_step_that_fails_after_the_file_was_replaced_loses_nothing() {
    let source = "fn a() {}\nfn b() {}\n";
    let mut failed = 0;
    let mut bad = Vec::new();
    for step in 0..60 {
        let (d, env, journal) = stopped_fixture();
        let a = d.path().join("a.rs");
        std::fs::write(&a, source).expect("write");
        let cuts = [cut_of_first_function()];
        let mut s = session((d.path(), &env), journal, &[], &cuts, source);
        journal::BUDGET.with(|b| b.set(step));
        journal::ONE_SHOT.with(|o| o.set(true));
        let mut out = Out::default();
        let result = finish_apply(&mut s, &mut out, &[0], &[]);
        journal::BUDGET.with(|b| b.set(usize::MAX));
        journal::ONE_SHOT.with(|o| o.set(false));
        let Err(said) = result else {
            break;
        };
        failed += 1;
        assert!(out.stdout.is_empty(), "step {step} reported success");
        assert!(
            said.contains("undone") || said.contains("prune undo"),
            "step {step}: {said}"
        );
        // Whatever the journal still holds is what `undo` would put back.
        let undone = !journal::exists(d.path()) || journal::undo(d.path()).is_ok();
        let text = std::fs::read_to_string(&a).ok();
        if !undone || text.as_deref() != Some(source) {
            bad.push(format!("step {step}: {said}"));
        }
    }
    assert!(failed > 10, "only {failed} steps failed");
    assert!(bad.is_empty(), "lost the file:\n{}", bad.join("\n"));
}

#[test]
fn a_cut_set_that_would_not_parse_writes_nothing_and_runs_no_check() {
    let d = tempfile::tempdir().expect("temp dir");
    std::fs::write(d.path().join("a.rs"), "fn a() {}\n").expect("write");
    let cuts = [Cut {
        path: "a.rs".into(),
        ranges: vec![(0, 4)],
        kind: "function",
        name: "a".into(),
        line: 1,
        risky: None,
    }];
    let env = HashMap::new();
    let journal = Journal::create(d.path()).expect("journal");
    let mut s = session((d.path(), &env), journal, &[], &cuts, "fn a() {}\n");
    assert_eq!((s.pass(&[0]), s.runs), (Ok(false), 0));
    assert_eq!(s.build_failure(&[0]), Ok(Some("the parser".into())));
    let err = finish_apply(&mut s, &mut Out::default(), &[0], &[])
        .expect_err("an invalid final cut must not be reported as applied");
    assert!(err.contains("parse") && err.contains("undone"));
    assert_eq!(
        std::fs::read_to_string(d.path().join("a.rs")).expect("read"),
        "fn a() {}\n"
    );
}

/// Safety property: a tracked link the check replaced with a folder is named at
/// the stop, and once the folder is removed `undo` puts the tree back.
#[cfg(any(unix, windows))]
#[test]
fn a_tracked_link_replaced_by_a_folder_is_named_and_then_undone() {
    let (d, env, mut journal) = stopped_fixture();
    let root = d.path();
    git(root, &env, &["config", "core.autocrlf", "false"]).expect("autocrlf");
    git(root, &env, &["config", "core.symlinks", "true"]).expect("symlinks");
    if !test_symlink("target", root.join("m"), false) {
        return;
    }
    std::fs::write(root.join("keep.rs"), "before\n").expect("keep");
    git(root, &env, &["add", "-A"]).expect("add");
    let tree = git(root, &env, &["write-tree"]).expect("tree");
    std::fs::remove_file(root.join("m")).expect("rm");
    std::fs::create_dir(root.join("m")).expect("folder");
    std::fs::write(root.join("m/x.txt"), "x").expect("x");
    std::fs::write(root.join("keep.rs"), "after\n").expect("after");
    let changed = ["m", "m/x.txt", "keep.rs"].map(|p| (p.to_string(), false));
    let none = BTreeMap::new();
    let at = (root, &env, tree.trim());
    let err = record_stopped(at, &mut journal, (&none, &none), false, &changed).expect_err("named");
    assert_eq!(
        err,
        "m: a folder where a file or link was: remove it, then run `prune undo`"
    );
    std::fs::remove_dir_all(root.join("m")).expect("remove the folder");
    assert_eq!(journal::undo(root), Ok(3));
    assert_eq!(
        std::fs::read_link(root.join("m")).expect("link"),
        Path::new("target")
    );
    assert_eq!(
        std::fs::read_to_string(root.join("keep.rs")).expect("keep"),
        "before\n"
    );
}

#[cfg(unix)]
#[test]
fn a_special_file_is_named_and_kept_out_of_byte_reads() {
    use std::os::unix::net::UnixListener;

    let (d, env, mut journal) = stopped_fixture();
    let root = d.path();
    std::fs::write(root.join("keep.rs"), "before\n").expect("keep");
    git(root, &env, &["add", "-A"]).expect("add");
    let tree = git(root, &env, &["write-tree"]).expect("tree");
    std::fs::remove_file(root.join("keep.rs")).expect("rm");
    let _replaced = UnixListener::bind(root.join("keep.rs")).expect("sock");
    let _created = UnixListener::bind(root.join("new.sock")).expect("new sock");
    let changed = ["keep.rs", "new.sock"].map(|p| (p.to_string(), false));
    let none = BTreeMap::new();
    let err = record_stopped(
        (root, &env, tree.trim()),
        &mut journal,
        (&none, &none),
        false,
        &changed,
    )
    .expect_err("named");
    assert!(
        err.contains("keep.rs: a special file where a file or link was")
            && err.contains("new.sock: a special file where a file or link was"),
        "{err}"
    );
    assert!(journal::undo(root).is_err());
    std::fs::remove_file(root.join("keep.rs")).expect("rm sock");
    std::fs::remove_file(root.join("new.sock")).expect("rm new sock");
    assert_eq!(journal::undo(root), Ok(1));
    assert_eq!(
        std::fs::read_to_string(root.join("keep.rs")).expect("restored"),
        "before\n"
    );
}
