// SPDX-License-Identifier: Apache-2.0

//! One `--apply` run: the baseline check, the bisecting search over the
//! cuts, and putting files back when the run stops.

use super::check::{self, Counts};
use super::edit::{self, Range};
use super::journal::{self, Journal};
use super::{ChangedPaths, Cut, Opts, changed_names, git, git_bytes, io, safe_path, status, walk};
use crate::Out;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::Duration;

/// The check, the baseline it must hold to, and the files being cut.
struct Session<'a> {
    root: &'a Path,
    env: &'a HashMap<String, String>,
    check: &'a [String],
    cuts: &'a [Cut],
    journal: Journal,
    base: Counts,
    limit: Duration,
    orig: BTreeMap<String, String>,
    disk: BTreeMap<String, String>,
    runs: usize,
    /// Files the check changed, recorded in the journal for `undo`.
    stopped: Vec<String>,
    /// Whether any non-UTF-8 path was seen when stopping, which `undo` cannot restore.
    has_non_utf8: bool,
    /// `HEAD`'s tree when the run began, which the clean tree matched.
    tree: String,
    /// Whether the finder's all-features builds passed.
    all_features: bool,
}

impl Session<'_> {
    /// Writes each file as its original minus the `active` cuts. False, with
    /// nothing written, when a result would not parse.
    fn set(&mut self, active: &[usize]) -> Result<bool, String> {
        let mut want = BTreeMap::new();
        for (path, text) in &self.orig {
            let ranges: Vec<Range> = active
                .iter()
                .filter(|&&i| self.cuts[i].path == *path)
                .flat_map(|&i| self.cuts[i].ranges.iter().copied())
                .collect();
            want.insert(path.clone(), edit::apply(text, &ranges));
        }
        // Only changed files are parsed, and the parser's span table is freed
        // after, so memory does not grow with every trial.
        let parses = want
            .iter()
            .filter(|(p, t)| self.disk[*p] != **t)
            .all(|(_, t)| syn::parse_file(t).is_ok());
        proc_macro2::extra::invalidate_current_thread_spans();
        if !parses {
            return Ok(false);
        }
        for (path, text) in want {
            if self.disk[&path] != text {
                // Noted before the error is passed on: the file may be replaced
                // already, and `abandon` must put it back.
                let wrote = self.journal.write(&path, text.as_bytes());
                self.disk.insert(path, text);
                wrote?;
            }
        }
        Ok(true)
    }

    /// Whether the check passes with the `active` cuts.
    fn pass(&mut self, active: &[usize]) -> Result<bool, String> {
        if !self.set(active)? {
            return Ok(false);
        }
        self.runs += 1;
        let log = self.journal.log("check.log");
        let run = check::run(self.root, self.check, self.env, &log, self.limit);
        self.untouched("the check")?;
        let run = run?;
        if run.timed_out {
            // A trial that must recompile can pass the limit: that says
            // nothing against the cut, so the run stops rather than keep it.
            return Err(format!(
                "a trial check ran past {} s (3 times the baseline run plus 60 s) and was killed, which is no evidence against the cut, so the run stopped; run again with the build cache warm",
                self.limit.as_secs()
            ));
        }
        Ok(run.ok && check::holds(&self.base, &run.counts))
    }

    /// Whether the finder's builds still pass with the `active` cuts.
    fn builds(&mut self, active: &[usize]) -> Result<bool, String> {
        let built = self
            .set(active)?
            .then(|| super::rust::compiles(self.root, self.env, self.all_features));
        // Looks before it propagates a failed build, as `pass` does.
        self.untouched("a build prune reran")?;
        Ok(built.transpose()?.unwrap_or(false))
    }

    /// Searches the cuts the check allows; when those break one of the
    /// finder's builds (a cut whose only users are dead code the check never
    /// compiles), searches them again with the builds required as well.
    /// Returns the kept cuts, those the check rejected and those rejected after.
    fn try_cuts(&mut self) -> Result<[Vec<usize>; 3], String> {
        let (kept, rejected) = search(self.cuts.len(), &mut |a| self.pass(a))?;
        if kept.is_empty() || self.builds(&kept)? {
            return Ok([kept, rejected, Vec::new()]);
        }
        let at = |v: &[usize]| -> Vec<usize> { v.iter().map(|&i| kept[i]).collect() };
        let (again, broke) = search(kept.len(), &mut |a| {
            let a = at(a);
            Ok(self.builds(&a)? && self.pass(&a)?)
        })?;
        Ok([at(&again), rejected, at(&broke)])
    }

    /// Stops the run when `who` (the check or a build) changed a file (one
    /// prune did not write, or one prune wrote whose bytes now differ) or
    /// removed or overwrote part of the journal.
    fn untouched(&mut self, who: &str) -> Result<(), String> {
        // `true`: a file prune wrote. The journal's own files are judged by `intact`.
        let inside = format!("{}/", journal::DIR);
        let ChangedPaths { files, non_utf8 } = status(self.root, self.env)?;
        let mut changed: Vec<(String, bool)> = files
            .into_iter()
            .filter(|p| !self.disk.contains_key(p) && !p.starts_with(&inside))
            .map(|p| (p, false))
            .collect();
        for (path, text) in &self.disk {
            let same = safe_path(self.root, path)
                .ok()
                .and_then(|p| std::fs::read(p).ok())
                .as_deref()
                == Some(text.as_bytes());
            if !same {
                changed.push((path.clone(), true));
            }
        }
        let lost = !self.journal.intact()
            || self
                .orig
                .iter()
                .any(|(p, t)| !self.journal.keeps(p, t.as_bytes(), self.disk[p].as_bytes()));
        let names = changed_names(&changed, &non_utf8, lost);
        if names.is_empty() {
            return Ok(());
        }
        self.has_non_utf8 |= !non_utf8.is_empty();
        let why = format!("{who} changed files itself, so the run stopped: {names}");
        Err(with_record_err(why, self.stop(lost, &changed)))
    }

    /// Records in the journal, for each file the check changed, what the
    /// check left and the file's bytes before the run, so `undo` restores
    /// it. A journal the check damaged is rebuilt from memory first.
    fn stop(&mut self, lost: bool, changed: &[(String, bool)]) -> Result<(), String> {
        // Listed first, so a failure below never lets the journal go.
        self.stopped.extend(changed.iter().map(|(p, _)| p.clone()));
        record_stopped(
            (self.root, self.env, &self.tree),
            &mut self.journal,
            (&self.orig, &self.disk),
            lost,
            changed,
        )
    }

    /// After a failed run: puts back every file that still holds what prune
    /// wrote, and removes the journal when nothing else is left in it.
    fn abandon(&mut self) -> String {
        let back: Vec<(String, String)> = self
            .orig
            .iter()
            .filter(|(p, t)| !self.stopped.contains(p) && self.disk[*p] != **t)
            .map(|(p, t)| (p.clone(), t.clone()))
            .collect();
        let done = back
            .iter()
            .try_for_each(|(p, t)| self.journal.write(p, t.as_bytes()))
            .and_then(|()| {
                if self.stopped.is_empty() {
                    self.journal.discard()
                } else {
                    Ok(())
                }
            });
        match done {
            Err(e) => format!("; putting the files back failed: {e}; run `prune undo`"),
            Ok(()) if self.stopped.is_empty() => "; prune's edits were undone".into(),
            Ok(()) => {
                let files = if self.has_non_utf8 {
                    "the recorded files"
                } else {
                    "the other changed files"
                };
                format!("; prune undid its own edits; `prune undo` puts back {files}")
            }
        }
    }
}

/// Tries `batch` on top of `kept`; on failure splits it in halves until each
/// failing cut stands alone.
fn bisect(
    batch: &[usize],
    kept: &mut Vec<usize>,
    rejected: &mut Vec<usize>,
    pass: &mut dyn FnMut(&[usize]) -> Result<bool, String>,
) -> Result<(), String> {
    let trial: Vec<usize> = kept.iter().chain(batch).copied().collect();
    if pass(&trial)? {
        kept.extend_from_slice(batch);
        return Ok(());
    }
    if let [one] = batch {
        rejected.push(*one);
        return Ok(());
    }
    let (a, b) = batch.split_at(batch.len() / 2);
    bisect(a, kept, rejected, pass)?;
    bisect(b, kept, rejected, pass)
}

/// Cuts `0..n`, retrying the rejected ones after any pass that kept a cut.
/// Returns the kept and rejected indices.
fn search(
    n: usize,
    pass: &mut dyn FnMut(&[usize]) -> Result<bool, String>,
) -> Result<(Vec<usize>, Vec<usize>), String> {
    let mut kept = Vec::new();
    let mut pending: Vec<usize> = (0..n).collect();
    loop {
        let before = kept.len();
        let mut rejected = Vec::new();
        bisect(&pending, &mut kept, &mut rejected, pass)?;
        if rejected.is_empty() || kept.len() == before {
            return Ok((kept, rejected));
        }
        pending = rejected;
    }
}

/// Bytes and whether they are a symbolic link's target, or nothing.
type Before = Option<(Vec<u8>, bool)>;

/// The state of `path` before the run, as bytes and whether they are a
/// symbolic link's target: prune's copy when `ours`, else Git's checkout from
/// `tree` (the index can hold the check's own staging), or none if that tree
/// lacks it. The inner error names a submodule in `tree`, which the journal
/// does not hold (nor a symbolic link, off Unix, where it cannot put one back).
fn orig_before(
    (root, env, tree): (&Path, &HashMap<String, String>, &str),
    orig: &BTreeMap<String, String>,
    path: &str,
    ours: bool,
) -> Result<Result<Before, String>, String> {
    if ours {
        return Ok(Ok(Some((orig[path].clone().into_bytes(), false))));
    }
    let args = ["--literal-pathspecs", "ls-tree", "-z", tree, "--", path];
    let entries = git(root, env, &args)?;
    let mode = entries
        .split('\0')
        .find(|e| e.split_once('\t').is_some_and(|(_, p)| p == path))
        .and_then(|e| e.split(' ').next());
    match mode {
        Some("100644" | "100755") => {
            let spec = format!("{tree}:{path}");
            git_bytes(root, env, &["cat-file", "--filters", &spec]).map(|b| Ok(Some((b, false))))
        }
        // A link's blob is its target.
        Some("120000") if cfg!(unix) => {
            let spec = format!("{tree}:{path}");
            git_bytes(root, env, &["cat-file", "blob", &spec]).map(|b| Ok(Some((b, true))))
        }
        Some("160000") => Ok(Err(format!(
            "{path}: a submodule in Git, which prune does not journal"
        ))),
        #[cfg(not(unix))]
        Some("120000") => Ok(Err(format!(
            "{path}: a symbolic link in Git, which prune does not journal"
        ))),
        // Absent, or a folder the check replaced with a file.
        _ => Ok(Ok(None)),
    }
}

/// The warning for a link prune did not journal: above `path`, where `git
/// status` did not list it, or off Unix at `path` itself, so `undo` will refuse
/// it, or where the check left a folder at `path`: `link` is the index of
/// `path`'s first link part.
fn unjournalled(
    full: &Path,
    path: &str,
    link: Option<usize>,
    changed: &[(String, bool)],
) -> Option<String> {
    if link.is_none() && full.is_dir() {
        return Some(format!(
            "{path}: a folder where a file or link was: remove it, then run `prune undo`"
        ));
    }
    let parts: Vec<&str> = path.split(std::path::is_separator).collect();
    let i = link?;
    if i + 1 == parts.len() {
        // The link at `path` itself, which prune journals on Unix only.
        #[cfg(not(unix))]
        return Some(format!(
            "{path}: a symbolic link, which prune cannot journal on this system: remove it, then run `prune undo`"
        ));
        #[cfg(unix)]
        return None;
    }
    let above = parts[..=i].join("/");
    let listed = changed.iter().any(|(p, _)| *p == above);
    (!listed).then(|| format!("{path}: passes through a symbolic link"))
}

/// What the check left at `path`: a file's bytes, or a link's target. A link
/// the check made or left is recorded as a link, and nothing is read beneath one.
fn left_at(full: &Path, path: &str, link: Option<usize>) -> Option<(Vec<u8>, bool)> {
    let leaf = path.split(std::path::is_separator).count() - 1;
    match link {
        None => std::fs::read(full).ok().map(|b| (b, false)),
        Some(i) if i == leaf => journal::read_link_bytes(full).map(|b| (b, true)),
        Some(_) => None,
    }
}

/// Notes that recording `path` failed, so the stop message names it.
fn note(errs: &mut Vec<String>, path: &str, recorded: Result<(), String>) {
    errs.extend(recorded.err().map(|e| format!("{path}: {e}")));
}

/// Records in `journal`, for each file the check changed, its bytes before
/// the run and what the check left, repairing a damaged journal first. A
/// write that fails does not stop the rest: every path is tried and each one
/// that could not be recorded is named in the error, never reported as done.
/// When a path passes through a symlink, its original (if tracked) is kept in
/// the journal and the file is recorded as absent, and the link, being
/// journalled itself, is removed by `undo` before the file goes back. A link is
/// recorded as its target; a path Git holds as a submodule is named in the
/// error, not recorded.
fn record_stopped(
    repo: (&Path, &HashMap<String, String>, &str),
    journal: &mut Journal,
    maps: (&BTreeMap<String, String>, &BTreeMap<String, String>),
    lost: bool,
    changed: &[(String, bool)],
) -> Result<(), String> {
    if lost && let Err(e) = journal.repair(maps.0, maps.1) {
        // Into a journal that cannot be repaired nothing is recorded.
        let all: Vec<&str> = changed.iter().map(|(p, _)| p.as_str()).collect();
        return Err(format!("{e}; not recorded: {}", all.join(", ")));
    }
    let mut errs = Vec::new();
    for (path, ours) in changed {
        // A path Git cannot look up is named like one it cannot restore, and
        // the rest are still recorded.
        let orig = match orig_before(repo, maps.0, path, *ours) {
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
        match walk(repo.0, path) {
            Ok((full, link)) => {
                let now = left_at(&full, path, link);
                let after = now.as_ref().map(|(b, link)| (b.as_slice(), *link));
                note(&mut errs, path, journal.record(path, before, after));
                errs.extend(unjournalled(&full, path, link, changed));
            }
            Err(e) => {
                if before.is_some() {
                    note(&mut errs, path, journal.record(path, before, None));
                }
                errs.push(e);
            }
        }
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(errs.join("; "))
    }
}

fn with_record_err(msg: String, rec: Result<(), String>) -> String {
    match rec {
        Ok(()) => msg,
        Err(e) => format!("{msg}; recording them failed: {e}"),
    }
}

/// Records any files the baseline check changed into `journal`, returning
/// `(reason, keep_journal)` when the tree or journal was modified.
fn baseline_dirty(
    repo: (&Path, &HashMap<String, String>, &str),
    journal: &mut Journal,
) -> Result<Option<(String, bool)>, String> {
    let inside = format!("{}/", journal::DIR);
    let ChangedPaths { files, non_utf8 } = status(repo.0, repo.1)?;
    let changed: Vec<(String, bool)> = files
        .into_iter()
        .filter(|p| !p.starts_with(&inside))
        .map(|p| (p, false))
        .collect();
    let lost = !journal.intact();
    let names = changed_names(&changed, &non_utf8, lost);
    if names.is_empty() {
        return Ok(None);
    }
    let msg = format!("after the baseline check, the working tree is not clean: {names}");
    if changed.is_empty() {
        return Ok(Some((msg, false)));
    }
    let empty = BTreeMap::new();
    let rec = record_stopped(repo, journal, (&empty, &empty), lost, &changed);
    let files = if non_utf8.is_empty() {
        "the files the check changed"
    } else {
        "the recorded files"
    };
    let msg = format!("{msg}; `prune undo` puts back {files}");
    Ok(Some((with_record_err(msg, rec), true)))
}

/// Runs the check before any cut; refuses when it fails, changes the tree, or
/// prints no count above 0 without `--uncounted`. Returns `(err, keep_journal)`.
fn baseline(
    repo: (&Path, &HashMap<String, String>, &str),
    o: &Opts,
    journal: &mut Journal,
) -> Result<check::Run, (String, bool)> {
    let run = check::run(
        repo.0,
        &o.check,
        repo.1,
        &journal.log("baseline.log"),
        Duration::MAX,
    );
    // Read before any refusal, so what the check changed is named and journalled
    // even when the check removed the journal (and `baseline.log` with it).
    let dirty = baseline_dirty(repo, journal).map_err(|e| (e, false))?;
    let base = match run {
        Ok(b) => b,
        Err(e) => return Err(dirty.unwrap_or((e, false))),
    };
    if !base.ok {
        let (changed, keep) = dirty.map_or((String::new(), false), |(d, k)| (format!("; {d}"), k));
        let tail = if base.tail.is_empty() {
            String::new()
        } else {
            format!("; its output ends:\n{}", base.tail)
        };
        return Err((
            format!("the check fails before any cut{changed}{tail}"),
            keep,
        ));
    }
    if let Some(d) = dirty {
        return Err(d);
    }
    if base.counts.values().all(|&n| n == 0) && !o.uncounted {
        return Err((
            "the check prints no test count above 0 that prune can read; pass --uncounted to rely on its exit status alone".into(),
            false,
        ));
    }
    Ok(base)
}

/// Each cut file's text, refused when it differs from the text the finder
/// parsed (the baseline check regenerated it).
fn originals(
    root: &Path,
    cuts: &[Cut],
    texts: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, String> {
    let mut orig = BTreeMap::new();
    for c in cuts {
        let path = safe_path(root, &c.path)?;
        let text = std::fs::read_to_string(&path).map_err(io(&path))?;
        if texts.get(&c.path) != Some(&text) {
            return Err(format!("{}: changed after the finder read it", c.path));
        }
        orig.insert(c.path.clone(), text);
    }
    Ok(orig)
}

fn finish_apply(
    s: &mut Session<'_>,
    out: &mut Out,
    kept: &[usize],
    rejected: (&[usize], &[usize]),
) -> Result<(), String> {
    s.set(kept)?;
    report(out, s.cuts, kept, rejected, s.runs);
    if kept.is_empty() {
        s.journal.discard()
    } else {
        s.journal.finish()
    }
}

fn clear_and_err(root: &Path, err: String) -> String {
    match journal::clear(root) {
        Ok(()) => err,
        Err(c) => format!("{err}; removing the journal failed: {c}"),
    }
}

pub(super) fn apply<'a>(
    root: &Path,
    env: &HashMap<String, String>,
    o: &Opts,
    (cuts, found): (&'a [Cut], &super::rust::Found),
    mut out: Out,
) -> Result<(Out, Vec<&'a Cut>), String> {
    let tree = git(root, env, &["rev-parse", "HEAD^{tree}"])?
        .trim()
        .to_string();
    let mut journal = Journal::create(root)?;
    let ready = baseline((root, env, &tree), o, &mut journal).and_then(|base| {
        originals(root, cuts, &found.texts)
            .map(|orig| (base, orig))
            .map_err(|e| (e, false))
    });
    // Keep the journal when baseline mutations were recorded; clear it otherwise.
    let (base, orig) = match ready {
        Ok(r) => r,
        Err((e, true)) => return Err(e),
        Err((e, false)) => return Err(clear_and_err(root, e)),
    };
    out.say(format!(
        "baseline: check passes ({})",
        check::describe(&base.counts)
    ));
    let mut s = Session {
        root,
        env,
        check: &o.check,
        cuts,
        journal,
        base: base.counts,
        limit: base.took * 3 + Duration::from_secs(60),
        disk: orig.clone(),
        orig,
        runs: 0,
        stopped: Vec::new(),
        has_non_utf8: false,
        tree,
        all_features: found.all_features,
    };
    let [kept, rejected, broke] = match s.try_cuts() {
        Ok(r) => r,
        Err(e) => return Err(format!("{e}{}", s.abandon())),
    };
    finish_apply(&mut s, &mut out, &kept, (&rejected, &broke))?;
    Ok((out, kept.iter().map(|&i| &cuts[i]).collect()))
}

fn report(
    out: &mut Out,
    cuts: &[Cut],
    kept: &[usize],
    (rejected, broke): (&[usize], &[usize]),
    runs: usize,
) {
    let mut kept = kept.to_vec();
    kept.sort_unstable();
    for &i in &kept {
        out.say(format!("cut {}", cuts[i].label()));
    }
    let builds = broke
        .iter()
        .map(|i| (i, "the check or one of prune's builds"));
    for (&i, who) in rejected.iter().map(|i| (i, "the check")).chain(builds) {
        out.say(format!(
            "kept {} ({who} failed without it)",
            cuts[i].label()
        ));
    }
    let next = if kept.is_empty() {
        "nothing changed"
    } else {
        "review with `git diff`; `prune undo` restores, `prune keep` accepts"
    };
    out.say(format!(
        "{} of {} cut after {runs} check run(s); {next}",
        kept.len(),
        cuts.len()
    ));
}

#[cfg(test)]
mod tests;
