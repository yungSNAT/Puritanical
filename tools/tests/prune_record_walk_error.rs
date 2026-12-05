// SPDX-License-Identifier: Apache-2.0

//! `prune` when a check creates an untracked path that `walk` refuses.

mod prune_support;
mod support;

use prune_support::{IGNORE, MANIFEST, clean, prune, read, repo};
use puritanical_tools::prune::journal;
use std::fs;

const LIB: &str = "pub fn live() {}\n\nfn plain() {}\n";

/// Safety property: when a check creates an untracked entry whose path `walk`
/// refuses (such as a nested Git repository listed with a trailing `/`),
/// `prune` reports the path error without recording a journal entry for it,
/// still records other changed files, and `undo` restores them.
#[test]
fn an_untracked_unwalkable_path_is_named_not_journalled_and_other_files_undo() {
    let d = repo(&[
        ("Cargo.toml", MANIFEST),
        (".gitignore", IGNORE),
        ("src/lib.rs", LIB),
        ("other.txt", "x\n"),
    ]);
    let dir = d.path();
    let alias = "alias.chk=!grep -q 'fn plain' src/lib.rs || { git init -q nested; echo y >> other.txt; }; echo 'test result: ok. 1 passed;'";
    let out = prune(dir, &["--apply", "--", "git", "-c", alias, "chk"]);
    assert_eq!(out.code, 1);
    assert_eq!(
        out.stderr,
        "prune: the check changed files itself, so the run stopped: other.txt, nested/; \
         recording them failed: nested/: not a plain path inside the repository; \
         prune undid its own edits; `prune undo` puts back the other changed files\n"
    );
    let index = read(dir, &format!("{}/journal.json", journal::DIR));
    assert!(!index.contains("\"nested/\""), "{index}");
    let undo = prune(dir, &["undo"]);
    assert_eq!(undo.code, 0, "{}", undo.stderr);
    assert_eq!(read(dir, "other.txt"), "x\n");
    assert!(dir.join("nested/.git").is_dir());
    fs::remove_dir_all(dir.join("nested")).expect("rm nested");
    clean(dir);
}
