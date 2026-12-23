// SPDX-License-Identifier: Apache-2.0

//! `prune --apply` keeps a cut only while every build the finder ran still
//! passes, including those the check never compiles.

mod prune_support;
mod support;

use prune_support::{IGNORE, MANIFEST, clean, env, prune, read, repo};
use std::path::Path;
use std::process::Command;

/// Whether the 4 builds the finder runs all pass in `dir`.
fn builds_pass(dir: &Path) -> bool {
    let builds: [&[&str]; 4] = [
        &[],
        &["--profile", "test"],
        &["--all-features"],
        &["--profile", "test", "--all-features"],
    ];
    builds.iter().all(|args| {
        Command::new("cargo")
            .args(["check", "--workspace", "--quiet"])
            .args(*args)
            .current_dir(dir)
            .env_clear()
            .envs(env())
            .status()
            .expect("cargo")
            .success()
    })
}

#[test]
fn a_cut_that_breaks_a_build_the_check_skips_is_not_kept() {
    // `helper`'s only user is dead code `cargo test` never compiles: behind a
    // feature in a library, and outside `cfg(test)` in a binary.
    let tests = "\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn api() {\n        assert_eq!(super::api(), 1);\n    }\n}\n";
    for (file, line, features, src) in [
        (
            "src/lib.rs",
            10,
            " --all-features",
            "pub fn api() -> u32 {\n    1\n}\n\n#[cfg(feature = \"extra\")]\nfn old() {\n    helper()\n}\n\nfn helper() {}\n",
        ),
        (
            "src/main.rs",
            14,
            "",
            "fn main() {\n    api();\n}\n\nfn api() -> u32 {\n    1\n}\n\n#[cfg(not(test))]\nfn old() {\n    helper()\n}\n\nfn helper() {}\n",
        ),
    ] {
        let src = format!("{src}{tests}");
        let d = repo(&[
            ("Cargo.toml", MANIFEST),
            (".gitignore", IGNORE),
            (file, &src),
        ]);
        let dir = d.path();
        let out = prune(dir, &["--apply", "--", "cargo", "test", "--quiet"]);
        assert_eq!(out.code, 0, "{}", out.stderr);
        assert!(
            out.stdout.ends_with(&format!(
                "kept {file}:{line} function `helper` (`cargo check --workspace --message-format=json --quiet{features}` failed without it)\n\
                 0 of 1 cut after 1 check run(s); nothing changed\n"
            )),
            "{}",
            out.stdout
        );
        assert_eq!(read(dir, file), src);
        clean(dir);
        assert!(builds_pass(dir), "{file}");
    }
}

#[test]
fn a_second_search_keeps_the_cuts_every_build_allows() {
    // The check rejects `first`; cutting `helper` breaks the all-features
    // build, so the second search, over the kept cuts `helper` and `plain`
    // (indices 1 and 2 of the 3), keeps `plain` and rejects `helper`.
    let lib = "fn first() {}\n\n#[cfg(feature = \"extra\")]\nfn old() {\n    helper()\n}\n\nfn helper() {}\n\nfn plain() {}\n";
    let d = repo(&[
        ("Cargo.toml", MANIFEST),
        (".gitignore", IGNORE),
        ("src/lib.rs", lib),
    ]);
    let dir = d.path();
    let out = prune(
        dir,
        &[
            "--apply",
            "--uncounted",
            "--",
            "git",
            "grep",
            "-q",
            "fn first",
        ],
    );
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(
        out.stdout.ends_with(
            "cut src/lib.rs:10 function `plain`\n\
             kept src/lib.rs:1 function `first` (the check failed without it)\n\
             kept src/lib.rs:8 function `helper` (`cargo check --workspace --message-format=json --quiet --all-features` failed without it)\n\
             1 of 3 cut after 5 check run(s); review with `git diff`; `prune undo` restores, `prune keep` accepts\n"
        ),
        "{}",
        out.stdout
    );
    let now = read(dir, "src/lib.rs");
    assert!(
        now.contains("fn first") && now.contains("fn helper") && !now.contains("fn plain"),
        "{now}"
    );
    assert!(builds_pass(dir));
}
