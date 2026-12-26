// SPDX-License-Identifier: Apache-2.0

//! Windows-specific symbolic-link kind tracking, inference and swap helpers.

#[cfg(windows)]
use super::super::io;
#[cfg(windows)]
use super::{Entries, Node, look, remove_entry, step, sync_dir, temp};
#[cfg(windows)]
use serde_json::{Value, json};
#[cfg(windows)]
use std::collections::BTreeMap;
#[cfg(windows)]
use std::fs;
#[cfg(windows)]
use std::io::ErrorKind;
#[cfg(windows)]
use std::os::windows::fs::FileTypeExt;
use std::path::Path;

/// Whether `target` is absolute, rooted, UNC or drive-relative on Windows.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn is_non_local(target: &str) -> bool {
    let b = target.as_bytes();
    target.starts_with(['/', '\\']) || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
}

/// Resolves a relative Windows link `target` beneath `rel_parent`, returning
/// `None` if `target` is non-local or climbs above repository root.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn local_target_parts<'a>(
    rel_parent: &'a Path,
    target: &'a str,
) -> Option<Vec<&'a str>> {
    if is_non_local(target) {
        return None;
    }
    let mut parts: Vec<&str> = rel_parent
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    for seg in target
        .split(['/', '\\'])
        .filter(|s| !s.is_empty() && *s != ".")
    {
        if seg == ".." {
            parts.pop()?;
        } else {
            parts.push(seg);
        }
    }
    Some(parts)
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

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
pub(super) fn try_remove_dir_link(path: &Path, m: &fs::Metadata) -> bool {
    m.file_type().is_symlink() && fs::remove_dir(path).is_ok()
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
pub(in super::super) fn deleted_or_staged(e: &Entries, n: usize, path: &Path, orig: &Node) -> bool {
    e.deleted.contains(&n) || staged_orig(path, orig).is_some()
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
pub(in super::super) fn cleanup_tmp(tmp: &Path, path: &Path, existed: bool) {
    if !existed || fs::symlink_metadata(path).is_ok() {
        let _ = fs::remove_file(tmp);
    }
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
pub(in super::super) fn known_dir(e: &Entries, n: usize) -> Option<bool> {
    if e.orig_dir_links.contains(&n) {
        Some(true)
    } else if e.orig_file_links.contains(&n) {
        Some(false)
    } else {
        None
    }
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
pub(in super::super) fn same_link(path: &Path, e: &Entries, n: usize, target: &[u8]) -> bool {
    matches!(look(path), Node::Link(b) if b == target)
        && fs::symlink_metadata(path)
            .is_ok_and(|m| known_dir(e, n).is_none_or(|dir| m.file_type().is_symlink_dir() == dir))
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
pub(in super::super) fn write_orig_link_kinds(obj: &mut Value, kinds: &BTreeMap<usize, bool>) {
    let dirs: Vec<usize> = kinds.iter().filter(|(_, d)| **d).map(|(&k, _)| k).collect();
    let files: Vec<usize> = kinds
        .iter()
        .filter(|(_, d)| !**d)
        .map(|(&k, _)| k)
        .collect();
    if !dirs.is_empty() {
        obj["orig_dir_links"] = json!(dirs);
    }
    if !files.is_empty() {
        obj["orig_file_links"] = json!(files);
    }
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
fn ambiguous_link_err(path: &Path, target: &str) -> String {
    format!(
        "{}: cannot determine whether Windows symbolic link target `{target}` is a file or folder; restore refused",
        path.display()
    )
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
fn classify_leaf(m: &fs::Metadata, path: &Path, target: &str) -> Result<bool, String> {
    if m.file_type().is_symlink_dir() || m.is_dir() {
        Ok(true)
    } else if m.file_type().is_symlink_file() || m.is_file() {
        Ok(false)
    } else {
        Err(ambiguous_link_err(path, target))
    }
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
fn missing_target_dir(
    e: &Entries,
    parts: &[&str],
    idx: usize,
    path: &Path,
    target: &str,
) -> Result<bool, String> {
    if idx + 1 < parts.len() {
        let anc = parts[..=idx].join("/");
        if e.orig_links.iter().any(|&m| e.files[m] == anc) {
            return Err(ambiguous_link_err(path, target));
        }
    }
    Ok(false)
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
fn walk_local_target(
    root: &Path,
    e: &Entries,
    parts: &[&str],
    path: &Path,
    target: &str,
) -> Result<bool, String> {
    let mut cur = root.to_path_buf();
    for (idx, part) in parts.iter().enumerate() {
        cur.push(part);
        let is_last = idx + 1 == parts.len();
        match fs::symlink_metadata(&cur) {
            Err(err) if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                return missing_target_dir(e, parts, idx, path, target);
            }
            Err(_) => return Err(ambiguous_link_err(path, target)),
            Ok(m) if is_last => return classify_leaf(&m, path, target),
            Ok(m) if m.file_type().is_symlink() => return Err(ambiguous_link_err(path, target)),
            Ok(m) if !m.is_dir() => return Ok(false),
            Ok(_) => {}
        }
    }
    Ok(false)
}

/// Infers whether a local Windows symlink `target` names a directory when the
/// journal has no recorded kind, refusing non-local, root-escaping or
/// through-link targets whose kind cannot be established safely.
#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
fn infer_link_dir(
    root: &Path,
    e: &Entries,
    parent: &Path,
    target: &str,
    path: &Path,
) -> Result<bool, String> {
    let Ok(rel_parent) = parent.strip_prefix(root) else {
        return Err(ambiguous_link_err(path, target));
    };
    let Some(parts) = local_target_parts(rel_parent, target) else {
        return Err(ambiguous_link_err(path, target));
    };
    if target.ends_with(['/', '\\']) || parts.is_empty() {
        return Ok(true);
    }
    let joined = parts.join("/");
    if let Some(m) = e.files.iter().position(|f| f == &joined)
        && e.orig_links.contains(&m)
    {
        return known_dir(e, m).ok_or_else(|| ambiguous_link_err(path, target));
    }
    let prefix = format!("{joined}/");
    if e.files.iter().any(|f| f.starts_with(&prefix)) {
        return Ok(true);
    }
    walk_local_target(root, e, &parts, path, target)
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
fn resolve_link_dir(
    root: &Path,
    e: &Entries,
    n: usize,
    path: &Path,
    target: &[u8],
) -> Result<bool, String> {
    let to = std::str::from_utf8(target)
        .map_err(|_| format!("{}: symbolic link target is not UTF-8", path.display()))?;
    if let Some(dir) = known_dir(e, n) {
        return Ok(dir);
    }
    let parent = path.parent().unwrap_or(Path::new("."));
    infer_link_dir(root, e, parent, to, path)
}

/// Validates before mutating disk that every Windows link restore has a known
/// or unambiguously local file/directory kind.
#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
pub(in super::super) fn check_plan_restorable(
    root: &Path,
    e: &Entries,
    plan: &[(usize, std::path::PathBuf, Node)],
) -> Result<(), String> {
    for (n, path, orig) in plan {
        if let Node::Link(t) = orig
            && !same_link(path, e, *n, t)
            && staged_orig(path, orig).is_none()
        {
            resolve_link_dir(root, e, *n, path, t)?;
        }
    }
    Ok(())
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
pub(in super::super) fn make_link(
    root: &Path,
    e: &Entries,
    n: usize,
    path: &Path,
    target: &[u8],
) -> Result<(), String> {
    let is_dir = resolve_link_dir(root, e, n, path, target)?;
    let to = std::str::from_utf8(target)
        .map_err(|_| format!("{}: symbolic link target is not UTF-8", path.display()))?;
    let parent = path.parent().unwrap_or(Path::new("."));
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
pub(in super::super) fn rename_over_link(tmp: &Path, path: &Path) -> Result<(), String> {
    step()?;
    match fs::rename(tmp, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            if let Ok(m) = fs::symlink_metadata(path)
                && m.file_type().is_symlink()
            {
                remove_entry(path, &m)?;
                step()?;
                return fs::rename(tmp, path).map_err(io(path));
            }
            Err(io(path)(err))
        }
    }
}

/// Finds a temporary sibling holding `orig` left by an interrupted Windows
/// fallback rename after `path` was removed.
#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
pub(in super::super) fn staged_orig(path: &Path, orig: &Node) -> Option<std::path::PathBuf> {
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
pub(in super::super) fn finish_staged(path: &Path, orig: &Node) -> Result<bool, String> {
    if look(path) != Node::Absent {
        return Ok(false);
    }
    let Some(staged) = staged_orig(path, orig) else {
        return Ok(false);
    };
    step()?;
    fs::rename(&staged, path).map_err(io(path))?;
    sync_dir(path.parent().unwrap_or(Path::new(".")))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::{is_non_local, local_target_parts};
    use std::path::Path;

    #[test]
    fn windows_non_local_and_local_parts_guards() {
        for bad in ["/", "\\", "/sub", "\\sub", "C:", "C:sub", "\\\\srv\\share"] {
            assert!(is_non_local(bad), "{bad}");
            assert_eq!(local_target_parts(Path::new("a"), bad), None, "{bad}");
        }
        for ok in ["C", "1:sub", "ab", "sub", "sub/file"] {
            assert!(!is_non_local(ok), "{ok}");
        }
        assert_eq!(
            local_target_parts(Path::new("a"), "./../b//c\\d"),
            Some(vec!["b", "c", "d"])
        );
        assert_eq!(local_target_parts(Path::new(""), ".."), None);
        assert_eq!(local_target_parts(Path::new(""), "../sub"), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_local_dir_guards_and_trailing_slash_round_trip() {
        use super::{Entries, infer_link_dir, make_link, read_link_bytes};
        use std::fs;
        use std::os::windows::fs::FileTypeExt;

        let d = tempfile::tempdir().expect("temp dir");
        let root = d.path();
        fs::create_dir(root.join("sub")).expect("sub");
        fs::write(root.join("sub/ok.txt"), "ok").expect("ok");
        let e = Entries {
            files: vec!["sub/ok.txt".to_owned()],
            ..Entries::default()
        };
        let link = root.join("lnk");
        for bad in ["/", "\\", "/sub", "C:sub", "\\\\srv\\share", "..", "../sub"] {
            assert!(infer_link_dir(root, &e, root, bad, &link).is_err(), "{bad}");
        }
        assert_eq!(infer_link_dir(root, &e, root, "sub", &link), Ok(true));
        assert_eq!(infer_link_dir(root, &e, root, "sub/", &link), Ok(true));
        let probe = root.join("probe");
        if std::os::windows::fs::symlink_file("sub/ok.txt", &probe).is_err() {
            return;
        }
        let _ = fs::remove_file(&probe);
        make_link(root, &e, 0, &link, b"sub/").expect("make_link");
        assert_eq!(read_link_bytes(&link).as_deref(), Some(&b"sub/"[..]));
        assert!(
            fs::symlink_metadata(&link)
                .expect("meta")
                .file_type()
                .is_symlink_dir()
        );
        assert_eq!(fs::read_to_string(link.join("ok.txt")).expect("read"), "ok");

        // Direct target to a directory symlink is known; traversing through it is ambiguous.
        assert_eq!(
            infer_link_dir(root, &e, root, "lnk", &root.join("c")),
            Ok(true)
        );
        assert!(infer_link_dir(root, &e, root, "lnk/ok.txt", &root.join("c")).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_staged_swap_recovery() {
        use super::{Node, finish_staged, read_link_bytes, staged_orig};
        use std::fs;

        let d = tempfile::tempdir().expect("temp dir");
        let root = d.path();
        fs::create_dir(root.join("sub")).expect("sub");
        let link = root.join("lnk");
        if std::os::windows::fs::symlink_dir("sub\\", &link).is_err() {
            return;
        }
        let staged = root.join(".0.puritanical-prune.tmp");
        fs::rename(&link, &staged).expect("stage");
        let orig = Node::Link(b"sub/".to_vec());
        assert_eq!(staged_orig(&link, &orig), Some(staged));
        assert_eq!(finish_staged(&link, &orig), Ok(true));
        assert!(!root.join(".0.puritanical-prune.tmp").exists());
        assert_eq!(read_link_bytes(&link).as_deref(), Some(&b"sub/"[..]));
    }

    #[cfg(windows)]
    #[test]
    fn windows_undo_refuses_ambiguous_link_without_touching_sibling_files() {
        use crate::prune::journal::{Journal, undo};
        use std::fs;

        let d = tempfile::tempdir().expect("temp dir");
        let root = d.path();
        let outside = tempfile::tempdir().expect("outside");
        fs::write(root.join("a.txt"), "after").expect("a");
        let mut j = Journal::create(root).expect("journal");
        j.record("a.txt", Some((b"before", false)), Some((b"after", false)))
            .expect("a");
        let abs = outside.path().to_str().expect("utf8").as_bytes().to_vec();
        j.record("ext", Some((&abs, true)), None).expect("ext");
        let err = undo(root).expect_err("ambiguous absolute link refused");
        assert!(err.contains("restore refused"), "{err}");
        assert_eq!(fs::read_to_string(root.join("a.txt")).expect("a"), "after");
        assert!(root.join(".puritanical-prune").is_dir());
    }
}
