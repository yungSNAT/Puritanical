// SPDX-License-Identifier: Apache-2.0 AND MIT

//! `PostToolUse` tool-output compression hook ported from
//! `hooks/puritanical-compress-output.js` and `hooks/puritanical-command-filters.js`,
//! calling `puritanical-core` natively with zero WASM overhead.

mod parse;
mod state;

pub use parse::{command_of, extract_text, powershell_command, rebuild_response, utf16_len};
pub use state::{
    DEDUP_DIR, DEDUP_MIN, DEDUP_SESSION_KEEP, SPILL_DIR, SPILL_KEEP, SPILL_MAX_AGE_MS,
    SPILL_MAX_BYTES, SpillBudget, clear_session_spills, dedup_check, prune_spill_with,
    record_savings, sha256_hex, spill, spill_for_session,
};

use crate::hooks::config::{
    Env, claude_dir, copilot_dir, default_mode, env_get, env_non_empty, opencode_state_dir,
    read_flag,
};
use crate::js;
use parse::{command_filter, from_u16, to_u16};
use puritanical_core::compress::{
    bound_for_opencode as core_bound_for_opencode, compress as core_compress, scrub as core_scrub,
    unsafe_tool_name as core_unsafe_tool_name,
};
use serde_json::{Value, json};
use state::dedup_forget_other;
use std::path::Path;

pub const DEFAULT_MAX_CHARS: usize = 8000;
pub const DEFAULT_HEAD_LINES: usize = 60;
pub const DEFAULT_TAIL_LINES: usize = 40;
pub const SCRUB_MIN: usize = 1024;
pub const MIN_WIN: usize = 64;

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

fn copilot_fields(payload: &Value) -> Option<(&str, &str)> {
    let tool_name = payload.get("toolName").and_then(Value::as_str)?;
    let text = payload
        .get("toolResult")
        .and_then(|r| r.get("textResultForLlm"))
        .and_then(Value::as_str)?;
    Some((tool_name, text))
}

#[must_use]
pub fn is_copilot_payload(payload: &Value) -> bool {
    copilot_fields(payload).is_some()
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
            env_get(env, "PURITANICAL_COMPRESS_MAX_CHARS"),
            DEFAULT_MAX_CHARS,
        ),
        head_lines: env_int(
            env_get(env, "PURITANICAL_COMPRESS_HEAD_LINES"),
            DEFAULT_HEAD_LINES,
        ),
        tail_lines: env_int(
            env_get(env, "PURITANICAL_COMPRESS_TAIL_LINES"),
            DEFAULT_TAIL_LINES,
        ),
    }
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
    transform_for_session(text, limits, tool_name, state_dir, command, None, env)
}

fn transform_for_session(
    text: &str,
    limits: Limits,
    tool_name: Option<&str>,
    state_dir: Option<&Path>,
    command: Option<&str>,
    session_id: Option<&str>,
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
    let mut cur = command_filter(shell_cmd, &orig_u16, env)
        .filter(|f| !f.is_empty())
        .unwrap_or_else(|| orig_u16.clone());
    if cur == orig_u16 && orig_u16.len() <= SCRUB_MIN {
        return None;
    }
    let filtered = cur.len() < orig_u16.len();
    if cur.len() > SCRUB_MIN && env_get(env, "PURITANICAL_COMPRESS_SCRUB") != Some("0") {
        cur = core_scrub(&cur);
    }
    if cur.len() > limits.max_chars {
        let spill_path = match (tool_name, state_dir) {
            (Some(t), Some(dir)) if !t.is_empty() => {
                spill_for_session(text, &orig_u16, t, dir, session_id, env)
                    .map(|p| to_u16(&p.to_string_lossy()))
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
    if cur.len() > SCRUB_MIN && env_get(env, "PURITANICAL_COMPRESS_SCRUB") != Some("0") {
        cur = core_scrub(&cur);
    }
    let line_count = cur.iter().filter(|&&u| u == 0x000A).count() + 1;
    let keep_lines = limits.head_lines.saturating_add(limits.tail_lines);
    if cur.len() > limits.max_chars
        && line_count > keep_lines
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

/// Input parameters for [`compress_for_opencode`].
#[derive(Debug, Clone, Copy)]
pub struct OpenCodeInput<'a> {
    pub tool_name: &'a str,
    pub text: &'a str,
    pub mode: &'a str,
    pub session_id: Option<&'a str>,
    pub call_id: Option<&'a str>,
    pub command: Option<&'a str>,
    pub state_dir_override: Option<&'a Path>,
}

/// Runs the `OpenCode` compression pipeline with final bounding to `max_chars`.
#[must_use]
pub fn compress_for_opencode(req: &OpenCodeInput<'_>, env: &Env) -> Option<String> {
    if req.mode == "off"
        || env_get(env, "PURITANICAL_COMPRESS") == Some("0")
        || !opencode_tool_allowed(req.tool_name, env)
        || req.text.is_empty()
    {
        return None;
    }
    let state_dir = req
        .state_dir_override
        .map(Path::to_path_buf)
        .or_else(|| opencode_state_dir(env, None))?;
    let limits = limits_for(env);
    let orig_u16 = to_u16(req.text);
    let (name, sid) = (req.tool_name, req.session_id);
    if !uncut(req.text, limits) {
        dedup_forget_other(name, req.text, sid, &state_dir, true, env);
    } else if let Some(dup) = dedup_check(name, req.text, sid, req.call_id, &state_dir, true, env)
        && utf16_len(&dup) < orig_u16.len()
    {
        return Some(dup);
    }
    opencode_filter_and_bound(req, &orig_u16, &state_dir, limits, env)
}

fn opencode_filter_and_bound(
    req: &OpenCodeInput<'_>,
    orig_u16: &[u16],
    state_dir: &Path,
    limits: Limits,
    env: &Env,
) -> Option<String> {
    let filtered = command_filter(req.command, orig_u16, env).filter(|f| !f.is_empty());
    if filtered.is_none() && orig_u16.len() <= SCRUB_MIN && orig_u16.len() <= limits.max_chars {
        return None;
    }
    let spill_u16 = (orig_u16.len() > limits.max_chars && !req.tool_name.is_empty())
        .then(|| {
            spill_for_session(
                req.text,
                orig_u16,
                req.tool_name,
                state_dir,
                req.session_id,
                env,
            )
        })
        .flatten()
        .map(|p| to_u16(&p.to_string_lossy()));
    let cur = opencode_scrub_and_elide(
        filtered.unwrap_or_else(|| orig_u16.to_vec()),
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

/// A sibling may be the only one that saw the original.
pub(crate) fn same_context(payload: &Value) -> bool {
    payload["agent_id"].is_null() && payload["agentId"].is_null() && payload["isSidechain"] != true
}

/// Partial results cannot establish that the full outputs match.
pub(crate) fn is_complete(payload: &Value) -> bool {
    payload["truncated"] != true
        && payload["stashed"] != true
        && payload["persistedOutputPath"].is_null()
        && payload["toolResult"]["truncated"] != true
}

// Keep the recovery path on every cut. Stop counting at the limit.
fn uncut(text: &str, limits: Limits) -> bool {
    js::units(text)
        .nth(limits.max_chars.min(DEFAULT_MAX_CHARS))
        .is_none()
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
    let dir = copilot_dir(env)?;
    let limits = limits_for(env);
    let sid = payload.get("sessionId").and_then(Value::as_str);
    if same_context(payload) {
        if !is_complete(payload) || !uncut(text, limits) {
            dedup_forget_other(tool_name, text, sid, &dir, false, env);
        } else if let Some(dup) = dedup_check(tool_name, text, sid, None, &dir, false, env)
            && utf16_len(&dup) < utf16_len(text)
        {
            return Some(dup);
        }
    }
    let cmd = command_of(payload.get("toolArgs"));
    transform_for_session(
        text,
        limits,
        Some(tool_name),
        Some(&dir),
        cmd.as_deref(),
        sid,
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
    if active == "off" || env_get(env, "PURITANICAL_COMPRESS") == Some("0") {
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
    let dir = claude_dir(env)?;
    let limits = limits_for(env);
    let sid = payload.get("session_id").and_then(Value::as_str);
    let call_id = payload.get("tool_use_id").and_then(Value::as_str);
    if same_context(payload) {
        if !response.is_string() || !is_complete(payload) || !uncut(&text, limits) {
            dedup_forget_other(tool_name, &text, sid, &dir, false, env);
        } else if let Some(dup) = dedup_check(tool_name, &text, sid, call_id, &dir, false, env)
            && utf16_len(&dup) < utf16_len(&text)
        {
            return Some(dup);
        }
    }
    let cmd = command_of(payload.get("tool_input"));
    transform_for_session(
        &text,
        limits,
        Some(tool_name),
        Some(&dir),
        cmd.as_deref(),
        sid,
        env,
    )
}

/// Executes the `compress-output` hook over raw stdin text, returning the JSON
/// stdout string to emit (or `None` to pass the original output through).
#[must_use]
pub fn handle_hook_stdin(input: &str, env: &Env) -> Option<String> {
    let body = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let payload = js::parse_json_keep_lone(body)?;
    let copilot = is_copilot_payload(&payload);
    let mode = if copilot {
        Some(default_mode(env))
    } else {
        read_flag(&claude_dir(env)?.join(".puritanical-active"))
    };
    let updated = process_payload(&payload, mode, env)?;
    if copilot {
        return finish_copilot_output(&payload, &updated, env);
    }
    finish_claude_output(&payload, &updated, env)
}

fn finish_copilot_output(payload: &Value, updated: &str, env: &Env) -> Option<String> {
    let tr = payload.get("toolResult")?;
    let orig = tr.get("textResultForLlm")?.as_str()?;
    record_savings(
        utf16_len(orig).saturating_sub(utf16_len(updated)),
        &copilot_dir(env)?,
    );
    let result_type = tr
        .get("resultType")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("success");
    Some(js::stringify(
        &json!({
            "modifiedResult": {
                "resultType": result_type,
                "textResultForLlm": updated,
            }
        }),
        0,
    ))
}

fn finish_claude_output(payload: &Value, updated: &str, env: &Env) -> Option<String> {
    let response = payload
        .get("tool_response")
        .filter(|v| !v.is_null())
        .or_else(|| payload.get("tool_output"))?;
    let rebuilt = rebuild_response(response, updated)?;
    let orig = extract_text(response)?;
    record_savings(
        utf16_len(&orig).saturating_sub(utf16_len(updated)),
        &claude_dir(env)?,
    );
    Some(js::stringify(
        &json!({
            "hookSpecificOutput": {
                "hookEventName": "PostToolUse",
                "updatedToolOutput": rebuilt,
            }
        }),
        0,
    ))
}
