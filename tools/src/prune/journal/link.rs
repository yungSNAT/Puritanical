// SPDX-License-Identifier: Apache-2.0

//! The journal's view of a path: its bytes or a symbolic link's target, read
//! and put back without ever following a link.

use super::{Entries, original};
#[cfg(unix)]
use super::{io, remove_entry, sync_dir, temp_of};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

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

/// Refuses `rel` when a folder above it is a link now.
pub(super) fn beneath_no_link(root: &Path, rel: &str) -> Result<(), String> {
    match crate::prune::walk(root, rel)?.1 {
        Some(i) if i + 1 < rel.split(std::path::is_separator).count() => {
            Err(format!("{rel}: passes through a symbolic link"))
        }
        _ => Ok(()),
    }
}

/// The target of the symbolic link at `path`, as bytes (Unix only).
#[cfg(unix)]
#[must_use]
pub fn read_link_bytes(path: &Path) -> Option<Vec<u8>> {
    let target = fs::read_link(path).ok()?;
    Some(std::os::unix::ffi::OsStringExt::into_vec(
        target.into_os_string(),
    ))
}

#[cfg(not(unix))]
#[must_use]
pub fn read_link_bytes(_: &Path) -> Option<Vec<u8>> {
    None
}

/// Makes `path` a symbolic link to `target`, replacing what is there.
#[cfg(unix)]
pub(super) fn make_link(path: &Path, target: &[u8]) -> Result<(), String> {
    let tmp = temp_of(path);
    if let Ok(m) = fs::symlink_metadata(&tmp) {
        remove_entry(&tmp, &m)?;
    }
    let to = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(target);
    std::os::unix::fs::symlink(to, &tmp).map_err(io(&tmp))?;
    fs::rename(&tmp, path).map_err(io(path))?;
    sync_dir(path.parent().unwrap_or(Path::new(".")))
}

#[cfg(not(unix))]
pub(super) fn make_link(path: &Path, _: &[u8]) -> Result<(), String> {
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
