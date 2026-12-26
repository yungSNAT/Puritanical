// SPDX-License-Identifier: Apache-2.0

//! The journal's view of a path: its bytes or a symbolic link's target, read
//! and put back without ever following a link.

#[cfg(unix)]
use super::rename;
use super::{Entries, original};
#[cfg(windows)]
use super::{remove_entry, step};
#[cfg(any(unix, windows))]
use super::{sync_dir, temp};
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

/// The target of the symbolic link at `path`, as bytes (Unix and Windows).
#[cfg(unix)]
#[must_use]
pub fn read_link_bytes(path: &Path) -> Option<Vec<u8>> {
    let target = fs::read_link(path).ok()?;
    Some(std::os::unix::ffi::OsStringExt::into_vec(
        target.into_os_string(),
    ))
}

/// Whether `target` is absolute, rooted, UNC or drive-relative on Windows.
#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
fn is_non_local(target: &str) -> bool {
    let p = Path::new(target);
    p.is_absolute()
        || p.has_root()
        || target.starts_with(['/', '\\'])
        || matches!(p.components().next(), Some(std::path::Component::Prefix(_)))
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
#[must_use]
pub fn read_link_bytes(path: &Path) -> Option<Vec<u8>> {
    let target = fs::read_link(path).ok()?;
    let text = target.to_str()?;
    // Normalise relative Windows `\` targets to `/` so they match Git's 120000
    // blobs and stay consistent across `undo` retries.
    if is_non_local(text) {
        Some(text.as_bytes().to_vec())
    } else {
        Some(text.replace('\\', "/").into_bytes())
    }
}

#[cfg(not(any(unix, windows)))]
#[must_use]
pub fn read_link_bytes(_: &Path) -> Option<Vec<u8>> {
    None
}

/// Makes `path` a symbolic link to `target`, replacing what is there.
#[cfg(unix)]
pub(super) fn make_link(
    _root: &Path,
    _planned: &[String],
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

/// Whether `target` names a plain directory beneath `root` (now on disk or
/// being created by a planned restore) without following links, escaping
/// `root` or touching absolute, rooted, UNC or drive-relative paths.
#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
fn is_plain_local_dir(root: &Path, planned: &[String], parent: &Path, target: &str) -> bool {
    if is_non_local(target) {
        return false;
    }
    let Ok(rel_parent) = parent.strip_prefix(root) else {
        return false;
    };
    let mut parts: Vec<&str> = rel_parent
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    for seg in target
        .split(['/', '\\'])
        .filter(|s| !s.is_empty() && *s != ".")
    {
        if seg == ".." {
            if parts.pop().is_none() {
                return false;
            }
        } else {
            parts.push(seg);
        }
    }
    if target.ends_with(['/', '\\']) {
        return true;
    }
    if !parts.is_empty() {
        let prefix = format!("{}/", parts.join("/"));
        if planned.iter().any(|f| f.starts_with(&prefix)) {
            return true;
        }
    }
    let mut cur = root.to_path_buf();
    let mut walked = false;
    for part in &parts {
        cur.push(part);
        walked = true;
        let Ok(m) = fs::symlink_metadata(&cur) else {
            return false;
        };
        if m.file_type().is_symlink() || !m.is_dir() {
            return false;
        }
    }
    walked
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
pub(super) fn make_link(
    root: &Path,
    planned: &[String],
    path: &Path,
    target: &[u8],
) -> Result<(), String> {
    let to = std::str::from_utf8(target)
        .map_err(|_| format!("{}: symbolic link target is not UTF-8", path.display()))?;
    let parent = path.parent().unwrap_or(Path::new("."));
    let is_dir = is_plain_local_dir(root, planned, parent, to);
    // `CreateSymbolicLinkW` requires `\` in relative targets and preserves
    // trailing `\` on directory symlinks so `read_link_bytes` round-trips.
    let win_to = if is_non_local(to) {
        to.to_owned()
    } else {
        to.replace('/', "\\")
    };
    let create = |t: &Path| {
        if is_dir {
            std::os::windows::fs::symlink_dir(&win_to, t)
        } else {
            std::os::windows::fs::symlink_file(&win_to, t)
        }
    };
    let existed = fs::symlink_metadata(path).is_ok();
    let (tmp, ()) = temp::fresh(path, create)?;
    let moved = rename_over_link(&tmp, path);
    if moved.is_err()
        && (!existed || fs::symlink_metadata(path).is_ok())
        && let Ok(m) = fs::symlink_metadata(&tmp)
    {
        let _ = remove_entry(&tmp, &m);
    }
    moved?;
    sync_dir(parent)
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
pub(super) fn rename_over_link(tmp: &Path, path: &Path) -> Result<(), String> {
    step()?;
    match fs::rename(tmp, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            if let Ok(m) = fs::symlink_metadata(path)
                && m.file_type().is_symlink()
            {
                remove_entry(path, &m)?;
                step()?;
                return fs::rename(tmp, path).map_err(super::super::io(path));
            }
            Err(super::super::io(path)(err))
        }
    }
}

/// Finds a temporary sibling holding `orig` left by an interrupted Windows
/// fallback rename after `path` was removed.
#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
pub(super) fn staged_orig(path: &Path, orig: &Node) -> Option<std::path::PathBuf> {
    if *orig == Node::Absent {
        return None;
    }
    (0..temp::TRIES).find_map(|k| {
        let cand = temp::candidate(path, k);
        (!cand.as_os_str().eq_ignore_ascii_case(path.as_os_str()) && look(&cand) == *orig)
            .then_some(cand)
    })
}

/// Completes a Windows swap interrupted between symlink removal and rename.
#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
pub(super) fn finish_staged(path: &Path, orig: &Node) -> Result<bool, String> {
    if look(path) != Node::Absent {
        return Ok(false);
    }
    let Some(staged) = staged_orig(path, orig) else {
        return Ok(false);
    };
    step()?;
    fs::rename(&staged, path).map_err(super::super::io(path))?;
    sync_dir(path.parent().unwrap_or(Path::new(".")))?;
    Ok(true)
}

#[cfg(not(any(unix, windows)))]
pub(super) fn make_link(
    _root: &Path,
    _planned: &[String],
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

#[cfg(all(test, windows))]
mod tests {
    use super::{Node, finish_staged, is_plain_local_dir, make_link, read_link_bytes, staged_orig};
    use std::fs;

    #[test]
    fn windows_local_dir_guards_and_trailing_slash_round_trip() {
        let d = tempfile::tempdir().expect("temp dir");
        let root = d.path();
        fs::create_dir(root.join("sub")).expect("sub");
        fs::write(root.join("sub/ok.txt"), "ok").expect("ok");
        let planned = vec!["sub/ok.txt".to_owned()];
        for bad in [
            "/",
            "\\",
            "/sub",
            "\\sub",
            "C:sub",
            "\\\\srv\\share",
            "..",
            "../",
            "../sub",
        ] {
            assert!(!is_plain_local_dir(root, &planned, root, bad), "{bad}");
        }
        assert!(is_plain_local_dir(root, &planned, root, "sub"));
        assert!(is_plain_local_dir(root, &planned, root, "sub/"));
        let probe = root.join("probe");
        if std::os::windows::fs::symlink_file("sub/ok.txt", &probe).is_err() {
            return;
        }
        let _ = fs::remove_file(&probe);
        let link = root.join("lnk");
        make_link(root, &planned, &link, b"sub/").expect("make_link");
        assert_eq!(read_link_bytes(&link).as_deref(), Some(&b"sub/"[..]));
        assert_eq!(fs::read_to_string(link.join("ok.txt")).expect("read"), "ok");

        // Recovering a swap interrupted after removing the destination link.
        let staged = root.join(".0.puritanical-prune.tmp");
        fs::rename(&link, &staged).expect("stage");
        let orig = Node::Link(b"sub/".to_vec());
        assert_eq!(staged_orig(&link, &orig), Some(staged.clone()));
        assert_eq!(finish_staged(&link, &orig), Ok(true));
        assert!(!staged.exists());
        assert_eq!(read_link_bytes(&link).as_deref(), Some(&b"sub/"[..]));
    }
}
