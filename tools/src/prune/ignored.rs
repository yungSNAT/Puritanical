// SPDX-License-Identifier: Apache-2.0

//! Snapshot of Git-ignored files outside build folders, so `prune` detects and
//! journals edits, creations or deletions a check makes to ignored user files.

use super::{git_bytes, io, is_dot_git, journal};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

/// One snapshotted ignored path: its bytes/link target, or an unreadable link
/// on platforms without symlink journalling (so replacing it never deletes it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Entry {
    Saved(Vec<u8>, bool),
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

struct Walker<'a> {
    root: &'a Path,
    extra_skip: Option<&'a Path>,
    out: EntryMap,
}

impl Walker<'_> {
    fn collect(&mut self, rel: &str) -> Result<(), String> {
        let full = self.root.join(rel);
        let Ok(m) = fs::symlink_metadata(&full) else {
            return Ok(());
        };
        if m.file_type().is_symlink() {
            self.record_link(rel, &full);
        } else if m.is_file() {
            self.out.insert(
                rel.to_owned(),
                Entry::Saved(fs::read(&full).map_err(io(&full))?, false),
            );
        } else if m.is_dir() {
            let leaf = rel.rsplit('/').next().unwrap_or(rel);
            if is_build_dir_name(leaf)
                || fs::symlink_metadata(full.join("CACHEDIR.TAG")).is_ok_and(|m| m.is_file())
                || self.extra_skip.is_some_and(|s| full == s)
            {
                return Ok(());
            }
            self.collect_dir(rel, &full)?;
        }
        Ok(())
    }

    #[cfg(unix)]
    fn record_link(&mut self, rel: &str, full: &Path) {
        if let Some(target) = journal::read_link_bytes(full) {
            self.out.insert(rel.to_owned(), Entry::Saved(target, true));
        }
    }

    #[cfg(not(unix))]
    #[cfg_attr(false, mutants::skip)]
    fn record_link(&mut self, rel: &str, full: &Path) {
        let entry = journal::read_link_bytes(full)
            .map_or(Entry::OpaqueLink, |target| Entry::Saved(target, true));
        self.out.insert(rel.to_owned(), entry);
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
pub(super) fn snapshot(root: &Path, env: &HashMap<String, String>) -> Result<EntryMap, String> {
    let out = git_bytes(
        root,
        env,
        &["status", "--porcelain=v1", "-z", "--ignored=matching"],
    )?;
    let extra_skip = custom_target_dir(root, env);
    let mut walker = Walker {
        root,
        extra_skip: extra_skip.as_deref(),
        out: BTreeMap::new(),
    };
    for raw in out
        .split(|&b| b == 0)
        .filter(|e| e.starts_with(b"!! "))
        .filter_map(|e| std::str::from_utf8(&e[3..]).ok())
    {
        let is_dir = raw.ends_with('/');
        let rel = raw.trim_end_matches('/');
        if rel.split('/').any(is_dot_git) {
            continue;
        }
        let skip_dir = if is_dir {
            rel.split('/').any(is_build_dir_name)
        } else {
            rel.rsplit_once('/')
                .is_some_and(|(par, _)| par.split('/').any(is_build_dir_name))
        };
        if !skip_dir {
            walker.collect(rel)?;
        }
    }
    Ok(walker.out)
}

/// Ignored non-build paths whose contents changed, appeared or vanished
/// between `before` and `after`, excluding paths matched by `skip`.
pub(super) fn diff(
    before: &EntryMap,
    after: &EntryMap,
    skip: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut changed = Vec::new();
    for (path, orig) in before {
        if !skip(path) && after.get(path) != Some(orig) {
            changed.push(path.clone());
        }
    }
    for path in after.keys() {
        if !skip(path) && !before.contains_key(path) {
            changed.push(path.clone());
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git_init(dir: &Path) {
        for args in [
            &["init", "-q"][..],
            &["config", "core.autocrlf", "false"],
            &["add", "-A"],
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "init",
            ],
        ] {
            assert!(
                Command::new("git")
                    .args(args)
                    .current_dir(dir)
                    .status()
                    .expect("git")
                    .success()
            );
        }
    }

    fn write_files(root: &Path, items: &[(&str, &str)]) {
        for (rel, body) in items {
            let p = root.join(rel);
            fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            fs::write(p, body).expect("write");
        }
    }

    #[cfg(unix)]
    fn add_unix_links(root: &Path) {
        std::os::unix::fs::symlink("outside", root.join("link.ign")).expect("link");
        fs::create_dir_all(root.join("local/fake-cache")).expect("fake-cache");
        std::os::unix::fs::symlink(
            root.join("tracked.txt"),
            root.join("local/fake-cache/CACHEDIR.TAG"),
        )
        .expect("tag link");
        fs::write(root.join("local/fake-cache/secret"), "s").expect("secret");
        let _sock = std::os::unix::net::UnixListener::bind(root.join("local/sock")).expect("sock");
    }

    fn make_ignored_fixture() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().expect("tempdir");
        let root = d.path().canonicalize().expect("canon");
        write_files(
            &root,
            &[
                (
                    ".gitignore",
                    "/target\n/custom-out\n.env\nbuild\nlocal/\nlink.ign\nsub/keep.ign\nsub/dist/gen.js\nsub/git~1/\n",
                ),
                ("tracked.txt", "ok\n"),
                ("sub/tracked.txt", "t\n"),
                ("sub/dist/tracked.txt", "t\n"),
            ],
        );
        git_init(&root);
        write_files(
            &root,
            &[
                ("target/debug/out", "build"),
                ("custom-out/a", "x"),
                (".env", "K=1"),
                ("build", "user-script"),
                ("local/note.txt", "n"),
                ("local/dist/gen.js", "g"),
                ("local/cached/CACHEDIR.TAG", "Signature"),
                ("local/cached/tmp", "t"),
                ("local/.git/HEAD", "ref"),
                ("sub/keep.ign", "kept"),
                ("sub/dist/gen.js", "skip"),
                ("sub/git~1/HEAD", "ref"),
            ],
        );
        #[cfg(unix)]
        add_unix_links(&root);
        (d, root)
    }

    #[test]
    fn snapshot_protects_user_files_and_skips_build_and_dotgit_dirs() {
        let (_d, root) = make_ignored_fixture();
        let mut env: HashMap<String, String> = std::env::vars().collect();
        env.insert("CARGO_TARGET_DIR".into(), "custom-out".into());
        let snap = snapshot(&root, &env).expect("snapshot");
        for (k, v) in [
            (".env", &b"K=1"[..]),
            ("build", b"user-script"),
            ("local/note.txt", b"n"),
            ("sub/keep.ign", b"kept"),
        ] {
            assert_eq!(snap.get(k), Some(&Entry::Saved(v.to_vec(), false)), "{k}");
        }
        for skipped in [
            "target/debug/out",
            "custom-out/a",
            "local/dist/gen.js",
            "local/cached/tmp",
            "local/.git/HEAD",
            "sub/dist/gen.js",
            "sub/git~1/HEAD",
        ] {
            assert!(!snap.contains_key(skipped), "{skipped}");
        }
        #[cfg(unix)]
        assert_eq!(
            snap.get("local/fake-cache/secret"),
            Some(&Entry::Saved(b"s".to_vec(), false))
        );
        #[cfg(unix)]
        assert_eq!(
            snap.get("link.ign"),
            Some(&Entry::Saved(b"outside".to_vec(), true))
        );
    }

    #[test]
    fn walker_handles_abs_target_dir_and_missing_or_plain_link_paths() {
        let (_d, root) = make_ignored_fixture();
        let mut env: HashMap<String, String> = std::env::vars().collect();
        env.insert(
            "CARGO_TARGET_DIR".into(),
            root.join("custom-out").display().to_string(),
        );
        assert!(
            !snapshot(&root, &env)
                .expect("abs")
                .contains_key("custom-out/a")
        );
        let mut w = Walker {
            root: &root,
            extra_skip: None,
            out: BTreeMap::new(),
        };
        w.collect("does-not-exist").expect("missing");
        #[cfg(unix)]
        w.record_link("tracked.txt", &root.join("tracked.txt"));
        assert!(w.out.is_empty());
    }

    #[test]
    fn diff_detects_edits_deletes_creations_and_respects_skip() {
        let before = BTreeMap::from([
            (".env".into(), Entry::Saved(b"K=1".to_vec(), false)),
            ("gone".into(), Entry::Saved(b"g".to_vec(), false)),
        ]);
        let after = BTreeMap::from([
            (".env".into(), Entry::Saved(b"K=2".to_vec(), false)),
            ("added.ign".into(), Entry::Saved(b"a".to_vec(), false)),
        ]);
        assert_eq!(
            diff(&before, &after, |p| p == ".env"),
            vec!["gone", "added.ign"]
        );
        assert_eq!(
            diff(&before, &after, |_| false),
            vec![".env", "gone", "added.ign"]
        );
    }
}
