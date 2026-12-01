use super::*;

/// `pass` that fails while any of `bad` is active, or when `needs` is
/// active without the cut it depends on.
fn oracle<'a>(
    bad: &'static [usize],
    needs: Option<(usize, usize)>,
    runs: &'a mut usize,
) -> impl FnMut(&[usize]) -> Result<bool, String> + 'a {
    move |a| {
        *runs += 1;
        let dep = needs.is_some_and(|(x, y)| a.contains(&x) && !a.contains(&y));
        Ok(!dep && !a.iter().any(|i| bad.contains(i)))
    }
}

#[test]
fn bisection_rejects_only_the_cut_that_breaks_the_check() {
    let mut runs = 0;
    let (kept, rejected) = search(4, &mut oracle(&[2], None, &mut runs)).expect("search");
    assert_eq!((kept, rejected), (vec![0, 1, 3], vec![2]));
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
    assert_eq!((kept, rejected, runs), (vec![0, 1], vec![2], 9));
    let mut fails = |_: &[usize]| Err::<bool, String>("stop".into());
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
    let err = record_stopped((root, &env, tree), &mut journal, maps, false, &changed)
        .expect_err("../x");
    assert!(
        err.starts_with("../x: `git --literal-pathspecs ls-tree"),
        "{err}"
    );
    // `b.txt` was recorded as made by the check, so undo removes it.
    assert_eq!(journal::undo(root), Ok(1));
    assert!(!root.join("b.txt").exists());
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
    let orig = BTreeMap::from([("a.rs".to_string(), "fn a() {}\n".to_string())]);
    let env = HashMap::new();
    let journal = Journal::create(d.path()).expect("journal");
    let mut s = Session {
        root: d.path(),
        env: &env,
        check: &[],
        cuts: &cuts,
        journal,
        base: Counts::new(),
        limit: Duration::ZERO,
        disk: orig.clone(),
        orig,
        runs: 0,
        stopped: Vec::new(),
        tree: String::new(),
        all_features: true,
    };
    assert_eq!((s.pass(&[0]), s.runs), (Ok(false), 0));
    assert_eq!(
        std::fs::read_to_string(d.path().join("a.rs")).expect("read"),
        "fn a() {}\n"
    );
}
