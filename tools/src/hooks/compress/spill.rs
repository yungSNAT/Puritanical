// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Spill file persistence, retention pruning and session-end clean-up for
//! `compress-output`.

use super::state::{mtime_nanos, sha256_hex};
use crate::hooks::config::{
    Env, MAX_STATE_BYTES, SafeRead, env_get, is_link, remove_files_in_secure_dir,
    safe_atomic_write, safe_read_text, secure_directory,
};
use crate::js;
use puritanical_core::compress::contains_credential as core_contains_credential;
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const SPILL_DIR: &str = "puritanical-spill";
pub const SPILL_KEEP: usize = 40;
pub const SPILL_MAX_AGE_MS: u64 = 86_400_000;
pub const SPILL_MAX_BYTES: u64 = 16_777_216;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

fn mtime_ms(meta: &fs::Metadata) -> u64 {
    u64::try_from(mtime_nanos(meta) / 1_000_000).unwrap_or(u64::MAX)
}

fn is_hex_lower(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_valid_spill_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".txt") else {
        return false;
    };
    let Some((prefix, hash)) = stem.rsplit_once('-') else {
        return false;
    };
    !prefix.is_empty()
        && prefix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        && is_hex_lower(hash, 12)
}

fn is_session_spill_name(name: &str) -> bool {
    name.strip_prefix(".session-")
        .and_then(|s| s.strip_suffix(".json"))
        .is_some_and(|h| is_hex_lower(h, 12))
}

fn session_spill_file_name(session_id: &str) -> String {
    format!(".session-{}.json", &sha256_hex(session_id)[..12])
}

fn read_session_spill_list(path: &Path) -> Vec<String> {
    let SafeRead::Ok(raw) = safe_read_text(path, MAX_STATE_BYTES) else {
        return Vec::new();
    };
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    items
        .into_iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .filter(|n| is_valid_spill_name(n))
        .collect()
}

fn record_session_spill(
    dir: &Path,
    root: &Path,
    session_id: Option<&str>,
    file_name: &str,
) -> Option<String> {
    let sid = session_id.filter(|s| !s.is_empty())?;
    let session_file = session_spill_file_name(sid);
    let path = dir.join(&session_file);
    let mut list = read_session_spill_list(&path);
    if !list.iter().any(|n| n == file_name) {
        list.push(file_name.to_string());
        list.sort();
    }
    let body = serde_json::to_string(&list).ok()?;
    safe_atomic_write(&path, &body, Some(root)).then_some(session_file)
}

struct SpillEntry {
    name: String,
    mtime_nanos: u128,
    mtime_ms: u64,
    size: u64,
}

struct SpillScan {
    texts: Vec<SpillEntry>,
    sessions: Vec<(String, PathBuf, u64)>,
    kept_count: usize,
    kept_bytes: u64,
    kept_names: HashSet<String>,
}

fn scan_spill_dir(dir: &Path, keep: Option<&str>) -> Option<SpillScan> {
    let entries = fs::read_dir(dir).ok()?;
    let mut scan = SpillScan {
        texts: Vec::new(),
        sessions: Vec::new(),
        kept_count: 0,
        kept_bytes: 0,
        kept_names: HashSet::new(),
    };
    for (name, p) in entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok().map(|n| (n, e.path())))
    {
        let is_txt = name.ends_with(".txt");
        let is_sess = is_session_spill_name(&name);
        if !is_txt && !is_sess {
            continue;
        }
        let Some(st) = fs::symlink_metadata(&p)
            .ok()
            .filter(|s| !is_link(&p) && s.is_file())
        else {
            continue;
        };
        if is_sess {
            scan.sessions.push((name, p, mtime_ms(&st)));
        } else if keep == Some(name.as_str()) {
            scan.kept_count += 1;
            scan.kept_bytes = scan.kept_bytes.saturating_add(st.len());
            scan.kept_names.insert(name);
        } else {
            scan.texts.push(SpillEntry {
                name,
                mtime_nanos: mtime_nanos(&st),
                mtime_ms: mtime_ms(&st),
                size: st.len(),
            });
        }
    }
    Some(scan)
}

/// Retention limits for [`prune_spill_with`].
#[derive(Debug, Clone, Copy)]
pub struct SpillBudget {
    pub current_ms: u64,
    pub max_age_ms: u64,
    pub max_bytes: u64,
    pub max_count: usize,
}

/// Bounds `<state_dir>/puritanical-spill/` by age, total byte size and count,
/// always retaining `keep` (the just-written file) and removing stale session indexes.
pub fn prune_spill_with(
    dir: &Path,
    root: &Path,
    keep: Option<&str>,
    keep_session: Option<&str>,
    budget: SpillBudget,
) {
    let Some(mut scan) = scan_spill_dir(dir, keep) else {
        return;
    };
    scan.texts.sort_by(|a, b| {
        b.mtime_nanos
            .cmp(&a.mtime_nanos)
            .then_with(|| a.name.cmp(&b.name))
    });
    let mut drop_names = Vec::new();
    for f in scan.texts {
        let expired = budget.current_ms.saturating_sub(f.mtime_ms) > budget.max_age_ms;
        if !expired
            && scan.kept_count < budget.max_count
            && scan.kept_bytes.saturating_add(f.size) <= budget.max_bytes
        {
            scan.kept_count += 1;
            scan.kept_bytes = scan.kept_bytes.saturating_add(f.size);
            scan.kept_names.insert(f.name);
        } else {
            drop_names.push(f.name);
        }
    }
    for (name, p, t_ms) in scan.sessions {
        if keep_session == Some(name.as_str()) {
            continue;
        }
        let stale = budget.current_ms.saturating_sub(t_ms) > budget.max_age_ms
            || !read_session_spill_list(&p)
                .iter()
                .any(|n| scan.kept_names.contains(n));
        if stale {
            drop_names.push(name);
        }
    }
    remove_files_in_secure_dir(dir, root, &drop_names);
}

fn prune_spill(dir: &Path, root: &Path, keep: Option<&str>, keep_session: Option<&str>) {
    prune_spill_with(
        dir,
        root,
        keep,
        keep_session,
        SpillBudget {
            current_ms: now_ms(),
            max_age_ms: SPILL_MAX_AGE_MS,
            max_bytes: SPILL_MAX_BYTES,
            max_count: SPILL_KEEP,
        },
    );
}

/// Removes spill files owned exclusively by `session_id` and prunes expired or
/// over-budget spills without creating `puritanical-spill/` if absent.
pub fn clear_session_spills(state_dir: &Path, session_id: Option<&str>) {
    let dir = state_dir.join(SPILL_DIR);
    if fs::symlink_metadata(&dir).is_err() || !secure_directory(&dir, Some(state_dir)) {
        return;
    }
    if let Some(sid) = session_id.filter(|s| !s.is_empty()) {
        let target_name = session_spill_file_name(sid);
        let target_path = dir.join(&target_name);
        let owned = read_session_spill_list(&target_path);
        remove_files_in_secure_dir(&dir, state_dir, &[target_name]);
        if !owned.is_empty() {
            let mut referenced = HashSet::new();
            for entry in fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
            {
                if let Ok(name) = entry.file_name().into_string()
                    && is_session_spill_name(&name)
                {
                    for item in read_session_spill_list(&entry.path()) {
                        referenced.insert(item);
                    }
                }
            }
            let drop_owned: Vec<String> = owned
                .into_iter()
                .filter(|n| !referenced.contains(n))
                .collect();
            remove_files_in_secure_dir(&dir, state_dir, &drop_owned);
        }
    }
    prune_spill(&dir, state_dir, None, None);
}

/// Spills `text` to `<state_dir>/puritanical-spill/<tool>-<hash12>.txt` unless
/// spilling is disabled or `text` contains a credential.
#[must_use]
pub fn spill(
    text: &str,
    text_u16: &[u16],
    tool_name: &str,
    state_dir: &Path,
    env: &Env,
) -> Option<PathBuf> {
    spill_for_session(text, text_u16, tool_name, state_dir, None, env)
}

/// Spills `text` and records ownership for `session_id` so session-end clean-up
/// can remove files owned solely by that session.
#[must_use]
pub fn spill_for_session(
    text: &str,
    text_u16: &[u16],
    tool_name: &str,
    state_dir: &Path,
    session_id: Option<&str>,
    env: &Env,
) -> Option<PathBuf> {
    if env_get(env, "PURITANICAL_COMPRESS_SPILL") == Some("0") || core_contains_credential(text_u16)
    {
        return None;
    }
    let dir = state_dir.join(SPILL_DIR);
    if !secure_directory(&dir, Some(state_dir)) {
        return None;
    }
    let hash = sha256_hex(text);
    let safe_tool: String = tool_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    let safe_tool = if safe_tool.is_empty() {
        "tool"
    } else {
        &safe_tool
    };
    let file_name = format!("{safe_tool}-{}.txt", &hash[..12]);
    let file = dir.join(&file_name);
    let lossy = js::lossy(text);
    match fs::symlink_metadata(&file) {
        Ok(st) if !is_link(&file) && st.is_file() => {}
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && safe_atomic_write(&file, &lossy, Some(state_dir)) => {}
        _ => return None,
    }
    let keep_session = record_session_spill(&dir, state_dir, session_id, &file_name);
    prune_spill(&dir, state_dir, Some(&file_name), keep_session.as_deref());
    Some(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn spill_helpers_ignore_missing_directories() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nope");
        prune_spill(&missing, dir.path(), None, None);
        clear_session_spills(&missing, Some("s1"));
    }

    #[test]
    fn spill_name_and_time_validators_cover_boundaries() {
        assert_eq!(SPILL_MAX_AGE_MS, 86_400_000);
        assert_eq!(SPILL_MAX_BYTES, 16_777_216);
        assert!(now_ms() > 1_700_000_000_000);

        assert!(is_hex_lower("0123456789af", 12));
        assert!(!is_hex_lower("0123456789af", 11));
        assert!(!is_hex_lower("0123456789AF", 12));
        assert!(!is_hex_lower("0123456789ag", 12));

        assert!(is_valid_spill_name("Bash-0123456789ab.txt"));
        assert!(is_valid_spill_name("my_tool-0123456789ab.txt"));
        assert!(is_valid_spill_name("my-tool-0123456789ab.txt"));
        assert!(!is_valid_spill_name("-0123456789ab.txt"));
        assert!(!is_valid_spill_name("bad/x-0123456789ab.txt"));
        assert!(!is_valid_spill_name("Bash-0123456789AB.txt"));
        assert!(!is_valid_spill_name("Bash-0123456789ab.log"));
        assert!(!is_valid_spill_name("Bash0123456789ab.txt"));

        assert!(is_session_spill_name(".session-0123456789ab.json"));
        assert!(!is_session_spill_name("unrelated.json"));
        assert!(!is_session_spill_name(".session-0123456789AB.json"));
    }

    #[test]
    fn spill_record_deduplicates_and_scan_ignores_non_files() {
        let dir = tempfile::tempdir().unwrap();
        let sdir = dir.path().join(SPILL_DIR);
        fs::create_dir(&sdir).unwrap();

        let sfile =
            record_session_spill(&sdir, dir.path(), Some("s1"), "a-0123456789ab.txt").unwrap();
        assert_eq!(
            record_session_spill(&sdir, dir.path(), Some("s1"), "a-0123456789ab.txt").as_deref(),
            Some(sfile.as_str())
        );
        record_session_spill(&sdir, dir.path(), Some("s1"), "b-0123456789ab.txt").unwrap();
        assert_eq!(
            read_session_spill_list(&sdir.join(&sfile)),
            vec!["a-0123456789ab.txt", "b-0123456789ab.txt"]
        );

        fs::write(sdir.join("a-0123456789ab.txt"), "payload").unwrap();
        fs::write(sdir.join("unrelated.json"), "{}").unwrap();
        fs::create_dir(sdir.join("dir-0123456789ab.txt")).unwrap();

        let scan = scan_spill_dir(&sdir, None).unwrap();
        assert_eq!(scan.texts.len(), 1);
        assert_eq!(scan.texts[0].name, "a-0123456789ab.txt");
        assert_eq!(scan.sessions.len(), 1);
    }

    #[test]
    fn spill_age_boundaries_are_exact_and_real_clock_expires_old_files() {
        let dir = tempfile::tempdir().unwrap();
        let sdir = dir.path().join(SPILL_DIR);
        fs::create_dir(&sdir).unwrap();
        let sfile =
            record_session_spill(&sdir, dir.path(), Some("s1"), "a-0123456789ab.txt").unwrap();
        let sess_path = sdir.join(&sfile);
        let txt_path = sdir.join("a-0123456789ab.txt");
        let unrelated = sdir.join("unrelated.json");
        fs::write(&txt_path, "payload").unwrap();
        fs::write(&unrelated, "{}").unwrap();

        let old_time = SystemTime::now() - Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(&sess_path)
            .unwrap()
            .set_modified(old_time)
            .unwrap();
        let sess_ms = mtime_ms(&fs::metadata(&sess_path).unwrap());
        let txt_ms = mtime_ms(&fs::metadata(&txt_path).unwrap());
        assert!(txt_ms > sess_ms);

        let budget = |current_ms| SpillBudget {
            current_ms,
            max_age_ms: 5_000,
            max_bytes: SPILL_MAX_BYTES,
            max_count: SPILL_KEEP,
        };
        prune_spill_with(&sdir, dir.path(), None, None, budget(sess_ms + 5_000));
        assert!(txt_path.exists() && sess_path.exists() && unrelated.exists());

        prune_spill_with(&sdir, dir.path(), None, None, budget(sess_ms + 5_001));
        assert!(txt_path.exists() && !sess_path.exists());

        prune_spill_with(&sdir, dir.path(), None, None, budget(txt_ms + 5_000));
        assert!(txt_path.exists());

        fs::File::options()
            .write(true)
            .open(&txt_path)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_000))
            .unwrap();
        clear_session_spills(dir.path(), None);
        assert!(!txt_path.exists());
    }
}
