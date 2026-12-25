// SPDX-License-Identifier: Apache-2.0

//! Symlink-free path walk beneath a canonical root (`openat` + `statat`), used
//! on macOS for hard-linked or unlinked files and on other Unix targets where
//! no descriptor-path call exists; kept in its own file to keep `mcp.rs` short.

use std::path::{Component, Path};

/// Whether `error` is a BSD-specific `O_NOFOLLOW` symlink errno (`EMLINK` on
/// FreeBSD/DragonFly BSD, `EFTYPE` on NetBSD).
#[cfg(any(target_os = "freebsd", target_os = "dragonfly"))]
// Skipped for `cargo-mutants` because the Linux runner never compiles FreeBSD/DragonFly.
#[cfg_attr(false, mutants::skip)]
fn is_bsd_symlink_errno(error: rustix::io::Errno) -> bool {
    error == rustix::io::Errno::MLINK
}

#[cfg(target_os = "netbsd")]
// Skipped for `cargo-mutants` because the Linux runner never compiles NetBSD.
#[cfg_attr(false, mutants::skip)]
fn is_bsd_symlink_errno(error: rustix::io::Errno) -> bool {
    error == rustix::io::Errno::FTYPE
}

#[cfg(not(any(target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd")))]
fn is_bsd_symlink_errno(_: rustix::io::Errno) -> bool {
    false
}

/// Whether `error` indicates a missing path, non-directory intermediate or
/// symbolic link refused by `O_NOFOLLOW` across Unix systems.
fn is_missing_or_link(error: rustix::io::Errno) -> bool {
    use rustix::io::Errno;
    matches!(error, Errno::NOENT | Errno::NOTDIR | Errno::LOOP) || is_bsd_symlink_errno(error)
}

/// Maps a missing, non-directory or symlink lookup error to `Ok(None)`,
/// keeping unexpected OS errors (`ENAMETOOLONG`, `EACCES`, ...) as `Err`.
fn map_lookup<T>(result: rustix::io::Result<T>) -> std::io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if is_missing_or_link(error) => Ok(None),
        Err(error) => Err(std::io::Error::from(error)),
    }
}

/// Walks `path` beneath `root` without following any symbolic link, returning
/// `true` if and only if `path` lies inside `root` and names the same file
/// `(dev, ino)` as `opened`. Used on macOS for hard-linked and unlinked files
/// (where `F_GETPATH` reads XNU's vnode name cache) and on other Unix systems
/// where no descriptor-path call exists.
pub(super) fn path_names_open_file(
    root: &Path,
    path: &Path,
    opened: &std::fs::Metadata,
) -> std::io::Result<bool> {
    use rustix::fs::{AtFlags, CWD, FileType, Mode, OFlags, openat, statat};
    use std::os::unix::fs::MetadataExt;

    let Ok(rel) = path.strip_prefix(root) else {
        return Ok(false);
    };
    let mut parts = Vec::new();
    for component in rel.components() {
        match component {
            Component::Normal(segment) => parts.push(segment),
            Component::CurDir => {}
            _ => return Ok(false),
        }
    }
    let Some((file, dirs)) = parts.split_last() else {
        return Ok(false);
    };
    let dir_flags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::CLOEXEC)
        .union(OFlags::NOFOLLOW);
    let mut dir = openat(CWD, root, dir_flags, Mode::empty()).map_err(std::io::Error::from)?;
    for segment in dirs {
        let Some(next) = map_lookup(openat(&dir, *segment, dir_flags, Mode::empty()))? else {
            return Ok(false);
        };
        dir = next;
    }
    let Some(stat) = map_lookup(statat(&dir, *file, AtFlags::SYMLINK_NOFOLLOW))? else {
        return Ok(false);
    };
    #[allow(
        clippy::unnecessary_cast,
        reason = "st_dev and st_ino integer widths vary across Unix targets"
    )]
    let identity = (stat.st_dev as u64, stat.st_ino as u64);
    Ok(FileType::from_raw_mode(stat.st_mode) != FileType::Symlink
        && identity == (opened.dev(), opened.ino()))
}
