use super::*;

#[test]
fn cfgs_the_builds_cover_are_told_from_the_rest() {
    assert!(!uncovered_cfg(
        "#[cfg(test)] #[cfg(feature = \"x-unix\")] cfg!(all(not(test), any(test, feature = \"y\")))"
    ));
    assert!(!uncovered_cfg("#[cfg_attr(test, derive(Debug))] config(a)"));
    assert!(!uncovered_cfg("a cfg is not a cfg("));
    assert!(!uncovered_cfg("#[cfg(feature = \"not(feature)\")]"));
    assert!(uncovered_cfg("#[cfg(unix)]"));
    assert!(uncovered_cfg("if cfg!(target_os = \"linux\") {}"));
    assert!(uncovered_cfg("#[cfg_attr(debug_assertions, inline)]"));
    assert!(uncovered_cfg("#[cfg(all(test, windows)"));
    // `not` around a feature: code only a build without it compiles.
    assert!(uncovered_cfg("#[cfg(not(feature = \"std\"))]"));
    assert!(uncovered_cfg("#[cfg_attr(not(feature = \"a\"), no_std)]"));
    assert!(uncovered_cfg("cfg!(not (any(test, feature = \"y\")))"));
}

/// Safety property: a bracket or the word `not` inside a string literal in a
/// cfg never changes where the predicate ends, so a later `not(feature)` is
/// still found and the package stays risky.
#[test]
fn brackets_in_a_cfg_string_do_not_hide_a_later_not_feature() {
    assert!(uncovered_cfg(
        "#[cfg(all(feature = \"a))\", not(feature = \"b\")))]"
    ));
    // An escaped quote does not end the string early.
    assert!(uncovered_cfg(
        "#[cfg(all(feature = \"a\\\"))\", not(feature = \"b\")))]"
    ));
    assert!(!uncovered_cfg("#[cfg(all(feature = \"a))\", test))]"));
    assert!(!uncovered_cfg("#[cfg(feature = \"not(feature)\")]"));
}

/// A large generated file of feature-only cfgs is scanned in time linear in
/// its size (the old scan copied the rest of the file for every cfg).
#[test]
fn many_cfgs_are_scanned_in_linear_time() {
    let text = "#[cfg(feature = \"a\")]\nfn f() {}\n".repeat(32_000);
    let start = std::time::Instant::now();
    assert!(!uncovered_cfg(&text));
    let took = start.elapsed();
    assert!(took.as_secs() < 5, "32,000 cfgs took {took:?}");
}

#[test]
fn a_comment_in_a_cfg_or_a_macro_call_among_items_is_not_followed() {
    // A comment can hide `not` from the scan: prune does not read through one.
    assert!(uncovered_cfg("#[cfg(not/**/(feature = \"std\"))]"));
    // So can one between `cfg` and its `(`; `cfg ! (..)` is a call too.
    assert!(uncovered_cfg("#[cfg /* c */ (not(feature = \"std\"))]"));
    assert!(uncovered_cfg(
        "#[cfg_attr // c\n (not(feature = \"a\"), no_std)]"
    ));
    assert!(uncovered_cfg("cfg ! (unix)"));
    assert!(!uncovered_cfg("#[cfg (test)]"));
    assert!(uncovered_cfg(
        "#[cfg(all(test, // test\n feature = \"a\"))]"
    ));
    let d = tempfile::tempdir().expect("temp dir");
    let lib = d.path().join("lib.rs");
    // A macro call can expand to `mod util;`; a macro definition loads nothing.
    std::fs::write(&lib, "macro_rules! m { () => { mod util; } }\n").expect("lib");
    assert!(scan::tree(&lib).is_ok());
    std::fs::write(&lib, "macro_rules! m { () => { mod util; } }\nm!();\n").expect("lib");
    assert!(scan::tree(&lib).is_err());
    std::fs::write(&lib, "mod inner { thread_local! {} }\n").expect("lib");
    assert!(scan::tree(&lib).is_err());
}

#[cfg(unix)]
#[test]
fn a_module_tree_lists_each_file_once() {
    let d = tempfile::tempdir().expect("temp dir");
    let at = |p: &str| d.path().join(p);
    std::fs::write(at("lib.rs"), "mod a;\nmod b;\nmod inner {\n    mod c;\n}\n").expect("lib");
    std::fs::write(at("a.rs"), "fn x() {}\n").expect("a");
    // `b` loads the same file as `a`, through a symbolic link.
    std::os::unix::fs::symlink("a.rs", at("b.rs")).expect("symlink");
    std::fs::create_dir(at("inner")).expect("dir");
    std::fs::write(at("inner/c.rs"), "").expect("c");
    let files = scan::tree(&at("lib.rs")).expect("tree");
    let names: Vec<_> = files
        .iter()
        .map(|f| f.file_name().expect("name").to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["a.rs", "c.rs", "lib.rs"]);
}

#[test]
fn spans_come_only_from_dead_code_in_lib_and_bin_targets() {
    let msg = |code: &str, kind: &str, primary: bool| {
        format!(
            r#"{{"reason":"compiler-message","manifest_path":"/w/p/Cargo.toml","target":{{"kind":["{kind}"]}},"message":{{"code":{{"code":"{code}"}},"spans":[{{"file_name":"src/lib.rs","byte_start":3,"byte_end":7,"is_primary":{primary}}}]}}}}"#
        )
    };
    let json = [
        msg("dead_code", "lib", true),
        msg("dead_code", "lib", false),
        msg("unused_imports", "lib", true),
        msg("dead_code", "custom-build", true),
        "not json".into(),
        r#"{"reason":"compiler-message","target":{"kind":["bin"]},"message":{"code":{"code":"dead_code"},"spans":[{"file_name":"src/main.rs","is_primary":true}]}}"#.into(),
        r#"{"reason":"compiler-message","target":{"kind":["bin"]},"message":{"code":{"code":"dead_code"},"spans":[{"file_name":"src/main.rs","byte_start":0,"byte_end":1,"is_primary":true}]}}"#.into(),
    ]
    .join("\n");
    let mut packages = BTreeMap::new();
    let spans = dead_spans(&json, &mut packages);
    assert_eq!(
        spans.into_iter().map(|(_, s)| s).collect::<Vec<_>>(),
        [
            ("src/lib.rs".to_string(), 3, 7),
            ("src/main.rs".to_string(), 0, 1)
        ]
    );
    assert_eq!(
        (packages["src/lib.rs"].as_path(), packages.len()),
        (Path::new("/w/p"), 1)
    );
}

#[test]
fn a_module_folder_named_target_is_read_and_a_build_folder_is_not() {
    let d = tempfile::tempdir().expect("temp dir");
    let at = |p: &str| d.path().join(p);
    std::fs::create_dir_all(at("target/debug")).expect("build dir");
    std::fs::write(
        at("target/CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n",
    )
    .expect("tag");
    std::fs::write(at("target/debug/out.rs"), "#[cfg(windows)] fn f() {}\n").expect("out");
    assert!(!package_has_platform_cfg(d.path()));
    // A pre-existing untagged `target/` beside `Cargo.toml` is a build folder too.
    std::fs::remove_file(at("target/CACHEDIR.TAG")).expect("rm tag");
    std::fs::write(at("Cargo.toml"), "[package]\n").expect("manifest");
    assert!(!package_has_platform_cfg(d.path()));
    // `mod target;` is ordinary Rust: its cfgs count.
    std::fs::create_dir_all(at("src/target")).expect("module dir");
    std::fs::write(at("src/target/mod.rs"), "#[cfg(windows)] fn f() {}\n").expect("module");
    assert!(package_has_platform_cfg(d.path()));
}

#[test]
fn the_finder_times_its_slowest_build() {
    let d = tempfile::tempdir().expect("temp dir");
    std::fs::write(
        d.path().join("Cargo.toml"),
        "[package]\nname = \"timed\"\nedition = \"2024\"\n[lib]\npath = \"lib.rs\"\n",
    )
    .expect("manifest");
    std::fs::write(d.path().join("lib.rs"), "fn dead() {}\n").expect("lib");
    // `find` takes the root as `prune` passes it: a temp folder can be a link
    // (macOS) or a short name (Windows).
    let root = d.path().canonicalize().expect("root");
    let found = find(&root, &std::env::vars().collect()).expect("found");
    assert_eq!(found.cuts.len(), 1);
    assert!(found.slowest_build > Duration::ZERO);
}
