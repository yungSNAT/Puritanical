// SPDX-License-Identifier: Apache-2.0 AND MIT

//! State persistence for the `compress-output` hook: session deduplication,
//! recovery spill files and savings ledger.

use crate::hooks::config::{
    Env, MAX_STATE_BYTES, SafeRead, env_get, is_link, remove_files_in_secure_dir,
    safe_atomic_write, safe_read_text, secure_directory,
};
use crate::js;
use puritanical_core::compress::{
    contains_credential as core_contains_credential, duplicate_marker as core_duplicate_marker,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEDUP_MIN: usize = 2048;
pub const DEDUP_SESSION_KEEP: usize = 20;
pub const DEDUP_DIR: &str = "puritanical-dedup";
pub const SPILL_DIR: &str = "puritanical-spill";
pub const SPILL_KEEP: usize = 40;
pub const SPILL_MAX_AGE_MS: u64 = 24 * 60 * 60 * 1000;
pub const SPILL_MAX_BYTES: u64 = 16 * 1024 * 1024;

#[must_use]
pub fn sha256_hex(text: &str) -> String {
    let lossy = js::lossy(text);
    let digest = Sha256::digest(lossy.as_bytes());
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{b:02x}"));
    }
    out
}

fn mtime_nanos(meta: &fs::Metadata) -> u128 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos())
}

fn prune_dedup_sessions(dir: &Path, root: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(String, u128)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let hex = name.strip_suffix(".json")?;
            if hex.len() != 64 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                return None;
            }
            let st = fs::symlink_metadata(e.path()).ok()?;
            (st.is_file() || st.file_type().is_symlink()).then(|| (name, mtime_nanos(&st)))
        })
        .collect();
    files.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let drop_names: Vec<String> = files
        .into_iter()
        .skip(DEDUP_SESSION_KEEP)
        .map(|(n, _)| n)
        .collect();
    remove_files_in_secure_dir(dir, root, &drop_names);
}

fn record_tool_hash(
    tools: &mut Map<String, Value>,
    tool_name: &str,
    hash: &str,
    tool_use_id: Option<&str>,
) -> bool {
    let (prev_hash, prev_id) = match tools.get(tool_name) {
        Some(Value::Object(rec)) => (
            rec.get("hash").and_then(Value::as_str).map(str::to_string),
            rec.get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        ),
        Some(Value::String(s)) => (Some(s.clone()), None),
        _ => (None, None),
    };
    let same_call =
        matches!((tool_use_id, prev_id.as_deref()), (Some(a), Some(b)) if !a.is_empty() && a == b);
    let next_id = tool_use_id
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or(prev_id)
        .map_or(Value::Null, Value::String);
    tools.insert(
        tool_name.to_string(),
        json!({ "hash": hash, "id": next_id }),
    );
    prev_hash.as_deref() == Some(hash) && !same_call
}

fn dedup_file(state_dir: &Path, sid: &str, per_session: bool) -> Option<(PathBuf, PathBuf)> {
    if per_session {
        let dir = state_dir.join(DEDUP_DIR);
        if !secure_directory(&dir, Some(state_dir)) {
            return None;
        }
        let file = dir.join(format!("{}.json", sha256_hex(sid)));
        return Some((dir, file));
    }
    let dir = state_dir.to_path_buf();
    let file = dir.join(".puritanical-compress-last.json");
    Some((dir, file))
}

fn load_session_tools(file: &Path, sid: &str) -> Option<Map<String, Value>> {
    let loaded = match safe_read_text(file, MAX_STATE_BYTES) {
        SafeRead::Ok(raw) => js::parse_json_keep_lone(&raw),
        SafeRead::Missing => None,
        SafeRead::Unsafe => return None,
    };
    let tools = match loaded {
        Some(Value::Object(mut obj)) if obj.get("session").and_then(Value::as_str) == Some(sid) => {
            match obj.remove("tools") {
                Some(Value::Object(map)) => map,
                _ => Map::new(),
            }
        }
        _ => Map::new(),
    };
    Some(tools)
}

fn save_session_tools(file: &Path, sid: &str, tools: Map<String, Value>, root: &Path) -> bool {
    let state = json!({ "session": sid, "tools": Value::Object(tools) });
    safe_atomic_write(file, &js::stringify(&state, 0), Some(root))
}

/// Checks whether `text` repeats the previous result for `tool_name` in `session_id`.
#[must_use]
pub fn dedup_check(
    tool_name: &str,
    text: &str,
    session_id: Option<&str>,
    tool_use_id: Option<&str>,
    state_dir: &Path,
    per_session: bool,
    env: &Env,
) -> Option<String> {
    if env_get(env, "PURITANICAL_COMPRESS_DEDUP") == Some("0") {
        return None;
    }
    let sid = session_id.filter(|s| !s.is_empty())?;
    let text_u16: Vec<u16> = js::units(text).collect();
    if text_u16.len() < DEDUP_MIN {
        return None;
    }
    let (dir, file) = dedup_file(state_dir, sid, per_session)?;
    let mut tools = load_session_tools(&file, sid)?;
    let dup = record_tool_hash(&mut tools, tool_name, &sha256_hex(text), tool_use_id);
    if !save_session_tools(&file, sid, tools, state_dir) {
        return None;
    }
    if per_session {
        prune_dedup_sessions(&dir, state_dir);
    }
    let tool_u16: Vec<u16> = js::units(tool_name).collect();
    dup.then(|| js::from_utf16_keep_lone(&core_duplicate_marker(&tool_u16, &text_u16, false)))
}

/// Forgets the previous result for `tool_name` unless `text` equals it. A result
/// that cannot repeat is still the previous one, so it ends an earlier repeat.
pub(super) fn dedup_forget_other(
    tool_name: &str,
    text: &str,
    session_id: Option<&str>,
    state_dir: &Path,
    per_session: bool,
    env: &Env,
) {
    if env_get(env, "PURITANICAL_COMPRESS_DEDUP") == Some("0") || js::len(text) < DEDUP_MIN {
        return;
    }
    if let Some(sid) = session_id.filter(|s| !s.is_empty())
        && let Some((_, file)) = dedup_file(state_dir, sid, per_session)
        && let Some(mut tools) = load_session_tools(&file, sid)
        && let Some(previous) = tools.get(tool_name)
        && previous.get("hash").unwrap_or(previous) != sha256_hex(text).as_str()
    {
        tools.remove(tool_name);
        save_session_tools(&file, sid, tools, state_dir);
    }
}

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
    for entry in entries.filter_map(Result::ok) {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let is_txt = name.ends_with(".txt");
        let is_sess = !is_txt && is_session_spill_name(&name);
        if !is_txt && !is_sess {
            continue;
        }
        let p = entry.path();
        let Ok(st) = fs::symlink_metadata(&p) else {
            continue;
        };
        if is_link(&p) || !st.is_file() {
            continue;
        }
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
            if let Ok(entries) = fs::read_dir(&dir) {
                for entry in entries.filter_map(Result::ok) {
                    if let Ok(name) = entry.file_name().into_string()
                        && is_session_spill_name(&name)
                    {
                        for item in read_session_spill_list(&entry.path()) {
                            referenced.insert(item);
                        }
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

/// Updates `<state_dir>/.puritanical-compress-stats.json` atomically.
pub fn record_savings(saved: usize, state_dir: &Path) {
    if !secure_directory(state_dir, Some(state_dir)) {
        return;
    }
    let file = state_dir.join(".puritanical-compress-stats.json");
    let current = match safe_read_text(&file, MAX_STATE_BYTES) {
        SafeRead::Ok(raw) => Some(raw),
        SafeRead::Missing => None,
        SafeRead::Unsafe => return,
    };
    let (mut saved_chars, mut events) = (0u64, 0u64);
    if let Some(raw) = current
        && let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&raw)
        && let (Some(sc), Some(ev)) = (
            obj.get("savedChars").and_then(Value::as_u64),
            obj.get("events").and_then(Value::as_u64),
        )
    {
        saved_chars = sc;
        events = ev;
    }
    saved_chars = saved_chars.saturating_add(saved as u64);
    events = events.saturating_add(1);
    let payload = json!({ "savedChars": saved_chars, "events": events });
    let _ = safe_atomic_write(&file, &payload.to_string(), Some(state_dir));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prune_helpers_ignore_missing_directories() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nope");
        prune_dedup_sessions(&missing, dir.path());
        prune_spill(&missing, dir.path(), None, None);
        clear_session_spills(&missing, Some("s1"));
    }
}
