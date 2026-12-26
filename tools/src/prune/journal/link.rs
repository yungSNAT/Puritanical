// SPDX-License-Identifier: Apache-2.0

//! The journal's view of a path: its bytes or a symbolic link's target, read
//! and put back without ever following a link.

#[cfg(windows)]
#[path = "win_link.rs"]
mod win;

#[cfg(unix)]
use super::rename;
#[cfg(windows)]
use super::step;
#[cfg(any(unix, windows))]
use super::temp;
use super::{Entries, io, original, sync_dir};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

#[cfg(windows)]
pub use win::read_link_bytes;
#[cfg(windows)]
pub(super) use win::{
    check_plan_restorable, cleanup_tmp, finish_staged, make_link, rename_over_link, same_link,
    staged_orig, write_orig_link_kinds,
};

/// A path's state: its bytes, or the target of a symbolic link.
#[derive(PartialEq)]
pub(super) enum Node {
    Absent,
    File(Vec<u8>),
    Link(Vec<u8>),
    /// Anything else (a folder, say), which a journal never holds.
    Other,
}

/// A copy the journal keeps: bytes, and whether they are a link's target.
pub type Saved<'a> = (&'a [u8], bool);

pub(super) fn verify_plan(
    root: &Path,
    e: &Entries,
    plan: &[(usize, std::path::PathBuf, Node)],
    edited: &[&str],
) -> Result<(), String> {
    if !edited.is_empty() {
        return Err(format!(
            "undo refused, nothing changed: edited since prune wrote them: {}",
            edited.join(", ")
        ));
    }
    #[cfg(windows)]
    check_plan_restorable(root, e, plan)?;
    let _ = (root, e, plan);
    Ok(())
}

/// Refuses `rel` when a folder above it is a link now.
pub(super) fn beneath_no_link(root: &Path, rel: &str) -> Result<(), String> {
    match crate::prune::walk(root, rel)?.1 {
        Some(i) if i + 1 < rel.split(std::path::is_separator).count() => {
            Err(format!("{rel}: passes through a symbolic link"))
        }
        _ => Ok(()),
    }
}

/// The target of the symbolic link at `path`, as bytes (Unix and Windows).
#[cfg(unix)]
#[must_use]
pub fn read_link_bytes(path: &Path) -> Option<Vec<u8>> {
    let target = fs::read_link(path).ok()?;
    Some(std::os::unix::ffi::OsStringExt::into_vec(
        target.into_os_string(),
    ))
}

#[cfg(not(any(unix, windows)))]
#[must_use]
pub fn read_link_bytes(_: &Path) -> Option<Vec<u8>> {
    None
}

/// Unlinks a file or symbolic link entry without following it.
pub(super) fn remove_entry(path: &Path, m: &fs::Metadata) -> Result<(), String> {
    #[cfg(windows)]
    if m.file_type().is_symlink() && fs::remove_dir(path).is_ok() {
        return Ok(());
    }
    let _ = m;
    fs::remove_file(path).map_err(io(path))
}

/// Removes `path` when its original state was absent and syncs `parent` if present.
pub(super) fn remove_absent(path: &Path, parent: &Path) -> Result<(), String> {
    if let Ok(m) = fs::symlink_metadata(path) {
        remove_entry(path, &m)?;
    }
    // The folder is gone when the check's folder was removed by hand.
    if parent.exists() {
        sync_dir(parent)?;
    }
    Ok(())
}

/// Restores `path` to symbolic link `target` if it does not already match.
pub(super) fn restore_link(
    root: &Path,
    e: &Entries,
    n: usize,
    path: &Path,
    target: &[u8],
) -> Result<(), String> {
    #[cfg(windows)]
    let already = same_link(path, e, n, target);
    #[cfg(not(windows))]
    let already = matches!(look(path), Node::Link(b) if b == target);
    if !already {
        let parent = path.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(parent).map_err(io(path))?;
        make_link(root, e, n, path, target)?;
    }
    Ok(())
}

/// Makes `path` a symbolic link to `target`, replacing what is there.
#[cfg(unix)]
pub(super) fn make_link(
    _root: &Path,
    _e: &Entries,
    _n: usize,
    path: &Path,
    target: &[u8],
) -> Result<(), String> {
    let to = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(target);
    let (tmp, ()) = temp::fresh(path, |t| std::os::unix::fs::symlink(to, t))?;
    let moved = rename(&tmp, path);
    if moved.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    moved?;
    sync_dir(path.parent().unwrap_or(Path::new(".")))
}

#[cfg(not(any(unix, windows)))]
pub(super) fn make_link(
    _root: &Path,
    _e: &Entries,
    _n: usize,
    path: &Path,
    _: &[u8],
) -> Result<(), String> {
    Err(format!(
        "{}: a symbolic link cannot be put back on this system",
        path.display()
    ))
}

/// What `path` holds, never following a symbolic link.
pub(super) fn look(path: &Path) -> Node {
    match fs::symlink_metadata(path) {
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Node::Absent
        }
        Ok(m) if m.file_type().is_symlink() => {
            read_link_bytes(path).map_or(Node::Other, Node::Link)
        }
        Ok(m) if m.is_file() => fs::read(path).map_or(Node::Other, Node::File),
        _ => Node::Other,
    }
}

/// For `rel` beneath the link `above`: `Ok(true)` when it is one the check
/// made and the journalled link is back (nothing is there to remove), an error
/// when the link is not one the check made, else `Ok(false)`.
pub(super) fn under_link(
    root: &Path,
    dir: &Path,
    e: &Entries,
    above: &str,
    orig: &Node,
    rel: &str,
) -> Result<bool, String> {
    let at = e.files.iter().position(|f| f == above);
    let back = at.is_some_and(
        |m| matches!(original(dir, e, m), Ok(o @ Node::Link(_)) if o == look(&root.join(above))),
    );
    if *orig == Node::Absent && back {
        return Ok(true);
    }
    if at.is_some_and(|m| e.created.contains(&m)) {
        return Ok(false);
    }
    Err(format!("{rel}: passes through a symbolic link"))
}

#[cfg(all(test, unix))]
#[cfg_attr(false, mutants::skip)]
pub(crate) fn test_symlink(
    target: impl AsRef<Path>,
    link: impl AsRef<Path>,
    _is_dir: bool,
) -> bool {
    std::os::unix::fs::symlink(target, link).expect("symlink");
    true
}

#[cfg(all(test, windows))]
#[cfg_attr(false, mutants::skip)]
pub(crate) fn test_symlink(target: impl AsRef<Path>, link: impl AsRef<Path>, is_dir: bool) -> bool {
    let made = if is_dir {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    };
    made.is_ok()
}
