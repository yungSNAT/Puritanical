// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Shell command segmentation, safe wrapping, permission-rule guards and
//! dependency-addition detection ported from `hooks/puritanical-run.js`.

use crate::hooks::config::fs_safe::absolute_clean;
use crate::hooks::config::read_settings_text;
use puritanical_core::filters::{env_assign_end, wrappable};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const SKIP_FIRST: [&str; 15] = [
    "sudo", "doas", "time", "command", "exec", "nice", "nohup", "timeout", "builtin", "noglob",
    "stdbuf", "eval", "source", ".", "!",
];

const AGY_ACTIONS: [&str; 8] = [
    "command",
    "unsandboxed",
    "read_file",
    "write_file",
    "read_url",
    "execute_url",
    "download_url",
    "mcp",
];

/// POSIX single-quoting matching `quote()` in `hooks/puritanical-run.js`.
#[must_use]
pub fn quote_posix(s: &str) -> String {
    if !s.is_empty()
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'_' | b'@' | b'%' | b'+' | b'=' | b':' | b',' | b'.' | b'/' | b'-'
                )
        })
    {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

enum Expansion {
    None,
    Resume(usize),
    Abort,
}

fn expansion_end(bytes: &[u8], i: usize) -> Expansion {
    let c = bytes[i];
    if c == b'\\' {
        return Expansion::Resume(i + 1);
    }
    if c == b'$' && bytes.get(i + 1) == Some(&b'{') {
        return match bytes[i..].iter().position(|&b| b == b'}') {
            Some(rel) => Expansion::Resume(i + rel),
            None => Expansion::Abort,
        };
    }
    if c == b'`' || (c == b'$' && bytes.get(i + 1) == Some(&b'(')) {
        return Expansion::Abort;
    }
    Expansion::None
}

fn unsupported_at(bytes: &[u8], i: usize) -> bool {
    let c = bytes[i];
    matches!(c, b'(' | b')' | b'{' | b'}')
        || (c == b'<' && bytes.get(i + 1) == Some(&b'<'))
        || (c == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()))
}

enum Sep {
    None,
    Len(usize),
    Abort,
}

fn separator_at(bytes: &[u8], i: usize) -> Sep {
    let c = bytes[i];
    let next = bytes.get(i + 1).copied();
    if (c == b'&' && next == Some(b'&')) || (c == b'|' && next == Some(b'|')) {
        return Sep::Len(2);
    }
    if c == b';' || c == b'\n' {
        return Sep::Len(1);
    }
    if c == b'&' {
        let prev = i.checked_sub(1).map(|p| bytes[p]);
        return if prev == Some(b'>') || next == Some(b'>') {
            Sep::None
        } else {
            Sep::Abort
        };
    }
    if c == b'|' && next == Some(b'&') {
        return Sep::Abort;
    }
    Sep::None
}

/// Top-level `[start, end)` UTF-8 byte spans split on `&&`, `||`, `;`, `\n`.
/// Returns `None` for any shell construct that cannot be rewritten safely.
#[must_use]
pub fn segments(cmd: &str) -> Option<Vec<(usize, usize)>> {
    let bytes = cmd.as_bytes();
    let mut segs = Vec::new();
    let (mut start, mut i, mut quote) = (0usize, 0usize, None::<u8>);
    while i < bytes.len() {
        let c = bytes[i];
        if quote == Some(b'\'') {
            quote = (c != b'\'').then_some(b'\'');
            i += 1;
            continue;
        }
        match expansion_end(bytes, i) {
            Expansion::Abort => return None,
            Expansion::Resume(next_i) => {
                i = next_i + 1;
                continue;
            }
            Expansion::None => {}
        }
        if quote == Some(b'"') {
            quote = (c != b'"').then_some(b'"');
            i += 1;
            continue;
        }
        if c == b'\'' || c == b'"' {
            quote = Some(c);
            i += 1;
            continue;
        }
        if unsupported_at(bytes, i) {
            return None;
        }
        match separator_at(bytes, i) {
            Sep::Abort => return None,
            Sep::Len(op) => {
                segs.push((start, i));
                start = i + op;
                i += op;
            }
            Sep::None => i += 1,
        }
    }
    quote.is_none().then(|| {
        segs.push((start, bytes.len()));
        segs
    })
}

/// Splits `s` into guard words (quotes and backslashes dropped, split on
/// whitespace and shell operators).
#[must_use]
pub fn guard_words(s: &str) -> Vec<String> {
    let cleaned: String = s
        .chars()
        .filter(|&c| !matches!(c, '"' | '\'' | '\\'))
        .collect();
    cleaned
        .split(|c: char| {
            c.is_whitespace() || matches!(c, '|' | '&' | ';' | '<' | '>' | '(' | ')' | '`')
        })
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

fn utf16_to_byte_offset(s: &str, u16_idx: usize) -> usize {
    let mut units = 0;
    for (byte_idx, ch) in s.char_indices() {
        if units >= u16_idx {
            return byte_idx;
        }
        units += ch.len_utf16();
    }
    s.len()
}

/// Prefixes every wrappable segment with `prefix`, or returns `None` when
/// nothing changes or the command cannot be rewritten safely.
#[must_use]
pub fn rewrite_command(cmd: &str, prefix: &str, guarded: &BTreeSet<String>) -> Option<String> {
    if cmd.trim().is_empty()
        || guarded.contains("*")
        || cmd.contains(prefix.trim())
        || cmd.contains("$'")
    {
        return None;
    }
    let segs = segments(cmd)?;
    let mut out = String::with_capacity(cmd.len() + prefix.len());
    let mut last: Option<usize> = None;
    for (a, b) in segs {
        let text = &cmd[a..b];
        let u16_text: Vec<u16> = text.encode_utf16().collect();
        let leading = text
            .chars()
            .take_while(|c| c.is_whitespace())
            .map(char::len_utf16)
            .sum::<usize>();
        let at = utf16_to_byte_offset(text, env_assign_end(&u16_text, leading));
        let program = text[at..].split_whitespace().next().unwrap_or("");
        let has_guarded = guard_words(text).iter().any(|w| guarded.contains(w));
        let quoted_head = !guarded.is_empty()
            && (text[..at].contains(['"', '\'', '\\']) || program.contains(['"', '\'', '\\']));
        if SKIP_FIRST.contains(&program) || has_guarded || quoted_head || !wrappable(&u16_text) {
            continue;
        }
        out.push_str(&cmd[last.unwrap_or(0)..a + at]);
        out.push_str(prefix);
        last = Some(a + at);
    }
    let end = last?;
    out.push_str(&cmd[end..]);
    Some(out)
}

fn insert_claude_bash_rule(rule: &str, out: &mut BTreeSet<String>) {
    let inner = if rule == "Bash" {
        ""
    } else if let Some(s) = rule.strip_prefix("Bash(").and_then(|r| r.strip_suffix(')')) {
        s
    } else {
        return;
    };
    let first_part = inner.split(':').next().unwrap_or("");
    let words = guard_words(first_part);
    match words.first() {
        Some(word) if !word.contains('*') => {
            out.insert(word.clone());
        }
        _ => {
            out.insert("*".to_string());
        }
    }
}

fn collect_claude_bash_rules(file: &Path, out: &mut BTreeSet<String>) {
    let raw = match read_settings_text(file) {
        Ok(Some(raw)) => raw,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return;
        }
        Ok(None) | Err(_) => {
            out.insert("*".to_string());
            return;
        }
    };
    let Ok(json) = serde_json::from_str::<Value>(&raw) else {
        out.insert("*".to_string());
        return;
    };
    let Some(perms) = json.get("permissions").and_then(Value::as_object) else {
        return;
    };
    for key in ["deny", "ask"] {
        match perms.get(key) {
            Some(Value::Array(rules)) => {
                for rule in rules.iter().filter_map(Value::as_str) {
                    insert_claude_bash_rule(rule, out);
                }
            }
            Some(Value::String(rule)) => insert_claude_bash_rule(rule, out),
            _ => {}
        }
    }
}

fn push_ancestor_settings(start: PathBuf, files: &mut Vec<PathBuf>, seen: &mut BTreeSet<PathBuf>) {
    let mut cur = Some(start);
    while let Some(d) = cur {
        for name in ["settings.json", "settings.local.json"] {
            let candidate = d.join(".claude").join(name);
            if seen.insert(candidate.clone()) {
                files.push(candidate);
            }
        }
        cur = d.parent().filter(|p| *p != d).map(Path::to_path_buf);
    }
}

/// Reads programs named in Claude Code `permissions.{deny,ask}` Bash rules,
/// checking both logical ancestors (`path.resolve`) and canonical ancestors.
#[must_use]
pub fn guarded_programs(cwd: Option<&Path>, claude: &Path) -> BTreeSet<String> {
    let mut files = vec![
        claude.join("settings.json"),
        PathBuf::from("/etc/claude-code/managed-settings.json"),
        PathBuf::from("/Library/Application Support/ClaudeCode/managed-settings.json"),
    ];
    let mut seen: BTreeSet<PathBuf> = files.iter().cloned().collect();
    if let Some(dir) = cwd {
        push_ancestor_settings(absolute_clean(dir), &mut files, &mut seen);
        if let Ok(real) = fs::canonicalize(dir) {
            push_ancestor_settings(real, &mut files, &mut seen);
        }
    }
    let mut out = BTreeSet::new();
    for file in files {
        collect_claude_bash_rules(&file, &mut out);
    }
    out
}

/// Reads Antigravity CLI `permissions.{deny,ask}` command/unsandboxed rules.
#[must_use]
pub fn antigravity_guarded(perms: Option<&Value>) -> BTreeSet<String> {
    let Some(val) = perms else {
        return BTreeSet::new();
    };
    let Some(obj) = val.as_object() else {
        return BTreeSet::from(["*".to_string()]);
    };
    let mut out = BTreeSet::new();
    for key in ["deny", "ask"] {
        let Some(entry) = obj.get(key) else {
            continue;
        };
        let Some(list) = entry.as_array() else {
            out.insert("*".to_string());
            continue;
        };
        for item in list {
            insert_agy_rule(item, &mut out);
        }
    }
    out
}

fn insert_agy_rule(item: &Value, out: &mut BTreeSet<String>) {
    let Some((action, target)) = item.as_str().and_then(parse_agy_rule) else {
        out.insert("*".to_string());
        return;
    };
    if action != "command" && action != "unsandboxed" {
        return;
    }
    let words = guard_words(target);
    if words.is_empty() || target.contains('*') || target.trim().starts_with("regex:") {
        out.insert("*".to_string());
    } else {
        out.extend(words);
    }
}

fn parse_agy_rule(rule: &str) -> Option<(&str, &str)> {
    let open = rule.find('(')?;
    let action = &rule[..open];
    if !AGY_ACTIONS.contains(&action) || !rule.ends_with(')') {
        return None;
    }
    Some((action, &rule[open + 1..rule.len() - 1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_offset_clamps_to_end() {
        assert_eq!(utf16_to_byte_offset("ab", 10), 2);
    }
}
