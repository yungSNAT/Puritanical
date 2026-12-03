// SPDX-License-Identifier: Apache-2.0

//! The pure helpers of `replay`: the tool allowlists, transcript text and the
//! report's number formats.

use crate::{Ctx, js};
use puritanical_core::compress::unsafe_tool_name;
use serde_json::Value;

const SAFE_TOOLS: [&str; 6] = ["Bash", "Agent", "WebFetch", "WebSearch", "Grep", "Glob"];
const NEVER_COMPRESS: [&str; 6] = [
    "read",
    "edit",
    "write",
    "multiedit",
    "notebookedit",
    "notebookread",
];
/// Pi's own lists (`pi-extension/index.js`).
const PI_SAFE_TOOLS: [&str; 5] = ["bash", "powershell", "grep", "find", "ls"];
const PI_NEVER_COMPRESS: [&str; 3] = ["read", "edit", "write"];

/// `parseInt(value, 10)`: the leading integer, if any.
pub(super) fn parse_int(value: &str) -> Option<usize> {
    let rest = js::trim(value);
    let rest = rest.strip_prefix('+').unwrap_or(rest);
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    (digits > 0).then(|| rest[..digits].parse().unwrap_or(usize::MAX))
}

pub(super) fn units(s: &str) -> Vec<u16> {
    js::units(s).collect()
}

/// `(block.text || '').length` of a text block, else 0.
pub(super) fn text_len(block: &Value) -> f64 {
    block
        .get("text")
        .and_then(Value::as_str)
        .map_or(0.0, |t| js::len(t) as f64)
}

/// The characters of `content`: a string, or the text blocks of a list.
pub(super) fn content_chars(content: Option<&Value>) -> f64 {
    match content {
        Some(Value::String(s)) => js::len(s) as f64,
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
            .map(text_len)
            .sum(),
        _ => 0.0,
    }
}

/// A plain-text payload out of a tool response, whatever its shape
/// (`extractText` in the hook).
pub(super) fn extract(v: &Value) -> Option<String> {
    let join = |parts: Vec<String>| (!parts.is_empty()).then(|| parts.join("\n"));
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Array(items) => join(
            items
                .iter()
                .filter_map(|b| match b {
                    Value::Object(m) => match m.get("text").and_then(Value::as_str) {
                        Some(text) => Some(text.into()),
                        None => m.get("content").and_then(extract),
                    },
                    // A falsy element is read as `extractText(b)` is: `0` and `false` print.
                    Value::Bool(false) => Some("false".into()),
                    Value::Number(n) if js::as_f64(n) == 0.0 => Some("0".into()),
                    _ => None,
                })
                .filter(|s| !s.is_empty())
                .collect(),
        ),
        Value::Object(m) => {
            let parts: Vec<String> = ["stdout", "stderr", "output", "content", "text", "result"]
                .iter()
                .filter_map(|k| match m.get(*k) {
                    Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
                    Some(v @ (Value::Object(_) | Value::Array(_))) => extract(v),
                    _ => None,
                })
                .filter(|s| !s.is_empty())
                .collect();
            join(parts).or_else(|| Some(js::stringify(v, 0)))
        }
        other => Some(js::string(Some(other))),
    }
}

/// The hook's tool allowlist, or Pi's.
pub(super) fn allowed(ctx: &Ctx, name: &str, pi: bool) -> bool {
    let lower = name.to_lowercase();
    let never: &[&str] = if pi {
        &PI_NEVER_COMPRESS
    } else {
        &NEVER_COMPRESS
    };
    if name.is_empty() || never.contains(&lower.as_str()) || unsafe_tool_name(&units(name)) {
        return false;
    }
    if let Some(list) = ctx.var("PURITANICAL_COMPRESS_TOOLS") {
        return list.split(',').map(js::trim).any(|t| t == name);
    }
    let safe: &[&str] = if pi { &PI_SAFE_TOOLS } else { &SAFE_TOOLS };
    let known = if pi {
        safe.contains(&lower.as_str())
    } else {
        safe.contains(&name)
    };
    known || name.starts_with("mcp__")
}

/// Thousands separators, as `toLocaleString('en-US')` writes a whole number.
pub(super) fn group(x: f64) -> String {
    let digits = js::num(x.abs());
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if x < 0.0 { format!("-{out}") } else { out }
}

pub(super) fn pct(a: f64, b: f64) -> String {
    if b == 0.0 {
        "n/a".into()
    } else {
        format!("{}%", js::to_fixed(100.0 * a / b, 1))
    }
}

pub(super) fn contains(haystack: &[u16], needle: &str) -> bool {
    let needle = units(needle);
    haystack.windows(needle.len()).any(|w| w == needle)
}
