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
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub const DEDUP_MIN: usize = 2048;
pub const DEDUP_SESSION_KEEP: usize = 20;
pub const DEDUP_DIR: &str = "puritanical-dedup";
pub const SPILL_DIR: &str = "puritanical-spill";
pub const SPILL_KEEP: usize = 40;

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

fn prune_spill(dir: &Path, root: &Path, keep: Option<&str>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(String, u128)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            if !name.ends_with(".txt") || keep == Some(name.as_str()) {
                return None;
            }
            let p = e.path();
            let st = fs::symlink_metadata(&p).ok()?;
            (!is_link(&p) && st.is_file()).then(|| (name, mtime_nanos(&st)))
        })
        .collect();
    files.sort_by_key(|a| std::cmp::Reverse(a.1));
    let retain = SPILL_KEEP.saturating_sub(usize::from(keep.is_some()));
    let drop_names: Vec<String> = files.into_iter().skip(retain).map(|(n, _)| n).collect();
    remove_files_in_secure_dir(dir, root, &drop_names);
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
    prune_spill(&dir, state_dir, Some(&file_name));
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
        prune_spill(&missing, dir.path(), None);
    }
}
