// SPDX-License-Identifier: Apache-2.0

//! `prune`'s finder on files that a bench reaches by `#[path]`: they are
//! risky in their own package and in the workspace's other packages.

mod prune_support;
mod support;

use prune_support::{IGNORE, MANIFEST, prune, repo};

/// `#[path]` modules in a bench, which no build prune runs compiles, so
/// `helper` in `util` is dead in all 4.
fn bench(to: &str) -> String {
    format!("#[path = \"{to}\"]\nmod util;\n\nfn main() {{\n    util::helper();\n}}\n")
}

const LIB_U: &str = "mod util;\n\npub fn api() {}\n";
const UTIL_U: &str = "pub fn helper() {}\n";
const BENCH: &str = "\n[[bench]]\nname = \"b\"\nharness = false\n";

/// Asserts `helper` in `file` is the one candidate, risky for `why`. Before
/// prune read bench trees, it was a plain candidate: `1 candidate(s), 0 risky`.
fn helper_risky(out: &str, file: &str, why: &str) {
    let line = format!("{file}:1 function `helper` (risky: ");
    assert!(out.starts_with(&line), "{out}");
    assert_eq!(
        out,
        format!(
            "{line}{why}; cut only with --risky)\n\
             1 candidate(s), 1 risky. Dry run: nothing changed. To cut: puritanical-tools prune --apply -- <check command>\n"
        )
    );
}

#[test]
fn a_file_only_its_own_bench_reaches_by_path_is_risky() {
    let manifest = format!("{MANIFEST}{BENCH}");
    let own = repo(&[
        ("Cargo.toml", manifest.as_str()),
        (".gitignore", IGNORE),
        ("src/lib.rs", LIB_U),
        ("src/util.rs", UTIL_U),
        ("benches/b.rs", bench("../src/util.rs").as_str()),
    ]);
    let why = "package has a #[path] module, attribute macro or macro call";
    helper_risky(&prune(own.path(), &[]).stdout, "src/util.rs", why);
}

#[test]
fn a_file_another_members_bench_reaches_by_path_is_risky() {
    let package = |name: &str, more: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{more}")
    };
    let other = repo(&[
        (
            "Cargo.toml",
            "[workspace]\nmembers = [\"a\", \"b\"]\nresolver = \"3\"\n",
        ),
        (".gitignore", IGNORE),
        ("a/Cargo.toml", package("a", "").as_str()),
        ("a/src/lib.rs", LIB_U),
        ("a/src/util.rs", UTIL_U),
        ("b/Cargo.toml", package("b", BENCH).as_str()),
        ("b/src/lib.rs", ""),
        ("b/benches/b.rs", bench("../../a/src/util.rs").as_str()),
    ]);
    let why = "another package has a #[path] module, attribute macro or macro call";
    helper_risky(&prune(other.path(), &[]).stdout, "a/src/util.rs", why);
}
