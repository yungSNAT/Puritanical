// SPDX-License-Identifier: Apache-2.0

//! The MCP `file` check against a link swapped in around the open: the cases
//! that need `std::os::unix`, in their own file to keep `mcp.rs` short.

use super::tests;

/// `root/sub/a.txt` opened through a link to `outside` standing in for
/// `sub`; then the link goes and the real folder is put back. The open
/// file is outside the root, whatever its name resolves to now.
fn opened_through_a_link(root: &std::path::Path, outside: &std::path::Path) -> std::fs::File {
    let (sub, held) = (root.join("sub"), root.join("held"));
    std::fs::rename(&sub, &held).expect("hold the folder");
    std::os::unix::fs::symlink(outside, &sub).expect("link in");
    let f = std::fs::File::open(sub.join("a.txt")).expect("open through the link");
    std::fs::remove_file(&sub).expect("link out");
    std::fs::rename(&held, &sub).expect("folder back");
    f
}

// The reviewer's sequence: open through the link, put the real folder
// back, put the link back. The open file is outside at each step.
#[test]
fn a_link_swapped_in_out_and_in_again_is_still_refused() {
    let (_dir, root, outside) = tests::tree();
    let (sub, checked) = (root.join("sub"), root.join("sub/a.txt"));
    let f = opened_through_a_link(&root, &outside);
    assert!(!super::opened_inside(&root, &checked, &f).expect("ok"));
    std::fs::rename(&sub, root.join("held")).expect("hold the folder");
    std::os::unix::fs::symlink(&outside, &sub).expect("link in again");
    assert!(!super::opened_inside(&root, &checked, &f).expect("ok"));
}

// The same swap whilst the check runs: a thread flips the folder and the
// link as fast as it can, and the check must never say inside. A refusal
// or an error is fine.
#[test]
fn a_link_flipped_during_the_check_is_never_inside() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (_dir, root, outside) = tests::tree();
    let (sub, held, checked) = (root.join("sub"), root.join("held"), root.join("sub/a.txt"));
    let f = opened_through_a_link(&root, &outside);
    let stop = AtomicBool::new(false);
    let inside = std::thread::scope(|s| {
        s.spawn(|| {
            while !stop.load(Ordering::Relaxed) {
                let _ = std::fs::rename(&sub, &held);
                let _ = std::os::unix::fs::symlink(&outside, &sub);
                let _ = std::fs::remove_file(&sub);
                let _ = std::fs::rename(&held, &sub);
            }
        });
        let any = (0..20_000).any(|_| super::opened_inside(&root, &checked, &f).unwrap_or(false));
        stop.store(true, Ordering::Relaxed);
        any
    });
    assert!(!inside, "the open file is outside the root");
}

// A root reached through a symbolic link (macOS puts its temporary
// folders under `/var`, a link to `/private/var`) reads its own files:
// `serve` resolves the root, and the open file's path is compared to it.
#[test]
fn a_root_under_a_linked_folder_reads_its_own_files() {
    let (dir, _, _) = tests::tree();
    let alias = dir.path().join("alias");
    std::os::unix::fs::symlink(dir.path(), &alias).expect("symlink");
    let root = alias.join("work").canonicalize().expect("root");
    assert_eq!(super::file(&root, "sub/a.txt"), Ok(b"inside".to_vec()));
}
