// SPDX-License-Identifier: Apache-2.0

//! Recording files changed by a check when a `prune` run stops early.

use super::super::ignored::{self, Entry as IgnoredEntry, Snapshot as IgnoredSnapshot};
use super::super::journal::Journal;
use super::super::{git, git_bytes, walk};
use super::{Before, left_at, links};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// A path changed by a check and whether it was one of prune's cut files.
pub(super) type ChangedItem = (String, bool);

/// Repository context and snapshots needed to record a stopped check's changes.
pub(super) struct StopCtx<'a> {
    pub(super) root: &'a Path,
    pub(super) env: &'a HashMap<String, String>,
    pub(super) tree: &'a str,
    pub(super) orig: &'a BTreeMap<String, String>,
    pub(super) disk: &'a BTreeMap<String, String>,
    pub(super) ignored: &'a BTreeMap<String, IgnoredEntry>,
}

/// Appends any changed ignored paths into `changed`, returning a snapshot error
/// instead of aborting before tracked changes and journal state are processed.
pub(super) fn merge_ignored_changes(
    root: &Path,
    env: &HashMap<String, String>,
    before: &IgnoredSnapshot,
    changed: &mut Vec<ChangedItem>,
    skip: impl Fn(&str) -> bool,
) -> Option<String> {
    match ignored::snapshot_with(root, env, &before.skipped_dirs) {
        Ok(after) => {
            for path in ignored::diff(before, &after, skip) {
                if !changed.iter().any(|(c, _)| c == &path) {
                    changed.push((path, false));
                }
            }
            None
        }
        Err(e) => Some(e),
    }
}

pub(super) fn with_ignored_err(msg: String, err: Option<String>) -> String {
    match err {
        None => msg,
        Some(e) => format!("{msg}; checking ignored files failed: {e}"),
    }
}

/// The state of `path` before the run, as bytes and whether they are a
/// symbolic link's target: prune's copy when `ours`, else an ignored snapshot,
/// else Git's checkout from `tree` (the index can hold the check's own
/// staging), or none if that tree lacks it.
fn orig_before(
    ctx: &StopCtx<'_>,
    path: &str,
    ours: bool,
) -> Result<Result<Before, String>, String> {
    if ours {
        return Ok(Ok(Some((ctx.orig[path].clone().into_bytes(), false))));
    }
    match ctx.ignored.get(path) {
        Some(IgnoredEntry::Saved(bytes, link)) => return Ok(Ok(Some((bytes.clone(), *link)))),
        Some(IgnoredEntry::TooLarge(..)) => {
            return Ok(Err(format!(
                "{path}: ignored file exceeds snapshot size limit; not journalled"
            )));
        }
        #[cfg(not(unix))]
        Some(IgnoredEntry::OpaqueLink) => {
            return Ok(Err(format!(
                "{path}: a symbolic link, which prune cannot journal on this system"
            )));
        }
        None => {}
    }
    let args = ["--literal-pathspecs", "ls-tree", "-z", ctx.tree, "--", path];
    let entries = git(ctx.root, ctx.env, &args)?;
    let mode = entries
        .split('\0')
        .find(|e| e.split_once('\t').is_some_and(|(_, p)| p == path))
        .and_then(|e| e.split(' ').next());
    match mode {
        Some("100644" | "100755") => {
            let spec = format!("{}:{path}", ctx.tree);
            git_bytes(ctx.root, ctx.env, &["cat-file", "--filters", &spec])
                .map(|b| Ok(Some((b, false))))
        }
        // A link's blob is its target; on Windows Git checks out 120000 as a
        // plain file unless `core.symlinks` is true.
        Some("120000") => links::orig_link(ctx.root, ctx.env, ctx.tree, path),
        Some("160000") => Ok(Err(format!(
            "{path}: a submodule in Git, which prune does not journal"
        ))),
        // Absent, or a folder the check replaced with a file.
        _ => Ok(Ok(None)),
    }
}

/// Refuses non-regular, non-directory special files (FIFOs, sockets, devices)
/// without opening them so a planted FIFO cannot block stop-time journalling.
fn special_entry(full: &Path, path: &str, link: Option<usize>) -> Option<String> {
    if link.is_some() {
        return None;
    }
    match std::fs::symlink_metadata(full) {
        Ok(m) if !m.is_file() && !m.is_dir() => Some(format!(
            "{path}: a special file where a file or link was: remove it, then run `prune undo`"
        )),
        _ => None,
    }
}

/// The warning for a link prune did not journal: above `path`, where `git
/// status` did not list it, or on unsupported systems at `path` itself, so
/// `undo` will refuse it, or where the check left a folder at `path`: `link`
/// is the index of `path`'s first link part.
fn unjournalled(
    full: &Path,
    path: &str,
    link: Option<usize>,
    changed: &[ChangedItem],
) -> Option<String> {
    if link.is_none() && full.is_dir() {
        return Some(format!(
            "{path}: a folder where a file or link was: remove it, then run `prune undo`"
        ));
    }
    let parts: Vec<&str> = path.split(std::path::is_separator).collect();
    let i = link?;
    #[cfg(not(any(unix, windows)))]
    if let Some(msg) = links::unjournalled_leaf(path, i, parts.len()) {
        return Some(msg);
    }
    let above = parts[..=i].join("/");
    let listed = changed.iter().any(|(p, _)| *p == above);
    (!listed).then(|| format!("{path}: passes through a symbolic link"))
}

/// Notes that recording `path` failed, so the stop message names it.
fn note(errs: &mut Vec<String>, path: &str, recorded: Result<(), String>) {
    errs.extend(recorded.err().map(|e| format!("{path}: {e}")));
}

/// Records in `journal`, for each file the check changed, its bytes before
/// the run and what the check left, repairing a damaged journal first.
pub(super) fn record_stopped_with(
    ctx: &StopCtx<'_>,
    journal: &mut Journal,
    lost: bool,
    changed: &[ChangedItem],
) -> Result<(), String> {
    if lost && let Err(e) = journal.repair(ctx.orig, ctx.disk) {
        let all: Vec<&str> = changed.iter().map(|(p, _)| p.as_str()).collect();
        return Err(format!("{e}; not recorded: {}", all.join(", ")));
    }
    let mut errs = Vec::new();
    for (path, ours) in changed {
        let orig = match orig_before(ctx, path, *ours) {
            Ok(Ok(orig)) => orig,
            Ok(Err(e)) => {
                errs.push(e);
                continue;
            }
            Err(e) => {
                errs.push(format!("{path}: {e}"));
                continue;
            }
        };
        let before = orig.as_ref().map(|(b, link)| (b.as_slice(), *link));
        match walk(ctx.root, path) {
            Ok((full, link)) => {
                if let Some(msg) = special_entry(&full, path, link) {
                    if before.is_some() {
                        note(&mut errs, path, journal.record(path, before, None));
                    }
                    errs.push(msg);
                } else {
                    let now = left_at(&full, path, link);
                    let after = now.as_ref().map(|(b, link)| (b.as_slice(), *link));
                    note(&mut errs, path, journal.record(path, before, after));
                    errs.extend(unjournalled(&full, path, link, changed));
                }
            }
            Err(e) => {
                if before.is_some() {
                    note(&mut errs, path, journal.record(path, before, None));
                }
                errs.push(e);
            }
        }
    }
    errs.is_empty().then_some(()).ok_or_else(|| errs.join("; "))
}

pub(super) fn with_record_err(msg: String, rec: Result<(), String>) -> String {
    match rec {
        Ok(()) => msg,
        Err(e) => format!("{msg}; recording them failed: {e}"),
    }
}
