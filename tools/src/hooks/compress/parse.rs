// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Payload text extraction, response rebuilding and PowerShell command-safety
//! helpers for `compress-output`.

use super::state::record_savings;
use crate::hooks::config::{Env, claude_dir, copilot_dir, env_get, os_username};
use crate::js;
use puritanical_core::filters::{
    KIND_LS, filter_command as core_filter_command, kinds_for as core_kinds_for,
};
use serde_json::{Map, Value, json};

/// UTF-16 code-unit length, matching JavaScript `String.prototype.length`.
#[must_use]
pub fn utf16_len(s: &str) -> usize {
    js::len(s)
}

pub(super) fn to_u16(s: &str) -> Vec<u16> {
    js::units(s).collect()
}

pub(super) fn from_u16(u: &[u16]) -> String {
    js::from_utf16_keep_lone(u)
}

/// Extracts plain text from a Claude Code / Pi `tool_response` value.
#[must_use]
pub fn extract_text(response: &Value) -> Option<String> {
    match response {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Array(items) => extract_array_text(items),
        Value::Object(map) => Some(extract_object_text(response, map)),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(js::num(js::as_f64(n))),
    }
}

fn extract_array_text(items: &[Value]) -> Option<String> {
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

fn extract_object_text(response: &Value, map: &Map<String, Value>) -> String {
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
        return parts.join("\n");
    }
    js::stringify(response, 0)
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
        let parsed = js::parse_json_keep_lone(raw)?;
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
        || has_bare_pipe_or_amp(command.as_bytes())
        || has_bash_prefix(command)
    {
        return None;
    }
    let kinds = core_kinds_for(&to_u16(command));
    (kinds & KIND_LS == 0).then_some(command)
}

/// Single-pass left-to-right scan matching `command.replace(/&&|\|\||>&/g, '')`.
fn has_bare_pipe_or_amp(bytes: &[u8]) -> bool {
    let mut i = 0;
    while i < bytes.len() {
        if matches!(bytes.get(i..i + 2), Some(b"&&" | b"||" | b">&")) {
            i += 2;
            continue;
        }
        if bytes[i] == b'&' || bytes[i] == b'|' {
            return true;
        }
        i += 1;
    }
    false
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

pub(super) fn command_filter(
    command: Option<&str>,
    text_u16: &[u16],
    env: &Env,
) -> Option<Vec<u16>> {
    if env_get(env, "PURITANICAL_COMPRESS_FILTERS") == Some("0") {
        return None;
    }
    let cmd = command?.trim();
    if cmd.is_empty() || text_u16.is_empty() {
        return None;
    }
    let me = os_username().map(|u| to_u16(&u));
    core_filter_command(&to_u16(cmd), text_u16, me.as_deref())
}

pub(super) fn finish_copilot_output(payload: &Value, updated: &str, env: &Env) -> Option<String> {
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

pub(super) fn finish_claude_output(payload: &Value, updated: &str, env: &Env) -> Option<String> {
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
