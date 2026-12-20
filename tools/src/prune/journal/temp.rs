// SPDX-License-Identifier: Apache-2.0

//! The temporary sibling an atomic replace writes first. Its name is short
//! and does not grow with the file's, so a name near the file system's limit
//! still has room beside it, and it is made with create-new semantics, so a
//! leftover from a crashed run is never overwritten or followed.

use super::{io, remove_entry};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Every temporary name ends so; older versions named theirs `.<file>` + `SUFFIX`.
const SUFFIX: &str = ".puritanical-prune.tmp";

/// How many names are tried before giving up.
const TRIES: usize = 100;

/// Makes a new sibling of `path` with `make`, which must fail with
/// `AlreadyExists` when the name is taken; returns its path and what `make` gave.
pub(super) fn fresh<T>(
    path: &Path,
    make: impl Fn(&Path) -> std::io::Result<T>,
) -> Result<(PathBuf, T), String> {
    for k in 0..TRIES {
        let tmp = path.with_file_name(format!(".{k}{SUFFIX}"));
        match make(&tmp) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            made => return made.map_err(io(&tmp)).map(|t| (tmp, t)),
        }
    }
    Err(format!(
        "{}: no free temporary name beside it; remove the `*{SUFFIX}` files there",
        path.display()
    ))
}

/// Removes the temporary siblings a crashed run left beside `path`,
/// unlinking each without following it. Folders are left alone.
pub(super) fn clear_beside(path: &Path) {
    let Some(entries) = path.parent().and_then(|p| fs::read_dir(p).ok()) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let ours = name
            .to_str()
            .is_some_and(|n| n.starts_with('.') && n.ends_with(SUFFIX));
        match fs::symlink_metadata(entry.path()) {
            Ok(m) if ours && !m.is_dir() => {
                let _ = remove_entry(&entry.path(), &m);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
