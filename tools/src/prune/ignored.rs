// SPDX-License-Identifier: Apache-2.0

//! Snapshot of Git-ignored files outside build folders, so `prune` detects and
//! journals edits, creations or deletions a check makes to ignored user files.

use super::{git_bytes, io, is_dot_git, journal};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Per-file snapshot byte cap (1 MiB) so large ignored artefacts cannot OOM prune.
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// Total snapshot byte cap (16 MiB) across all ignored files in a run.
const MAX_TOTAL_BYTES: u64 = 16 * 1024 * 1024;

/// One snapshotted ignored path: its bytes/link target, a size+mtime fingerprint
/// for oversized files, or an unreadable link on platforms without symlink support.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Entry {
    Saved(Vec<u8>, bool),
    TooLarge(u64, Option<SystemTime>),
    #[cfg(not(unix))]
    OpaqueLink,
}

/// Ignored folder names holding build or tool caches, not user files.
const BUILD_DIRS: &[&str] = &[
    journal::DIR,
    "target",
    "node_modules",
    "build",
    "dist",
    "__pycache__",
    ".cache",
    ".next",
    ".turbo",
    "out",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".venv",
    "venv",
];

fn is_build_dir_name(name: &str) -> bool {
    BUILD_DIRS.contains(&name)
}

fn custom_target_dir(root: &Path, env: &HashMap<String, String>) -> Option<PathBuf> {
    let raw = env.get("CARGO_TARGET_DIR").filter(|v| !v.is_empty())?;
    let p = Path::new(raw);
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        root.join(p)
    };
    let resolved = joined.canonicalize().unwrap_or(joined);
    resolved.starts_with(root).then_some(resolved)
}

pub(super) type EntryMap = BTreeMap<String, Entry>;

/// Snapshot of ignored non-build files, excluded cache folders and Unix modes.
#[derive(Default)]
pub(super) struct Snapshot {
    pub(super) entries: EntryMap,
    pub(super) skipped_dirs: BTreeSet<String>,
    pub(super) modes: BTreeMap<String, u32>,
}

struct Walker<'a> {
    root: &'a Path,
    extra_skip: Option<&'a Path>,
    prev_skipped: &'a BTreeSet<String>,
    file_cap: u64,
    total_cap: u64,
    total_bytes: u64,
    snap: Snapshot,
}

impl Walker<'_> {
    fn dir_excluded(&mut self, rel: &str, full: &Path) -> bool {
        let leaf = rel.rsplit('/').next().unwrap_or(rel);
        let excluded = is_build_dir_name(leaf)
            || self.prev_skipped.contains(rel)
            || fs::symlink_metadata(full.join("CACHEDIR.TAG")).is_ok_and(|m| m.is_file())
            || self.extra_skip.is_some_and(|s| full == s);
        if excluded {
            self.snap.skipped_dirs.insert(rel.to_owned());
        }
        excluded
    }

    fn ancestor_excluded(&mut self, rel: &str) -> bool {
        let mut full = self.root.to_path_buf();
        let mut prefix = String::new();
        let parts: Vec<&str> = rel.split('/').collect();
        for part in &parts[..parts.len().saturating_sub(1)] {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            full.push(part);
            let Ok(m) = fs::symlink_metadata(&full) else {
                return false;
            };
            if m.file_type().is_symlink() || !m.is_dir() {
                return false;
            }
            if self.dir_excluded(&prefix, &full) {
                return true;
            }
        }
        false
    }

    fn collect(&mut self, rel: &str) -> Result<(), String> {
        let full = self.root.join(rel);
        let Ok(m) = fs::symlink_metadata(&full) else {
            return Ok(());
        };
        if m.file_type().is_symlink() {
            self.record_link(rel, &full);
        } else if m.is_file() {
            self.collect_file(rel, &full, &m)?;
        } else if m.is_dir() && !self.dir_excluded(rel, &full) {
            self.collect_dir(rel, &full)?;
        }
        Ok(())
    }

    fn collect_file(&mut self, rel: &str, full: &Path, m: &fs::Metadata) -> Result<(), String> {
        let len = m.len();
        if len > self.file_cap || self.total_bytes.saturating_add(len) > self.total_cap {
            self.snap
                .entries
                .insert(rel.to_owned(), Entry::TooLarge(len, m.modified().ok()));
            return Ok(());
        }
        self.total_bytes += len;
        let bytes = fs::read(full).map_err(io(full))?;
        self.snap
            .entries
            .insert(rel.to_owned(), Entry::Saved(bytes, false));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            self.snap
                .modes
                .insert(rel.to_owned(), m.permissions().mode() & 0o7777);
        }
        Ok(())
    }

    #[cfg(unix)]
    fn record_link(&mut self, rel: &str, full: &Path) {
        if let Some(target) = journal::read_link_bytes(full) {
            self.snap
                .entries
                .insert(rel.to_owned(), Entry::Saved(target, true));
        }
    }

    #[cfg(not(unix))]
    #[cfg_attr(false, mutants::skip)]
    fn record_link(&mut self, rel: &str, full: &Path) {
        let entry = journal::read_link_bytes(full)
            .map_or(Entry::OpaqueLink, |target| Entry::Saved(target, true));
        self.snap.entries.insert(rel.to_owned(), entry);
    }

    fn collect_dir(&mut self, rel: &str, full: &Path) -> Result<(), String> {
        for entry in fs::read_dir(full).map_err(io(full))? {
            let entry = entry.map_err(io(full))?;
            if let Ok(name) = entry.file_name().into_string()
                && !is_dot_git(&name)
            {
                self.collect(&format!("{rel}/{name}"))?;
            }
        }
        Ok(())
    }
}

/// Every Git-ignored plain file or symbolic link in `root` outside build folders.
pub(super) fn snapshot(root: &Path, env: &HashMap<String, String>) -> Result<Snapshot, String> {
    snapshot_with(root, env, &BTreeSet::new())
}

/// Snapshots ignored files whilst keeping directories excluded in `prev_skipped`
/// excluded even if their cache marker was removed during a check.
pub(super) fn snapshot_with(
    root: &Path,
    env: &HashMap<String, String>,
    prev_skipped: &BTreeSet<String>,
) -> Result<Snapshot, String> {
    snapshot_with_caps(root, env, prev_skipped, MAX_FILE_BYTES, MAX_TOTAL_BYTES)
}

fn snapshot_with_caps(
    root: &Path,
    env: &HashMap<String, String>,
    prev_skipped: &BTreeSet<String>,
    file_cap: u64,
    total_cap: u64,
) -> Result<Snapshot, String> {
    let out = git_bytes(
        root,
        env,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=normal",
            "--ignored=matching",
        ],
    )?;
    let extra_skip = custom_target_dir(root, env);
    let mut walker = Walker {
        root,
        extra_skip: extra_skip.as_deref(),
        prev_skipped,
        file_cap,
        total_cap,
        total_bytes: 0,
        snap: Snapshot::default(),
    };
    for raw in out
        .split(|&b| b == 0)
        .filter(|e| e.starts_with(b"!! "))
        .filter_map(|e| std::str::from_utf8(&e[3..]).ok())
    {
        let rel = raw.trim_end_matches('/');
        if rel.split('/').any(is_dot_git) || walker.ancestor_excluded(rel) {
            continue;
        }
        walker.collect(rel)?;
    }
    Ok(walker.snap)
}

/// Ignored non-build paths whose contents, mode or presence changed between
/// `before` and `after`, excluding paths matched by `skip`.
pub(super) fn diff(
    before: &Snapshot,
    after: &Snapshot,
    skip: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut changed = Vec::new();
    for (path, orig) in &before.entries {
        if !skip(path)
            && (after.entries.get(path) != Some(orig)
                || after.modes.get(path) != before.modes.get(path))
        {
            changed.push(path.clone());
        }
    }
    for path in after.entries.keys() {
        if !skip(path) && !before.entries.contains_key(path) {
            changed.push(path.clone());
        }
    }
    changed
}

#[cfg(test)]
mod tests;
