// SPDX-License-Identifier: Apache-2.0 AND MIT

//! `PostToolUse` tool-output compression hook ported from
//! `hooks/puritanical-compress-output.js` and `hooks/puritanical-command-filters.js`,
//! calling `puritanical-core` natively with zero WASM overhead.

use crate::hooks::config::{
    Env, MAX_STATE_BYTES, SafeRead, claude_dir, copilot_dir, default_mode, env_non_empty,
    opencode_state_dir, read_flag, safe_atomic_write, safe_read_text, secure_directory,
};
use puritanical_core::compress::{
    bound_for_opencode as core_bound_for_opencode, compress as core_compress,
    contains_credential as core_contains_credential, duplicate_marker as core_duplicate_marker,
    scrub as core_scrub, unsafe_tool_name as core_unsafe_tool_name,
};
use puritanical_core::filters::{
    KIND_LS, filter_command as core_filter_command, kinds_for as core_kinds_for,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub const DEFAULT_MAX_CHARS: usize = 8000;
pub const DEFAULT_HEAD_LINES: usize = 60;
pub const DEFAULT_TAIL_LINES: usize = 40;
pub const SCRUB_MIN: usize = 1024;
pub const MIN_WIN: usize = 64;
pub const DEDUP_MIN: usize = 2048;
pub const DEDUP_SESSION_KEEP: usize = 20;
pub const DEDUP_DIR: &str = "puritanical-dedup";
pub const SPILL_DIR: &str = "puritanical-spill";
pub const SPILL_KEEP: usize = 40;

pub const SAFE_TOOLS: [&str; 7] = [
    "Bash",
    "PowerShell",
    "Agent",
    "WebFetch",
    "WebSearch",
    "Grep",
    "Glob",
];
pub const NEVER_COMPRESS: [&str; 6] = [
    "read",
    "edit",
    "write",
    "multiedit",
    "notebookedit",
    "notebookread",
];
pub const SAFE_TOOLS_COPILOT: [&str; 7] = [
    "bash",
    "powershell",
    "grep",
    "glob",
    "web_fetch",
    "web_search",
    "task",
];
pub const NEVER_COMPRESS_COPILOT: [&str; 5] = ["view", "create", "edit", "str_replace", "insert"];
pub const SAFE_TOOLS_OPENCODE: [&str; 7] = [
    "bash",
    "shell",
    "grep",
    "glob",
    "webfetch",
    "websearch",
    "list",
];
pub const UNSAFE_TOOLS_OPENCODE: [&str; 15] = [
    "read",
    "edit",
    "write",
    "patch",
    "apply_patch",
    "multiedit",
    "notebookedit",
    "notebookread",
    "notebook_write",
    "notebook_edit",
    "create",
    "str_replace",
    "insert",
    "todowrite",
    "todoread",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_chars: usize,
    pub head_lines: usize,
    pub tail_lines: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_chars: DEFAULT_MAX_CHARS,
            head_lines: DEFAULT_HEAD_LINES,
            tail_lines: DEFAULT_TAIL_LINES,
        }
    }
}

/// UTF-16 code-unit length, matching JavaScript `String.prototype.length`.
#[must_use]
pub fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn to_u16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn from_u16(u: &[u16]) -> String {
    String::from_utf16_lossy(u)
}

#[must_use]
pub fn sha256_hex(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{b:02x}"));
    }
    out
}

#[must_use]
pub fn env_tool_list(env: &Env) -> Option<Vec<String>> {
    let raw = env_non_empty(env, "PURITANICAL_COMPRESS_TOOLS")?;
    Some(
        raw.split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
    )
}

#[must_use]
pub fn unsafe_tool_name(name: &str) -> bool {
    core_unsafe_tool_name(&to_u16(name))
}

#[must_use]
pub fn tool_allowed(name: &str, env: &Env) -> bool {
    if name.is_empty() {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    if NEVER_COMPRESS.contains(&lower.as_str()) || unsafe_tool_name(name) {
        return false;
    }
    if let Some(list) = env_tool_list(env) {
        return list.iter().any(|item| item == name);
    }
    SAFE_TOOLS.contains(&name) || name.starts_with("mcp__")
}

#[must_use]
pub fn copilot_tool_allowed(name: &str, env: &Env) -> bool {
    if name.is_empty() {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    if NEVER_COMPRESS_COPILOT.contains(&lower.as_str()) || unsafe_tool_name(name) {
        return false;
    }
    if let Some(list) = env_tool_list(env) {
        return list.iter().any(|item| item == name);
    }
    SAFE_TOOLS_COPILOT.contains(&name)
}

#[must_use]
pub fn opencode_tool_allowed(name: &str, env: &Env) -> bool {
    if name.is_empty() {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    if UNSAFE_TOOLS_OPENCODE.contains(&lower.as_str()) || unsafe_tool_name(name) {
        return false;
    }
    if let Some(list) = env_tool_list(env) {
        return list.iter().any(|item| item == name);
    }
    SAFE_TOOLS_OPENCODE.contains(&lower.as_str())
}

#[must_use]
pub fn is_copilot_payload(payload: &Value) -> bool {
    payload.get("toolName").and_then(Value::as_str).is_some()
        && payload
            .get("toolResult")
            .and_then(|r| r.get("textResultForLlm"))
            .and_then(Value::as_str)
            .is_some()
}

fn env_int(val: Option<&str>, fallback: usize) -> usize {
    let Some(raw) = val else {
        return fallback;
    };
    let s = raw.trim_start();
    let s = s.strip_prefix('+').unwrap_or(s);
    let digits: String = s.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return fallback;
    }
    digits
        .parse::<usize>()
        .ok()
        .filter(|&n| n > 0)
        .unwrap_or(fallback)
}

#[must_use]
pub fn limits_for(env: &Env) -> Limits {
    Limits {
        max_chars: env_int(
            env.get("PURITANICAL_COMPRESS_MAX_CHARS")
                .map(String::as_str),
            DEFAULT_MAX_CHARS,
        ),
        head_lines: env_int(
            env.get("PURITANICAL_COMPRESS_HEAD_LINES")
                .map(String::as_str),
            DEFAULT_HEAD_LINES,
        ),
        tail_lines: env_int(
            env.get("PURITANICAL_COMPRESS_TAIL_LINES")
                .map(String::as_str),
            DEFAULT_TAIL_LINES,
        ),
    }
}

/// Extracts plain text from a Claude Code / Pi `tool_response` value.
#[must_use]
pub fn extract_text(response: &Value) -> Option<String> {
    match response {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Array(items) => {
            let mut parts = Vec::new();
            for item in items {
                let text = item
                    .get("text")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| item.get("content").and_then(extract_text));
                if let Some(t) = text
                    && !t.is_empty()
                {
                    parts.push(t);
                }
            }
            (!parts.is_empty()).then(|| parts.join("\n"))
        }
        Value::Object(map) => {
            let mut parts = Vec::new();
            for key in ["stdout", "stderr", "output", "content", "text", "result"] {
                let Some(val) = map.get(key) else {
                    continue;
                };
                match val {
                    Value::String(s) if !s.is_empty() => parts.push(s.clone()),
                    Value::Object(_) | Value::Array(_) => {
                        if let Some(t) = extract_text(val)
                            && !t.is_empty()
                        {
                            parts.push(t);
                        }
                    }
                    _ => {}
                }
            }
            if !parts.is_empty() {
                return Some(parts.join("\n"));
            }
            serde_json::to_string(response).ok()
        }
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
    }
}

/// Rebuilds `response` in its original JSON shape with `updated` text.
#[must_use]
pub fn rebuild_response(response: &Value, updated: &str) -> Option<Value> {
    match response {
        Value::Null | Value::String(_) => Some(Value::String(updated.to_string())),
        Value::Object(map) => {
            for key in ["stdout", "output", "content", "text", "result"] {
                if map.get(key).is_some_and(Value::is_string) {
                    let mut out = map.clone();
                    out.insert(key.to_string(), Value::String(updated.to_string()));
                    if key == "stdout" && map.get("stderr").is_some_and(Value::is_string) {
                        out.insert("stderr".to_string(), Value::String(String::new()));
                    }
                    return Some(Value::Object(out));
                }
            }
            None
        }
        _ => None,
    }
}

#[must_use]
pub fn command_of(args: Option<&Value>) -> Option<String> {
    let val = args?;
    if let Some(raw) = val.as_str() {
        let parsed: Value = serde_json::from_str(raw).ok()?;
        return parsed
            .get("command")
            .and_then(Value::as_str)
            .map(str::to_string);
    }
    val.get("command")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Checks whether a PowerShell command is safe to classify with the Bash
/// command filter (mirrors `powershellCommand` in `puritanical-compress-output.js`).
#[must_use]
pub fn powershell_command(command: &str) -> Option<&str> {
    if command
        .bytes()
        .any(|b| b != b'\t' && !(0x20..=0x7E).contains(&b))
    {
        return None;
    }
    if command.bytes().any(|b| {
        matches!(
            b,
            b'`' | b'#' | b'@' | b'(' | b')' | b'{' | b'}' | b'<' | b','
        )
    }) || command.contains("\\\"")
        || command.contains("--%")
    {
        return None;
    }
    let stripped = command
        .replace("&&", "")
        .replace("||", "")
        .replace(">&", "");
    if stripped.contains('&') || stripped.contains('|') {
        return None;
    }
    if has_bash_prefix(command) {
        return None;
    }
    let kinds = core_kinds_for(&to_u16(command));
    (kinds & KIND_LS == 0).then_some(command)
}

fn has_bash_prefix(cmd: &str) -> bool {
    let bytes = cmd.as_bytes();
    let mut i = 0;
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if starts_with_env_assign(&bytes[i..]) || starts_with_runner_word(&bytes[i..]) {
            return true;
        }
        let Some(rel) = bytes[i..]
            .iter()
            .position(|&b| matches!(b, b';' | b'&' | b'|'))
        else {
            return false;
        };
        i += rel + 1;
    }
}

fn starts_with_env_assign(bytes: &[u8]) -> bool {
    let Some(&first) = bytes.first() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return false;
    }
    let mut j = 1;
    while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
        j += 1;
    }
    bytes.get(j) == Some(&b'=')
}

fn starts_with_runner_word(bytes: &[u8]) -> bool {
    for word in [
        b"env".as_slice(),
        b"sudo",
        b"time",
        b"command",
        b"exec",
        b"nice",
    ] {
        if bytes.starts_with(word) && bytes.get(word.len()).is_some_and(u8::is_ascii_whitespace) {
            return true;
        }
    }
    false
}

fn current_username(env: &Env) -> Option<Vec<u16>> {
    env_non_empty(env, "USER")
        .or_else(|| env_non_empty(env, "USERNAME"))
        .map(to_u16)
}

fn command_filter(command: Option<&str>, text_u16: &[u16], env: &Env) -> Option<Vec<u16>> {
    if env.get("PURITANICAL_COMPRESS_FILTERS").map(String::as_str) == Some("0") {
        return None;
    }
    let cmd = command?.trim();
    if cmd.is_empty() || text_u16.is_empty() {
        return None;
    }
    let me = current_username(env);
    core_filter_command(&to_u16(cmd), text_u16, me.as_deref())
}

fn mtime_nanos(meta: &fs::Metadata) -> u128 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos())
}

fn prune_dedup_sessions(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, u128)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let hex = name.strip_suffix(".json")?;
            if hex.len() != 64 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                return None;
            }
            let p = e.path();
            let st = fs::symlink_metadata(&p).ok()?;
            (st.is_file() || st.file_type().is_symlink()).then(|| (p, mtime_nanos(&st)))
        })
        .collect();
    files.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for (p, _) in files.into_iter().skip(DEDUP_SESSION_KEEP) {
        let _ = fs::remove_file(p);
    }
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
        SafeRead::Ok(raw) => serde_json::from_str::<Value>(&raw).ok(),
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
    if env.get("PURITANICAL_COMPRESS_DEDUP").map(String::as_str) == Some("0") {
        return None;
    }
    let sid = session_id.filter(|s| !s.is_empty())?;
    let text_u16 = to_u16(text);
    if text_u16.len() < DEDUP_MIN {
        return None;
    }
    let (dir, file) = dedup_file(state_dir, sid, per_session)?;
    let mut tools = load_session_tools(&file, sid)?;
    let dup = record_tool_hash(&mut tools, tool_name, &sha256_hex(text), tool_use_id);
    let serialized = serde_json::to_string(&json!({
        "session": sid,
        "tools": Value::Object(tools),
    }))
    .ok()?;
    if !safe_atomic_write(&file, &serialized, Some(state_dir)) {
        return None;
    }
    if per_session {
        prune_dedup_sessions(&dir);
    }
    dup.then(|| from_u16(&core_duplicate_marker(&to_u16(tool_name), &text_u16, false)))
}

fn prune_spill(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, u128)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            if !name.ends_with(".txt") {
                return None;
            }
            let p = e.path();
            let st = fs::symlink_metadata(&p).ok()?;
            (st.is_file() && !st.file_type().is_symlink()).then(|| (p, mtime_nanos(&st)))
        })
        .collect();
    files.sort_by_key(|a| std::cmp::Reverse(a.1));
    for (p, _) in files.into_iter().skip(SPILL_KEEP) {
        let _ = fs::remove_file(p);
    }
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
    if env.get("PURITANICAL_COMPRESS_SPILL").map(String::as_str) == Some("0")
        || core_contains_credential(text_u16)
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
    let file = dir.join(format!("{safe_tool}-{}.txt", &hash[..12]));
    match fs::symlink_metadata(&file) {
        Ok(st) if !st.file_type().is_symlink() && st.is_file() => {}
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && safe_atomic_write(&file, text, Some(state_dir)) => {}
        _ => return None,
    }
    prune_spill(&dir);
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

/// Applies command filter, scrub and elision to `text`, returning `None` when
/// there is no meaningful saving.
#[must_use]
pub fn transform(
    text: &str,
    limits: Limits,
    tool_name: Option<&str>,
    state_dir: Option<&Path>,
    command: Option<&str>,
    env: &Env,
) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    let orig_u16 = to_u16(text);
    let shell_cmd = match (tool_name, command) {
        (Some(t), Some(c)) if t.eq_ignore_ascii_case("powershell") => powershell_command(c),
        (_, c) => c,
    };
    let filtered_u16 = command_filter(shell_cmd, &orig_u16, env).filter(|f| !f.is_empty());
    let mut cur = filtered_u16.unwrap_or_else(|| orig_u16.clone());
    if cur == orig_u16 && orig_u16.len() <= SCRUB_MIN {
        return None;
    }
    let filtered = cur.len() < orig_u16.len();
    if cur.len() > SCRUB_MIN
        && env.get("PURITANICAL_COMPRESS_SCRUB").map(String::as_str) != Some("0")
    {
        cur = core_scrub(&cur);
    }
    if cur.len() > limits.max_chars {
        let spill_path = match (tool_name, state_dir) {
            (Some(t), Some(dir)) if !t.is_empty() => {
                spill(text, &orig_u16, t, dir, env).map(|p| to_u16(&p.to_string_lossy()))
            }
            _ => None,
        };
        cur = core_compress(
            &cur,
            limits.max_chars,
            limits.head_lines,
            limits.tail_lines,
            spill_path.as_deref(),
        )
        .unwrap_or(cur);
    }
    let saved = orig_u16.len().saturating_sub(cur.len());
    (saved >= MIN_WIN || (filtered && cur.len() < orig_u16.len())).then(|| from_u16(&cur))
}

fn opencode_scrub_and_elide(
    mut cur: Vec<u16>,
    limits: Limits,
    spill_u16: Option<&[u16]>,
    env: &Env,
) -> Vec<u16> {
    if cur.len() > SCRUB_MIN
        && env.get("PURITANICAL_COMPRESS_SCRUB").map(String::as_str) != Some("0")
    {
        cur = core_scrub(&cur);
    }
    let line_count = cur.iter().filter(|&&u| u == 0x000A).count() + 1;
    if cur.len() > limits.max_chars
        && line_count > limits.head_lines + limits.tail_lines
        && let Some(elided) = core_compress(
            &cur,
            limits.max_chars,
            limits.head_lines,
            limits.tail_lines,
            spill_u16,
        )
    {
        cur = elided;
    }
    cur
}

/// Runs the `OpenCode` compression pipeline with final bounding to `max_chars`.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn compress_for_opencode(
    tool_name: &str,
    text: &str,
    mode: &str,
    session_id: Option<&str>,
    call_id: Option<&str>,
    command: Option<&str>,
    state_dir_override: Option<&Path>,
    env: &Env,
) -> Option<String> {
    if mode == "off"
        || env.get("PURITANICAL_COMPRESS").map(String::as_str) == Some("0")
        || !opencode_tool_allowed(tool_name, env)
        || text.is_empty()
    {
        return None;
    }
    let state_dir =
        state_dir_override.map_or_else(|| opencode_state_dir(env, None), Path::to_path_buf);
    let limits = limits_for(env);
    let orig_u16 = to_u16(text);
    if let Some(dup) = dedup_check(tool_name, text, session_id, call_id, &state_dir, true, env) {
        let dup_u16 = to_u16(&dup);
        if dup_u16.len() < orig_u16.len() {
            return Some(
                core_bound_for_opencode(&dup_u16, None, limits.max_chars)
                    .map_or(dup, |b| from_u16(&b)),
            );
        }
    }
    let filtered = command_filter(command, &orig_u16, env).filter(|f| !f.is_empty());
    if filtered.is_none() && orig_u16.len() <= SCRUB_MIN && orig_u16.len() <= limits.max_chars {
        return None;
    }
    let spill_u16 = (orig_u16.len() > limits.max_chars && !tool_name.is_empty())
        .then(|| spill(text, &orig_u16, tool_name, &state_dir, env))
        .flatten()
        .map(|p| to_u16(&p.to_string_lossy()));
    let cur = opencode_scrub_and_elide(
        filtered.unwrap_or_else(|| orig_u16.clone()),
        limits,
        spill_u16.as_deref(),
        env,
    );
    let bounded =
        core_bound_for_opencode(&cur, spill_u16.as_deref(), limits.max_chars).unwrap_or(cur);
    if orig_u16.len() > limits.max_chars {
        return Some(from_u16(&bounded));
    }
    (orig_u16.len().saturating_sub(bounded.len()) >= MIN_WIN).then(|| from_u16(&bounded))
}

fn copilot_fields(payload: &Value) -> Option<(&str, &str)> {
    let tool_name = payload.get("toolName").and_then(Value::as_str)?;
    let text = payload
        .get("toolResult")
        .and_then(|r| r.get("textResultForLlm"))
        .and_then(Value::as_str)?;
    Some((tool_name, text))
}

fn process_copilot_payload(
    payload: &Value,
    tool_name: &str,
    text: &str,
    env: &Env,
) -> Option<String> {
    if !copilot_tool_allowed(tool_name, env) || text.is_empty() {
        return None;
    }
    let dir = copilot_dir(env);
    let sid = payload.get("sessionId").and_then(Value::as_str);
    if let Some(dup) = dedup_check(tool_name, text, sid, None, &dir, false, env)
        && utf16_len(&dup) < utf16_len(text)
    {
        return Some(dup);
    }
    let cmd = command_of(payload.get("toolArgs"));
    transform(
        text,
        limits_for(env),
        Some(tool_name),
        Some(&dir),
        cmd.as_deref(),
        env,
    )
}

/// Full `PostToolUse` payload pipeline returning replacement text or `None`.
#[must_use]
pub fn process_payload(payload: &Value, mode: Option<&str>, env: &Env) -> Option<String> {
    if !payload.is_object() {
        return None;
    }
    let active = mode?;
    if active == "off" || env.get("PURITANICAL_COMPRESS").map(String::as_str) == Some("0") {
        return None;
    }
    if let Some((tool_name, text)) = copilot_fields(payload) {
        return process_copilot_payload(payload, tool_name, text, env);
    }
    let tool_name = payload.get("tool_name").and_then(Value::as_str)?;
    if !tool_allowed(tool_name, env) {
        return None;
    }
    let response = payload
        .get("tool_response")
        .filter(|v| !v.is_null())
        .or_else(|| payload.get("tool_output"))?;
    let text = extract_text(response)?;
    if text.is_empty() {
        return None;
    }
    let dir = claude_dir(env);
    let sid = payload.get("session_id").and_then(Value::as_str);
    let call_id = payload.get("tool_use_id").and_then(Value::as_str);
    if let Some(dup) = dedup_check(tool_name, &text, sid, call_id, &dir, false, env)
        && utf16_len(&dup) < utf16_len(&text)
    {
        return Some(dup);
    }
    let cmd = command_of(payload.get("tool_input"));
    transform(
        &text,
        limits_for(env),
        Some(tool_name),
        Some(&dir),
        cmd.as_deref(),
        env,
    )
}

/// Executes the `compress-output` hook over raw stdin text, returning the JSON
/// stdout string to emit (or `None` to pass the original output through).
#[must_use]
pub fn handle_hook_stdin(input: &str, env: &Env) -> Option<String> {
    let body = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let payload: Value = serde_json::from_str(body).ok()?;
    let copilot = is_copilot_payload(&payload);
    let mode = if copilot {
        Some(default_mode(env))
    } else {
        read_flag(&claude_dir(env).join(".puritanical-active"))
    };
    let updated = process_payload(&payload, mode, env)?;
    if copilot {
        let tr = payload.get("toolResult")?;
        let orig = tr.get("textResultForLlm")?.as_str()?;
        record_savings(
            utf16_len(orig).saturating_sub(utf16_len(&updated)),
            &copilot_dir(env),
        );
        let result_type = tr
            .get("resultType")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("success");
        return serde_json::to_string(&json!({
            "modifiedResult": {
                "resultType": result_type,
                "textResultForLlm": updated,
            }
        }))
        .ok();
    }
    let response = payload
        .get("tool_response")
        .filter(|v| !v.is_null())
        .or_else(|| payload.get("tool_output"))?;
    let rebuilt = rebuild_response(response, &updated)?;
    let orig = extract_text(response)?;
    record_savings(
        utf16_len(&orig).saturating_sub(utf16_len(&updated)),
        &claude_dir(env),
    );
    serde_json::to_string(&json!({
        "hookSpecificOutput": {
            "hookEventName": "PostToolUse",
            "updatedToolOutput": rebuilt,
        }
    }))
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prune_helpers_ignore_missing_directories() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nope");
        prune_dedup_sessions(&missing);
        prune_spill(&missing);
    }
}
