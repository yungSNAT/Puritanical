// SPDX-License-Identifier: Apache-2.0

//! Platform-specific symbolic-link helpers for stopped `prune` sessions.

#[cfg(windows)]
use super::super::git;
#[cfg(any(unix, windows))]
use super::super::git_bytes;
use super::Before;
use std::collections::HashMap;
use std::path::Path;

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
