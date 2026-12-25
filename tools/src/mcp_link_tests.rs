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

// Open through a link standing in for a folder, put the real folder back,
// then put the link back: the open file is outside at each step.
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
#[cfg(any(target_os = "linux", target_os = "macos"))]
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

// A hard link is judged by the name the file was opened by, on Linux and
// macOS alike: an outside file linked into the root counts as inside it, and
// a file inside the root with a second name outside is inside when opened by
// its inside name and outside when opened by the other.
#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn a_hard_link_is_judged_by_the_name_it_was_opened_by() {
    let (_dir, root, outside) = tests::tree();
    std::fs::hard_link(outside.join("a.txt"), root.join("in.txt")).expect("link in");
    std::fs::hard_link(root.join("sub/a.txt"), outside.join("b.txt")).expect("link out");
    let check = |name: std::path::PathBuf| {
        let f = std::fs::File::open(&name).expect("open");
        super::opened_inside(&root, &name, &f).expect("ok")
    };
    assert!(check(root.join("in.txt")), "an outside file linked in");
    assert!(!check(outside.join("a.txt")), "that file by its own name");
    assert!(check(root.join("sub/a.txt")), "an inside file by its name");
    assert!(
        !check(outside.join("b.txt")),
        "that file by its outside name"
    );
}

// Direct coverage of `path_names_open_file` on all Unix targets (the macOS
// hard-link path and the non-Linux/macOS fallback): refuses escapes, parent
// traversal, missing paths, non-directory intermediates, symlinks and inode
// mismatches, whilst accepting matching hard links and propagating unexpected
// OS errors.
#[test]
fn path_names_open_file_refuses_escapes_links_and_mismatches() {
    let (_dir, root, outside) = tests::tree();
    std::fs::hard_link(outside.join("a.txt"), root.join("in.txt")).expect("link in");
    std::os::unix::fs::symlink(&outside, root.join("symdir")).expect("symlink dir");
    std::os::unix::fs::symlink(outside.join("a.txt"), root.join("sub/symfile"))
        .expect("symlink file");

    let inside_meta = std::fs::File::open(root.join("sub/a.txt"))
        .expect("open inside")
        .metadata()
        .expect("meta");
    let outside_meta = std::fs::File::open(outside.join("a.txt"))
        .expect("open outside")
        .metadata()
        .expect("meta");
    let check = |p: std::path::PathBuf, m: &std::fs::Metadata| {
        super::path_names_open_file(&root, &p, m).expect("ok")
    };

    assert!(check(root.join("sub/a.txt"), &inside_meta));
    assert!(check(root.join("sub/./a.txt"), &inside_meta));
    assert!(check(root.join("in.txt"), &outside_meta));

    assert!(!check(outside.join("a.txt"), &outside_meta));
    assert!(!check(root.clone(), &inside_meta));
    assert!(!check(root.join("sub/../sub/a.txt"), &inside_meta));
    assert!(!check(root.join("missing/a.txt"), &inside_meta));
    assert!(!check(root.join("sub/a.txt/child"), &inside_meta));
    assert!(!check(root.join("symdir/a.txt"), &outside_meta));
    assert!(!check(root.join("sub/missing.txt"), &inside_meta));
    assert!(!check(root.join("sub/symfile"), &outside_meta));
    assert!(!check(root.join("sub/a.txt"), &outside_meta));

    let too_long = "a".repeat(300);
    assert!(super::path_names_open_file(&root, &root.join(&too_long), &inside_meta).is_err());
    assert!(
        super::path_names_open_file(&root, &root.join(&too_long).join("a.txt"), &inside_meta)
            .is_err()
    );
}

// Even when an outside file has multiple hard links (taking `path_names_open_file`
// on macOS), flipping a directory and a symlink during the check never says
// inside.
#[test]
fn a_hard_linked_outside_file_flipped_during_the_check_is_never_inside() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (_dir, root, outside) = tests::tree();
    std::fs::hard_link(outside.join("a.txt"), outside.join("a2.txt")).expect("second outside link");
    let (sub, held, checked) = (root.join("sub"), root.join("held"), root.join("sub/a.txt"));
    let f = opened_through_a_link(&root, &outside);
    let meta = f.metadata().expect("meta");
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
        let any = (0..5_000).any(|_| {
            super::path_names_open_file(&root, &checked, &meta).unwrap_or(false)
                || super::opened_inside(&root, &checked, &f).unwrap_or(false)
        });
        stop.store(true, Ordering::Relaxed);
        any
    });
    assert!(!inside, "the hard-linked outside file is outside the root");
}
