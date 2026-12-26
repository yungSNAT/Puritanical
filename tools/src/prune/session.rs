// SPDX-License-Identifier: Apache-2.0

//! One `--apply` run: the baseline check, the bisecting search over the
//! cuts, and putting files back when the run stops.

mod search;

use super::check::{self, Counts};
use super::edit::{self, Range};
use super::ignored::{self, Entry as IgnoredEntry};
use super::journal::{self, Journal};
use super::{ChangedPaths, Cut, Opts, changed_names, git, git_bytes, io, safe_path, status, walk};
use crate::Out;
use search::{Decisions, search};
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
    /// The limit for each of the finder's builds, which can take far longer
    /// than the check.
    build_limit: Duration,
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
    /// Snapshot of Git-ignored non-build files taken before checks ran.
    ignored: BTreeMap<String, IgnoredEntry>,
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

    /// Why the check rejected these cuts, if it did.
    fn check_failure(&mut self, active: &[usize]) -> Result<Option<String>, String> {
        Ok((!self.pass(active)?).then(|| "the check".into()))
    }

    /// Which of the finder's builds failed with the `active` cuts, if any.
    fn build_failure(&mut self, active: &[usize]) -> Result<Option<String>, String> {
        if !self.set(active)? {
            return Ok(Some("the parser".into()));
        }
        let log = self.journal.log("build.log");
        let built = super::rust::failed_build(
            self.root,
            self.env,
            self.all_features,
            &log,
            self.build_limit,
        );
        // Looks before it propagates a failed build, as `pass` does.
        self.untouched("a build prune reran")?;
        built
    }

    /// Searches the cuts the check allows; when those break one of the
    /// finder's builds (a cut whose only users are dead code the check never
    /// compiles), searches them again with the builds required as well.
    fn try_cuts(&mut self) -> Result<Decisions, String> {
        let (kept, mut rejected) = search(self.cuts.len(), &mut |a| self.check_failure(a))?;
        if kept.is_empty() || self.build_failure(&kept)?.is_none() {
            return Ok((kept, rejected));
        }
        let at = |v: &[usize]| -> Vec<usize> { v.iter().map(|&i| kept[i]).collect() };
        let (again, broke) = search(kept.len(), &mut |a| {
            let a = at(a);
            match self.build_failure(&a)? {
                Some(reason) => Ok(Some(reason)),
                None => self.check_failure(&a),
            }
        })?;
        rejected.extend(broke.into_iter().map(|(i, reason)| (kept[i], reason)));
        Ok((at(&again), rejected))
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
        let ignored_after = ignored::snapshot(self.root, self.env)?;
        let extra = ignored::diff(&self.ignored, &ignored_after, |p| self.disk.contains_key(p));
        push_unique(&mut changed, extra);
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
        record_stopped_with(
            (self.root, self.env, &self.tree),
            &mut self.journal,
            (&self.orig, &self.disk, &self.ignored),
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
            Ok(()) => super::undo_msg(
                "; prune undid its own edits",
                self.has_non_utf8,
                "the other changed files",
            ),
        }
    }
}

fn push_unique(changed: &mut Vec<(String, bool)>, paths: Vec<String>) {
    for path in paths {
        if !changed.iter().any(|(c, _)| c == &path) {
            changed.push((path, false));
        }
    }
}

/// Bytes and whether they are a symbolic link's target, or nothing.
type Before = Option<(Vec<u8>, bool)>;

/// The state of `path` before the run, as bytes and whether they are a
/// symbolic link's target: prune's copy when `ours`, else an ignored snapshot,
/// else Git's checkout from `tree` (the index can hold the check's own
/// staging), or none if that tree lacks it.
fn orig_before(
    (root, env, tree): (&Path, &HashMap<String, String>, &str),
    orig: &BTreeMap<String, String>,
    ignored: &BTreeMap<String, IgnoredEntry>,
    path: &str,
    ours: bool,
) -> Result<Result<Before, String>, String> {
    if ours {
        return Ok(Ok(Some((orig[path].clone().into_bytes(), false))));
    }
    match ignored.get(path) {
        Some(IgnoredEntry::Saved(bytes, link)) => return Ok(Ok(Some((bytes.clone(), *link)))),
        #[cfg(not(unix))]
        Some(IgnoredEntry::OpaqueLink) => {
            return Ok(Err(format!(
                "{path}: a symbolic link, which prune cannot journal on this system"
            )));
        }
        None => {}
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
#[cfg(test)]
fn record_stopped(
    repo: (&Path, &HashMap<String, String>, &str),
    journal: &mut Journal,
    maps: (&BTreeMap<String, String>, &BTreeMap<String, String>),
    lost: bool,
    changed: &[(String, bool)],
) -> Result<(), String> {
    record_stopped_with(
        repo,
        journal,
        (maps.0, maps.1, &BTreeMap::new()),
        lost,
        changed,
    )
}

type StopMaps<'a> = (
    &'a BTreeMap<String, String>,
    &'a BTreeMap<String, String>,
    &'a BTreeMap<String, IgnoredEntry>,
);

fn record_stopped_with(
    repo: (&Path, &HashMap<String, String>, &str),
    journal: &mut Journal,
    maps: StopMaps<'_>,
    lost: bool,
    changed: &[(String, bool)],
) -> Result<(), String> {
    if lost && let Err(e) = journal.repair(maps.0, maps.1) {
        let all: Vec<&str> = changed.iter().map(|(p, _)| p.as_str()).collect();
        return Err(format!("{e}; not recorded: {}", all.join(", ")));
    }
    let mut errs = Vec::new();
    for (path, ours) in changed {
        let orig = match orig_before(repo, maps.0, maps.2, path, *ours) {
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
    errs.is_empty().then_some(()).ok_or_else(|| errs.join("; "))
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
    cuts: &[Cut],
    ignored: &BTreeMap<String, IgnoredEntry>,
    journal: &mut Journal,
) -> Result<Option<(String, bool)>, String> {
    let inside = format!("{}/", journal::DIR);
    let ChangedPaths { files, non_utf8 } = status(repo.0, repo.1)?;
    let mut changed: Vec<(String, bool)> = files
        .into_iter()
        .filter(|p| !p.starts_with(&inside))
        .map(|p| (p, false))
        .collect();
    let ignored_after = ignored::snapshot(repo.0, repo.1)?;
    // Ignored cut files regenerated by baseline are checked by `originals()`.
    let extra = ignored::diff(ignored, &ignored_after, |p| {
        cuts.iter().any(|c| c.path == p)
    });
    push_unique(&mut changed, extra);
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
    let rec = record_stopped_with(repo, journal, (&empty, &empty, ignored), lost, &changed);
    let msg = super::undo_msg(&msg, !non_utf8.is_empty(), "the files the check changed");
    Ok(Some((with_record_err(msg, rec), true)))
}

/// The time a rerun may take after a first run that took `took`.
fn limit_after(took: Duration) -> Duration {
    took * 3 + Duration::from_secs(60)
}

/// Runs the check before any cut; refuses when it fails, changes the tree, or
/// prints no count above 0 without `--uncounted`. Returns `(err, keep_journal)`.
fn baseline(
    repo: (&Path, &HashMap<String, String>, &str),
    o: &Opts,
    cuts: &[Cut],
    ignored: &BTreeMap<String, IgnoredEntry>,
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
    let dirty = baseline_dirty(repo, cuts, ignored, journal).map_err(|e| (e, false))?;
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
    rejected: &[(usize, String)],
) -> Result<(), String> {
    let result = s.set(kept).and_then(|valid| {
        if !valid {
            Err("the final cuts did not parse".into())
        } else if kept.is_empty() {
            s.journal.discard()
        } else {
            s.journal.finish()
        }
    });
    result.map_err(|e| format!("{e}{}", s.abandon()))?;
    report(out, s.cuts, kept, rejected, s.runs);
    Ok(())
}

fn clear_and_err(root: &Path, err: String) -> String {
    match journal::clear(root) {
        Ok(()) => err,
        Err(c) => format!("{err}; removing the journal failed: {c}"),
    }
}

fn start_session<'a>(
    root: &'a Path,
    env: &'a HashMap<String, String>,
    o: &'a Opts,
    (cuts, found): (&'a [Cut], &super::rust::Found),
) -> Result<(Session<'a>, Counts), String> {
    let tree = git(root, env, &["rev-parse", "HEAD^{tree}"])?
        .trim()
        .to_string();
    let mut journal = Journal::create(root)?;
    let ready = ignored::snapshot(root, env)
        .map_err(|e| (e, false))
        .and_then(|ignored| {
            let base = baseline((root, env, &tree), o, cuts, &ignored, &mut journal)?;
            let orig = originals(root, cuts, &found.texts).map_err(|e| (e, false))?;
            Ok((base, orig, ignored))
        });
    let (base, orig, ignored) = match ready {
        Ok(r) => r,
        Err((e, true)) => return Err(e),
        Err((e, false)) => return Err(clear_and_err(root, e)),
    };
    let counts = base.counts.clone();
    let session = Session {
        root,
        env,
        check: &o.check,
        cuts,
        journal,
        base: base.counts,
        limit: limit_after(base.took),
        build_limit: limit_after(base.took.max(found.slowest_build)),
        disk: orig.clone(),
        orig,
        runs: 0,
        stopped: Vec::new(),
        has_non_utf8: false,
        tree,
        all_features: found.all_features,
        ignored,
    };
    Ok((session, counts))
}

pub(super) fn apply<'a>(
    root: &Path,
    env: &HashMap<String, String>,
    o: &Opts,
    (cuts, found): (&'a [Cut], &super::rust::Found),
    mut out: Out,
) -> Result<(Out, Vec<&'a Cut>), String> {
    let (mut s, counts) = start_session(root, env, o, (cuts, found))?;
    out.say(format!(
        "baseline: check passes ({})",
        check::describe(&counts)
    ));
    let (kept, rejected) = match s.try_cuts() {
        Ok(r) => r,
        Err(e) => return Err(format!("{e}{}", s.abandon())),
    };
    finish_apply(&mut s, &mut out, &kept, &rejected)?;
    Ok((out, kept.iter().map(|&i| &cuts[i]).collect()))
}

fn report(out: &mut Out, cuts: &[Cut], kept: &[usize], rejected: &[(usize, String)], runs: usize) {
    let mut kept = kept.to_vec();
    kept.sort_unstable();
    for &i in &kept {
        out.say(format!("cut {}", cuts[i].label()));
    }
    for (i, who) in rejected {
        out.say(format!(
            "kept {} ({who} failed without it)",
            cuts[*i].label()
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
