// SPDX-License-Identifier: Apache-2.0

//! Platform-specific symbolic-link helpers for stopped `prune` sessions.

#[cfg(windows)]
use super::super::git;
#[cfg(any(unix, windows))]
use super::super::git_bytes;
#[cfg(windows)]
use super::super::ignored::Entry as IgnoredEntry;
use super::super::ignored::Snapshot as IgnoredSnapshot;
use super::super::journal::Journal;
use super::Before;
#[cfg(windows)]
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::path::Path;

/// Opens a journal and records pre-run Unix file modes and Windows symlink kinds.
pub(super) fn open_journal(
    root: &Path,
    env: &HashMap<String, String>,
    tree: &str,
    ignored: &IgnoredSnapshot,
) -> Result<Journal, String> {
    #[cfg(windows)]
    let kinds = {
        let mut kinds = tracked_link_kinds(root, env, tree)?;
        add_ignored_link_kinds(root, &ignored.entries, &mut kinds);
        kinds
    };
    let _ = (env, tree);
    let mut journal = Journal::create(root)?;
    journal.set_tracked_modes(ignored.modes.clone());
    #[cfg(windows)]
    journal.set_tracked_link_kinds(kinds);
    Ok(journal)
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
fn record_link_kind(root: &Path, path: &str, kinds: &mut BTreeMap<String, bool>) {
    use std::os::windows::fs::FileTypeExt;
    let leaf = path.split(std::path::is_separator).count() - 1;
    if let Ok((full, Some(i))) = super::super::walk(root, path)
        && i == leaf
        && let Ok(m) = std::fs::symlink_metadata(&full)
    {
        if m.file_type().is_symlink_dir() {
            kinds.insert(path.to_owned(), true);
        } else if m.file_type().is_symlink_file() {
            kinds.insert(path.to_owned(), false);
        }
    }
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
fn add_ignored_link_kinds(
    root: &Path,
    ignored: &super::super::ignored::EntryMap,
    kinds: &mut BTreeMap<String, bool>,
) {
    for (path, entry) in ignored {
        if matches!(entry, IgnoredEntry::Saved(_, true)) {
            record_link_kind(root, path, kinds);
        }
    }
}

#[cfg(unix)]
#[allow(clippy::unnecessary_wraps)]
fn git_uses_symlinks(_root: &Path, _env: &HashMap<String, String>) -> Result<bool, String> {
    Ok(true)
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
fn git_uses_symlinks(root: &Path, env: &HashMap<String, String>) -> Result<bool, String> {
    git(
        root,
        env,
        &["config", "--default", "true", "--bool", "core.symlinks"],
    )
    .map(|v| v.trim() == "true")
}

/// Records whether each tracked `120000` entry currently on disk is a Windows
/// directory (`true`) or file (`false`) symlink, never following links.
#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
pub(super) fn tracked_link_kinds(
    root: &Path,
    env: &HashMap<String, String>,
    tree: &str,
) -> Result<BTreeMap<String, bool>, String> {
    let out = git_bytes(root, env, &["ls-tree", "-r", "-z", tree])?;
    let mut kinds = BTreeMap::new();
    for entry in out.split(|&b| b == 0).filter(|e| e.starts_with(b"120000 ")) {
        let Some(tab) = entry.iter().position(|&b| b == b'\t') else {
            continue;
        };
        if let Ok(path) = std::str::from_utf8(&entry[tab + 1..]) {
            record_link_kind(root, path, &mut kinds);
        }
    }
    Ok(kinds)
}

#[cfg(any(unix, windows))]
pub(super) fn orig_link(
    root: &Path,
    env: &HashMap<String, String>,
    tree: &str,
    path: &str,
) -> Result<Result<Before, String>, String> {
    let spec = format!("{tree}:{path}");
    let as_link = git_uses_symlinks(root, env)?;
    git_bytes(root, env, &["cat-file", "blob", &spec]).map(|b| Ok(Some((b, as_link))))
}

#[cfg(not(any(unix, windows)))]
#[cfg_attr(false, mutants::skip)]
pub(super) fn orig_link(
    _: &Path,
    _: &HashMap<String, String>,
    _: &str,
    path: &str,
) -> Result<Result<Before, String>, String> {
    Ok(Err(format!(
        "{path}: a symbolic link in Git, which prune does not journal"
    )))
}

#[cfg(not(any(unix, windows)))]
#[cfg_attr(false, mutants::skip)]
pub(super) fn unjournalled_leaf(path: &str, i: usize, len: usize) -> Option<String> {
    (i + 1 == len).then(|| {
        format!(
            "{path}: a symbolic link, which prune cannot journal on this system: remove it, then run `prune undo`"
        )
    })
}
