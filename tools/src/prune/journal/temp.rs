// SPDX-License-Identifier: Apache-2.0

//! The temporary sibling an atomic replace writes first. Its name is short
//! and does not grow with the file's, so a name near the file system's limit
//! still has room beside it, and it is made with create-new semantics, so a
//! leftover from a crashed run is never overwritten or followed.

use super::io;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Every temporary name ends so; older versions named theirs `.<file>` + `SUFFIX`.
const SUFFIX: &str = ".puritanical-prune.tmp";

/// How many names are tried before giving up.
pub(super) const TRIES: usize = 100;

/// Candidate `k` beside `path`.
pub(super) fn candidate(path: &Path, k: usize) -> PathBuf {
    path.with_file_name(format!(".{k}{SUFFIX}"))
}

/// Makes a new sibling of `path` with `make`, which must fail with
/// `AlreadyExists` when the name is taken; returns its path and what `make` gave.
pub(super) fn fresh<T>(
    path: &Path,
    make: impl Fn(&Path) -> std::io::Result<T>,
) -> Result<(PathBuf, T), String> {
    for k in 0..TRIES {
        let tmp = candidate(path, k);
        // Undo can restore a missing file whose own name looks temporary.
        if tmp.as_os_str().eq_ignore_ascii_case(path.as_os_str()) {
            continue;
        }
        match make(&tmp) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            got => return got.map_err(io(&tmp)).map(|t| (tmp, t)),
        }
    }
    Err(format!(
        "{}: no free temporary name beside it after {TRIES} attempts",
        path.display()
    ))
}

#[cfg(test)]
mod tests;
