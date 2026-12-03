// SPDX-License-Identifier: Apache-2.0

//! The undo journal: each file's original bytes are on disk before prune
//! first edits it, and every write is an atomic replace, so `undo` can
//! restore the original bytes after a finished, failed or crashed run.

use super::{io, safe_path, walk};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

/// The journal folder, inside the repository and ignored by Git.
pub const DIR: &str = ".puritanical-prune";

/// An open journal for the current run.
pub struct Journal {
    root: PathBuf,
    dir: PathBuf,
    files: Vec<String>,
    /// Entries whose file did not exist before the run (the check made it).
    created: Vec<usize>,
    /// Entries whose file the check removed.
    deleted: Vec<usize>,
    /// Entries whose `orig` copy is a symbolic link's target, not file bytes.
    orig_links: Vec<usize>,
    /// Entries whose `wrote` copy is a symbolic link's target.
    now_links: Vec<usize>,
}

/// A path's state: its bytes, or the target of a symbolic link.
#[derive(PartialEq)]
enum Node {
    Absent,
    File(Vec<u8>),
    Link(Vec<u8>),
    /// Anything else (a folder, say), which a journal never holds.
    Other,
}

/// A copy the journal keeps: bytes, and whether they are a link's target.
pub type Copy<'a> = (&'a [u8], bool);

/// The target of the symbolic link at `path`, as bytes (Unix only).
#[cfg(unix)]
#[must_use]
pub fn read_link_bytes(path: &Path) -> Option<Vec<u8>> {
    let target = fs::read_link(path).ok()?;
    Some(std::os::unix::ffi::OsStringExt::into_vec(
        target.into_os_string(),
    ))
}

#[cfg(not(unix))]
#[must_use]
pub fn read_link_bytes(_: &Path) -> Option<Vec<u8>> {
    None
}

/// Makes `path` a symbolic link to `target`, replacing what is there.
#[cfg(unix)]
fn make_link(path: &Path, target: &[u8]) -> Result<(), String> {
    let tmp = temp_of(path);
    if let Ok(m) = fs::symlink_metadata(&tmp) {
        remove_entry(&tmp, &m)?;
    }
    let to = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(target);
    std::os::unix::fs::symlink(to, &tmp).map_err(io(&tmp))?;
    fs::rename(&tmp, path).map_err(io(path))?;
    sync_dir(path.parent().unwrap_or(Path::new(".")))
}

#[cfg(not(unix))]
fn make_link(path: &Path, _: &[u8]) -> Result<(), String> {
    Err(format!(
        "{}: a symbolic link cannot be put back on this system",
        path.display()
    ))
}

/// What `path` holds, never following a symbolic link.
fn look(path: &Path) -> Node {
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

#[cfg(test)]
thread_local! {
    /// Journal steps left before a test's injected crash (see `step`).
    static BUDGET: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}

/// One journal write step. A test sets `BUDGET`: once it is spent, this and
/// every later step fails, as if the process had died there.
#[cfg(test)]
fn step() -> Result<(), String> {
    BUDGET.with(|b| match b.get() {
        0 => Err("injected crash".into()),
        n => {
            b.set(n - 1);
            Ok(())
        }
    })
}

#[cfg(not(test))]
#[allow(
    clippy::unnecessary_wraps,
    reason = "the test build injects crashes here"
)]
fn step() -> Result<(), String> {
    Ok(())
}

/// Renames `from` over `to`, as one journal step.
fn rename(from: &Path, to: &Path) -> Result<(), String> {
    step()?;
    fs::rename(from, to).map_err(io(to))
}

/// Whether `path` is a plain folder (never following a symbolic link).
fn is_plain_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

/// Reads `path` only when it is a plain file (never following a symbolic link).
fn read_plain(path: &Path) -> Option<Vec<u8>> {
    fs::symlink_metadata(path)
        .ok()
        .filter(fs::Metadata::is_file)?;
    fs::read(path).ok()
}

/// Refuses `path` when it exists and is not a plain folder (e.g. a symlink).
fn plain_dir(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(m) if !m.is_dir() => Err(format!(
            "{} is not a plain folder; prune will not use it",
            path.display()
        )),
        _ => Ok(()),
    }
}

/// Refuses `path` when it exists and is not a plain file (e.g. a symlink).
fn plain_file(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(m) if !m.is_file() => Err(format!(
            "{} is not a plain file; prune will not use it",
            path.display()
        )),
        _ => Ok(()),
    }
}

/// Unlinks a file or symbolic link entry without following it.
fn remove_entry(path: &Path, m: &fs::Metadata) -> Result<(), String> {
    #[cfg(windows)]
    if m.file_type().is_symlink() && fs::remove_dir(path).is_ok() {
        return Ok(());
    }
    let _ = m;
    fs::remove_file(path).map_err(io(path))
}

/// Ensures `dir` is a plain folder; if a check replaced it with a symlink or
/// file, unlinks that entry without following it and creates a plain folder.
fn ensure_plain_dir(dir: &Path) -> Result<(), String> {
    match fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() => Ok(()),
        Ok(m) => {
            remove_entry(dir, &m)?;
            fs::create_dir(dir).map_err(io(dir))
        }
        Err(_) => fs::create_dir(dir).map_err(io(dir)),
    }
}

/// Writes `bytes` to a brand-new plain file and flushes it to disk (unlinking
/// any pre-existing file or symlink first so a planted symlink is never followed).
fn write_synced(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Ok(m) = fs::symlink_metadata(path) {
        remove_entry(path, &m)?;
    }
    step()?;
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(io(path))?;
    step()?;
    f.write_all(bytes).map_err(io(path))?;
    step()?;
    f.sync_all().map_err(io(path))
}

/// Flushes a directory entry change (a rename) to disk where the OS allows it.
#[cfg_attr(not(unix), allow(clippy::unnecessary_wraps))]
fn sync_dir(dir: &Path) -> Result<(), String> {
    step()?;
    #[cfg(unix)]
    fs::File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(io(dir))?;
    let _ = dir;
    Ok(())
}

/// The temporary sibling an atomic replace of `path` writes first.
fn temp_of(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    path.with_file_name(format!(".{name}.puritanical-prune.tmp"))
}

/// Replaces (or creates) `path` with `bytes` atomically, keeping its
/// permissions: the file holds either the old or the new bytes at every moment.
/// Never follows a symlink at `path` or its temp sibling.
fn replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).ok();
    let perms = meta
        .as_ref()
        .filter(|m| m.is_file())
        .map(fs::Metadata::permissions);
    let tmp = temp_of(path);
    write_synced(&tmp, bytes)?;
    if let Some(p) = perms {
        fs::set_permissions(&tmp, p).map_err(io(&tmp))?;
    }
    if let Some(m) = meta.filter(|m| m.file_type().is_symlink()) {
        remove_entry(path, &m)?;
    }
    rename(&tmp, path)?;
    sync_dir(path.parent().unwrap_or(Path::new(".")))
}

/// The journal folder of `root`, refused when it or its subfolders are not plain folders.
fn dir_of(root: &Path) -> Result<PathBuf, String> {
    let dir = root.join(DIR);
    plain_dir(&dir)?;
    for sub in ["orig", "wrote"] {
        plain_dir(&dir.join(sub))?;
    }
    Ok(dir)
}

/// Whether `root` holds a journal from an earlier run.
#[must_use]
pub fn exists(root: &Path) -> bool {
    fs::symlink_metadata(root.join(DIR)).is_ok()
}

impl Journal {
    /// Starts a journal for a new run; refuses when one exists.
    ///
    /// # Errors
    /// A journal exists or the folder cannot be written.
    pub fn create(root: &Path) -> Result<Self, String> {
        let dir = dir_of(root)?;
        fs::create_dir(&dir).map_err(io(&dir))?;
        for sub in ["orig", "wrote"] {
            fs::create_dir(dir.join(sub)).map_err(io(&dir))?;
        }
        write_synced(&dir.join(".gitignore"), b"*\n")?;
        sync_dir(&dir)?;
        sync_dir(root)?;
        let j = Self {
            root: root.to_path_buf(),
            dir,
            files: Vec::new(),
            created: Vec::new(),
            deleted: Vec::new(),
            orig_links: Vec::new(),
            now_links: Vec::new(),
        };
        j.save(false)?;
        Ok(j)
    }

    /// The exact JSON expected on disk for `journal.json`.
    fn index_json(&self, complete: bool) -> String {
        json!({
            "complete": complete,
            "files": self.files,
            "created": self.created,
            "deleted": self.deleted,
            "orig_links": self.orig_links,
            "now_links": self.now_links,
        })
        .to_string()
    }

    /// Whether the journal's folders, `.gitignore` and `journal.json` are still
    /// plain entries on disk holding the exact expected bytes.
    #[must_use]
    pub fn intact(&self) -> bool {
        is_plain_dir(&self.dir)
            && is_plain_dir(&self.dir.join("orig"))
            && is_plain_dir(&self.dir.join("wrote"))
            && read_plain(&self.dir.join(".gitignore")).as_deref() == Some(b"*\n")
            && read_plain(&self.dir.join("journal.json")).as_deref()
                == Some(self.index_json(false).as_bytes())
    }

    /// Whether the journal's copies of `rel` are plain files still holding its
    /// bytes before the run, `orig`, and what prune last wrote, `now` (true
    /// when it has no entry for `rel`): a check may overwrite or symlink them.
    #[must_use]
    pub fn keeps(&self, rel: &str, orig: &[u8], now: &[u8]) -> bool {
        self.files.iter().position(|f| f == rel).is_none_or(|n| {
            let holds = |sub: &str, want: &[u8]| {
                read_plain(&self.dir.join(sub).join(n.to_string())).as_deref() == Some(want)
            };
            holds("orig", orig) && holds("wrote", now)
        })
    }

    /// A path in the journal folder for a check log.
    #[must_use]
    pub fn log(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// Replaces `journal.json` atomically without following a symlink.
    fn save(&self, complete: bool) -> Result<(), String> {
        replace(
            &self.dir.join("journal.json"),
            self.index_json(complete).as_bytes(),
        )
    }

    fn write_orig(&self, n: usize, bytes: &[u8]) -> Result<(), String> {
        let copy = self.dir.join("orig").join(n.to_string());
        write_synced(&copy, bytes)?;
        sync_dir(&self.dir.join("orig"))
    }

    fn write_wrote(&self, n: usize, bytes: &[u8]) -> Result<(), String> {
        let wrote = self.dir.join("wrote");
        let next = wrote.join(format!("{n}.new"));
        write_synced(&next, bytes)?;
        rename(&next, &wrote.join(n.to_string()))?;
        sync_dir(&wrote)
    }

    fn record_now(&mut self, n: usize, now: Option<Copy<'_>>) -> Result<(), String> {
        if let Some((bytes, _)) = now {
            self.write_wrote(n, bytes)?;
        }
        let link = now.is_some_and(|(_, link)| link);
        let was = self.now_links.contains(&n);
        self.now_links.retain(|&m| m != n);
        if link {
            self.now_links.push(n);
        }
        if now.is_none() {
            self.deleted.push(n);
        }
        if now.is_none() || link != was {
            self.save(false)
        } else {
            Ok(())
        }
    }

    /// Records a path a check changed: its state before the run (`orig`, `None`
    /// if the check created it) and what the check left (`now`, `None` if
    /// removed), each a file's bytes or a symbolic link's target. For a new
    /// entry, both copies hit disk before `journal.json` publishes it.
    ///
    /// # Errors
    /// The journal cannot be written.
    pub fn record(
        &mut self,
        rel: &str,
        orig: Option<Copy<'_>>,
        now: Option<Copy<'_>>,
    ) -> Result<(), String> {
        if let Some(n) = self.files.iter().position(|f| f == rel) {
            return self.record_now(n, now);
        }
        let n = self.files.len();
        if let Some((bytes, _)) = orig {
            self.write_orig(n, bytes)?;
        }
        if let Some((bytes, _)) = now {
            self.write_wrote(n, bytes)?;
        }
        // Listed only once both copies are down: a write that fails leaves
        // the index as it was, so the next entry takes this number cleanly.
        if orig.is_none() {
            self.created.push(n);
        }
        if now.is_none() {
            self.deleted.push(n);
        }
        if orig.is_some_and(|(_, link)| link) {
            self.orig_links.push(n);
        }
        if now.is_some_and(|(_, link)| link) {
            self.now_links.push(n);
        }
        self.files.push(rel.to_string());
        self.save(false)
    }

    /// Writes `bytes` to the repository file `rel`, journalling its original
    /// bytes first when this run has not touched it before.
    ///
    /// # Errors
    /// The path is unsafe or a write fails.
    pub fn write(&mut self, rel: &str, bytes: &[u8]) -> Result<(), String> {
        let path = safe_path(&self.root, rel)?;
        let n = if let Some(n) = self.files.iter().position(|f| f == rel) {
            n
        } else {
            let orig = fs::read(&path).map_err(io(&path))?;
            let n = self.files.len();
            self.write_orig(n, &orig)?;
            self.files.push(rel.to_string());
            self.save(false)?;
            n
        };
        let wrote = self.dir.join("wrote");
        let next = wrote.join(format!("{n}.new"));
        write_synced(&next, bytes)?;
        replace(&path, bytes)?;
        rename(&next, &wrote.join(n.to_string()))?;
        sync_dir(&wrote)
    }

    /// Writes again, in place, every part of the journal a check removed,
    /// overwrote or replaced with a symlink: its folders, `.gitignore`, each
    /// entry's bytes before the run (from `orig`) and what prune wrote (from
    /// `now`), then the index. Never follows a symlink and removes no plain
    /// folder first, so a crash part way loses no intact copy.
    ///
    /// # Errors
    /// The journal cannot be written.
    pub fn repair(
        &self,
        orig: &BTreeMap<String, String>,
        now: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        ensure_plain_dir(&self.dir)?;
        for sub in ["orig", "wrote"] {
            ensure_plain_dir(&self.dir.join(sub))?;
        }
        sync_dir(&self.dir)?;
        sync_dir(&self.root)?;
        replace(&self.dir.join(".gitignore"), b"*\n")?;
        for (n, rel) in self.files.iter().enumerate() {
            let at = |sub: &str| self.dir.join(sub).join(n.to_string());
            replace(&at("orig"), orig[rel].as_bytes())?;
            replace(&at("wrote"), now[rel].as_bytes())?;
        }
        self.save(false)
    }

    /// Marks the run finished.
    ///
    /// # Errors
    /// The journal cannot be written.
    pub fn finish(&self) -> Result<(), String> {
        self.save(true)
    }

    /// Removes the journal folder (nothing left to undo).
    ///
    /// # Errors
    /// The folder cannot be removed.
    pub fn discard(&self) -> Result<(), String> {
        remove(&self.dir)
    }
}

/// Removes the journal folder `dir` and flushes the removal to disk.
fn remove(dir: &Path) -> Result<(), String> {
    fs::remove_dir_all(dir).map_err(io(dir))?;
    sync_dir(dir.parent().unwrap_or(Path::new(".")))
}

/// What `journal.json` lists.
#[derive(Default)]
struct Entries {
    files: Vec<String>,
    created: Vec<usize>,
    deleted: Vec<usize>,
    orig_links: Vec<usize>,
    now_links: Vec<usize>,
    complete: bool,
}

/// The entries of the journal in `dir`. A folder with no `journal.json` and
/// no original copied yet (a crash as the run began) lists nothing.
fn listed(dir: &Path) -> Result<Entries, String> {
    let path = dir.join("journal.json");
    plain_file(&path)?;
    let none_copied = || fs::read_dir(dir.join("orig")).map_or(true, |mut d| d.next().is_none());
    let text = match fs::read_to_string(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound && none_copied() => return Ok(Entries::default()),
        r => r.map_err(io(&path))?,
    };
    let bad = || format!("{}: not a prune journal", path.display());
    let v: Value = serde_json::from_str(&text).map_err(|_| bad())?;
    let files = v["files"]
        .as_array()
        .ok_or_else(bad)?
        .iter()
        .map(|f| f.as_str().map(str::to_string).ok_or_else(bad))
        .collect::<Result<_, _>>()?;
    let nums = |k: &str| -> Vec<usize> {
        let all = v[k].as_array().map_or(&[][..], Vec::as_slice);
        all.iter()
            .filter_map(Value::as_u64)
            .map(|n| n as usize)
            .collect()
    };
    Ok(Entries {
        files,
        created: nums("created"),
        deleted: nums("deleted"),
        orig_links: nums("orig_links"),
        now_links: nums("now_links"),
        complete: v["complete"] == true,
    })
}

/// Entry `n`'s state before the run.
fn original(dir: &Path, e: &Entries, n: usize) -> Result<Node, String> {
    if e.created.contains(&n) {
        return Ok(Node::Absent);
    }
    let path = dir.join("orig").join(n.to_string());
    plain_file(&path)?;
    let bytes = fs::read(&path).map_err(io(&path))?;
    Ok(if e.orig_links.contains(&n) {
        Node::Link(bytes)
    } else {
        Node::File(bytes)
    })
}

/// Restores every file the journal lists to its bytes before the run (or
/// removes it when it did not exist), then removes the journal. Refuses,
/// changing nothing, when a file holds bytes neither prune nor its stopped
/// check left (edited since). Returns the number of files restored.
///
/// # Errors
/// No journal, a file edited since, or an I/O failure.
pub fn undo(root: &Path) -> Result<usize, String> {
    let dir = dir_of(root)?;
    if !exists(root) {
        return Err("nothing to undo: no prune journal in this repository".into());
    }
    let e = listed(&dir)?;
    let mut plan = Vec::new();
    let mut edited = Vec::new();
    for (n, rel) in e.files.iter().enumerate() {
        let (path, link) = walk(root, rel)?;
        let orig = original(&dir, &e, n)?;
        let parts: Vec<&str> = rel.split(['/', '\\']).collect();
        // Beneath a link the check made (itself journalled, and removed first
        // below), the file is not there to read: it must be recorded absent.
        let beneath = link.filter(|&i| i + 1 < parts.len());
        let covered = |i: usize| e.files.contains(&parts[..=i].join("/"));
        if let Some(i) = beneath {
            if !covered(i) {
                return Err(format!("{rel}: passes through a symbolic link"));
            }
        }
        if beneath.map_or_else(
            || ours(&dir, &e, n, &orig, &path),
            |_| e.deleted.contains(&n),
        ) {
            plan.push((n, path, orig));
        } else {
            edited.push(rel.as_str());
        }
    }
    if !edited.is_empty() {
        return Err(format!(
            "undo refused, nothing changed: edited since prune wrote them: {}",
            edited.join(", ")
        ));
    }
    // Remove check-created files first, so a file that replaced a tracked
    // directory is gone before its children are restored.
    plan.sort_by_key(|(_, _, orig)| *orig != Node::Absent);
    for (n, path, orig) in &plan {
        // Checked again just before the replace, to narrow the window for an
        // edit made whilst undo runs.
        let same = ours(&dir, &e, *n, orig, path);
        same.then_some(()).ok_or(format!(
            "undo stopped: {} changed whilst undo ran",
            path.display()
        ))?;
        put_back(path, orig)?;
    }
    remove(&dir)?;
    Ok(plan.len())
}

/// Gives `path` its state `orig`: a file's bytes, a symbolic link's target,
/// or nothing. A link in the way is replaced, never followed.
fn put_back(path: &Path, orig: &Node) -> Result<(), String> {
    let parent = path.parent().unwrap_or(Path::new("."));
    match orig {
        Node::File(o) if look(path) != Node::File(o.clone()) => {
            fs::create_dir_all(parent).map_err(io(path))?;
            replace(path, o)?;
        }
        Node::Link(t) if look(path) != Node::Link(t.clone()) => {
            fs::create_dir_all(parent).map_err(io(path))?;
            make_link(path, t)?;
        }
        Node::File(_) | Node::Link(_) | Node::Other => {}
        // Flushed before the journal goes, so a crash never brings the file back without it.
        Node::Absent => {
            if let Ok(m) = fs::symlink_metadata(path) {
                remove_entry(path, &m)?;
            }
            sync_dir(parent)?;
        }
    }
    let _ = fs::remove_file(temp_of(path));
    Ok(())
}

/// Whether `path` holds its original state, what prune wrote to it, or what
/// the stopped check left there (absence included), never following a link.
fn ours(dir: &Path, e: &Entries, n: usize, orig: &Node, path: &Path) -> bool {
    let now = look(path);
    let wrote = |name: String, link: bool| {
        read_plain(&dir.join("wrote").join(name))
            .map(|b| if link { Node::Link(b) } else { Node::File(b) })
    };
    now == *orig
        || wrote(n.to_string(), e.now_links.contains(&n)).as_ref() == Some(&now)
        || wrote(format!("{n}.new"), false).as_ref() == Some(&now)
        || (now == Node::Absent && e.deleted.contains(&n))
}

/// Accepts the last run's cuts by removing its journal.
///
/// # Errors
/// No journal, or it cannot be removed.
pub fn keep(root: &Path) -> Result<(), String> {
    let dir = dir_of(root)?;
    if !exists(root) {
        return Err("nothing to keep: no prune journal in this repository".into());
    }
    if !listed(&dir)?.complete {
        return Err("keep refused: the last run did not finish, so its edits were not all checked; run `prune undo`".into());
    }
    remove(&dir)
}

/// A removal that found nothing to remove counts as done.
fn absent_ok(r: std::io::Result<()>) -> std::io::Result<()> {
    r.or_else(|e| (e.kind() == ErrorKind::NotFound).then_some(()).ok_or(e))
}

/// Removes what is left of a journal folder a check damaged.
///
/// # Errors
/// The folder cannot be removed.
pub fn clear(root: &Path) -> Result<(), String> {
    let dir = dir_of(root)?;
    absent_ok(fs::remove_dir_all(&dir)).map_err(io(&dir))?;
    sync_dir(root)
}

#[cfg(test)]
mod tests;
