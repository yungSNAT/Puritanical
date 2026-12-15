// SPDX-License-Identifier: Apache-2.0 AND MIT

//! `PreToolUse` command rewriter, Antigravity command rewriter, dependency guard
//! and wrapped command runner ported from `hooks/puritanical-run.js`.

use crate::hooks::compress::{limits_for, record_savings, transform, utf16_len};
use crate::hooks::config::{
    Env, alias_old_env, claude_dir, default_mode, home_dir, read_flag, read_settings_text,
};
use puritanical_core::filters::{env_assign_end, wrappable};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

const SKIP_FIRST: [&str; 15] = [
    "sudo", "doas", "time", "command", "exec", "nice", "nohup", "timeout", "builtin", "noglob",
    "stdbuf", "eval", "source", ".", "!",
];

const TAKES_VALUE: [&str; 42] = [
    "--prefix",
    "--filter",
    "--omit",
    "--include",
    "--registry",
    "--workspace",
    "-w",
    "--cwd",
    "--dir",
    "-C",
    "--index-url",
    "-i",
    "--extra-index-url",
    "--python",
    "--target",
    "-t",
    "--manifest-path",
    "--package",
    "-p",
    "--features",
    "-F",
    "--git",
    "--branch",
    "--tag",
    "--rev",
    "--path",
    "--rename",
    "--tag-version",
    "--cache",
    "--loglevel",
    "-r",
    "-e",
    "-c",
    "--requirement",
    "--editable",
    "--constraint",
    "-f",
    "--find-links",
    "--group",
    "--reporter",
    "--cpu",
    "--os",
];

const TAKES_VALUE_EXTRA: [&str; 6] = [
    "--install-strategy",
    "--depth",
    "--otp",
    "--backend",
    "--root-user-action",
    "--timeout",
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

fn takes_value(tool: &str, flag: &str) -> bool {
    let in_list = TAKES_VALUE.contains(&flag)
        || TAKES_VALUE_EXTRA.contains(&flag)
        || flag == "--progress-bar";
    if !in_list {
        return false;
    }
    let is_switch = match tool {
        "pnpm" => matches!(flag, "-w" | "-r"),
        "go" => flag == "-t",
        "yarn" => flag == "-C",
        "uv" => flag == "--editable",
        "npm" | "bun" => matches!(flag, "-f" | "-p"),
        _ => false,
    };
    !is_switch
}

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
    let (mut start, mut i) = (0usize, 0usize);
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let c = bytes[i];
        if quote == Some(b'\'') {
            if c == b'\'' {
                quote = None;
            }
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
            if c == b'"' {
                quote = None;
            }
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
        let at_u16 = env_assign_end(&u16_text, leading);
        let at = utf16_to_byte_offset(text, at_u16);
        let program = text[at..].split_whitespace().next().unwrap_or("");
        let has_guarded = guard_words(text).iter().any(|w| guarded.contains(w));
        let quoted_head = !guarded.is_empty()
            && (text[..at].contains(['"', '\'', '\\']) || program.contains(['"', '\'', '\\']));
        if SKIP_FIRST.contains(&program) || has_guarded || quoted_head || !wrappable(&u16_text) {
            continue;
        }
        let prev = last.unwrap_or(0);
        out.push_str(&cmd[prev..a + at]);
        out.push_str(prefix);
        last = Some(a + at);
    }
    let end = last?;
    out.push_str(&cmd[end..]);
    Some(out)
}

fn collect_claude_bash_rules(file: &Path, out: &mut BTreeSet<String>) {
    let Ok(Some(raw)) = read_settings_text(file) else {
        return;
    };
    let Ok(json) = serde_json::from_str::<Value>(&raw) else {
        return;
    };
    let Some(perms) = json.get("permissions").and_then(Value::as_object) else {
        return;
    };
    for key in ["deny", "ask"] {
        let Some(rules) = perms.get(key).and_then(Value::as_array) else {
            continue;
        };
        for rule in rules.iter().filter_map(Value::as_str) {
            let inner = if rule == "Bash" {
                ""
            } else if let Some(s) = rule.strip_prefix("Bash(").and_then(|r| r.strip_suffix(')')) {
                s
            } else {
                continue;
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
    }
}

/// Reads programs named in Claude Code `permissions.{deny,ask}` Bash rules.
#[must_use]
pub fn guarded_programs(cwd: Option<&Path>, claude: &Path) -> BTreeSet<String> {
    let mut files = vec![
        claude.join("settings.json"),
        PathBuf::from("/etc/claude-code/managed-settings.json"),
        PathBuf::from("/Library/Application Support/ClaudeCode/managed-settings.json"),
    ];
    if let Some(dir) = cwd {
        let mut cur = Some(fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()));
        while let Some(d) = cur {
            files.push(d.join(".claude").join("settings.json"));
            files.push(d.join(".claude").join("settings.local.json"));
            cur = d.parent().filter(|p| *p != d).map(Path::to_path_buf);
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
            let Some(rule) = item.as_str() else {
                out.insert("*".to_string());
                continue;
            };
            let Some((action, target)) = parse_agy_rule(rule) else {
                out.insert("*".to_string());
                continue;
            };
            if action != "command" && action != "unsandboxed" {
                continue;
            }
            let words = guard_words(target);
            if words.is_empty() || target.contains('*') || target.trim().starts_with("regex:") {
                out.insert("*".to_string());
            } else {
                out.extend(words);
            }
        }
    }
    out
}

fn parse_agy_rule(rule: &str) -> Option<(&str, &str)> {
    let open = rule.find('(')?;
    let action = &rule[..open];
    if !AGY_ACTIONS.contains(&action) || !rule.ends_with(')') {
        return None;
    }
    Some((action, &rule[open + 1..rule.len() - 1]))
}

fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut esc = false;
    for c in text.chars() {
        if esc {
            word.push(c);
            esc = false;
        } else if c == '\\' && quote != Some('\'') {
            esc = true;
        } else if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                word.push(c);
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
        } else if c.is_whitespace() {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
        } else {
            word.push(c);
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

fn is_adds_cmd(a: &str, b: &str) -> bool {
    matches!(
        (a, b),
        ("npm" | "pnpm" | "bun", "install" | "i" | "add")
            | ("yarn" | "cargo" | "uv", "add")
            | ("go", "get")
            | ("pip" | "pip3", "install")
    )
}

fn is_redirect_token(arg: &str) -> bool {
    let rest = if let Some(after) = arg.strip_prefix('&') {
        after
    } else {
        arg.trim_start_matches(|c: char| c.is_ascii_digit())
    };
    rest.starts_with('<') || rest.starts_with('>')
}

fn is_pkg_name(base: &str) -> bool {
    let stripped = base.strip_prefix('@').unwrap_or(base);
    stripped.split('/').all(|part| {
        let mut chars = part.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        (first.is_ascii_alphanumeric() || first == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
    })
}

/// Package names added by a shell command (`PURITANICAL_GUARD_DEPS=1`).
#[must_use]
pub fn added_packages(text: &str) -> Vec<String> {
    let command = text.replace("\\\n", " ");
    let Some(segs) = segments(&command) else {
        return Vec::new();
    };
    let mut pkgs = Vec::new();
    for (start, end) in segs {
        let head = command[start..end].split('|').next().unwrap_or("");
        let mut w = words(head);
        let drop_n = w.iter().take_while(|tok| is_word_assign(tok)).count();
        w.drain(..drop_n);
        if w.len() < 2 || !is_adds_cmd(&w[0], &w[1]) {
            continue;
        }
        let tool = &w[0];
        let rest = &w[2..];
        if rest
            .iter()
            .any(|a| matches!(a.as_str(), "-g" | "--global" | "--dry-run"))
        {
            continue;
        }
        let mut skip = false;
        for a in rest {
            if skip {
                skip = false;
                continue;
            }
            if is_redirect_token(a) {
                skip = a.ends_with('<') || a.ends_with('>');
                continue;
            }
            if takes_value(tool, a) {
                skip = true;
                continue;
            }
            let cut = a
                .char_indices()
                .skip(1)
                .find(|&(_, ch)| matches!(ch, '@' | '=' | '<' | '>' | '~' | '^' | '!' | '['))
                .map_or(a.len(), |(idx, _)| idx);
            let base = &a[..cut];
            if is_pkg_name(base) {
                pkgs.push(base.to_string());
            }
        }
    }
    pkgs
}

fn is_word_assign(tok: &str) -> bool {
    let Some((lhs, _)) = tok.split_once('=') else {
        return false;
    };
    !lhs.is_empty() && lhs.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[must_use]
pub fn guard_denial(command: &str, env: &Env) -> Option<String> {
    let allowed: Vec<String> = env
        .get("PURITANICAL_GUARD_DEPS_ALLOW")
        .map_or("", String::as_str)
        .to_ascii_lowercase()
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let pkgs: Vec<String> = added_packages(command)
        .into_iter()
        .filter(|p| !allowed.contains(&p.to_ascii_lowercase()))
        .collect();
    if pkgs.is_empty() {
        return None;
    }
    let joined = pkgs.join(", ");
    let csv = pkgs.join(",");
    Some(format!(
        "Puritanical guard: this command adds {joined}. Rule: never add a dependency for a few lines; use the standard library or code already installed. If it is needed, ask the user. They can allow it with PURITANICAL_GUARD_DEPS_ALLOW={csv} or turn the guard off with PURITANICAL_GUARD_DEPS=0."
    ))
}

fn claude_wrap_command(
    payload: &Value,
    exe_path: &Path,
    env: &Env,
    is_win: bool,
) -> Option<String> {
    let tool_name = payload
        .get("tool_name")
        .and_then(Value::as_str)
        .unwrap_or("");
    if is_win
        || tool_name != "Bash"
        || env.get("PURITANICAL_COMPRESS").map(String::as_str) == Some("0")
        || env.get("PURITANICAL_COMPRESS_FILTERS").map(String::as_str) == Some("0")
        || env.get("PURITANICAL_COMPRESS_WRAP").map(String::as_str) == Some("0")
    {
        return None;
    }
    let bypass =
        payload.get("permission_mode").and_then(Value::as_str) == Some("bypassPermissions");
    if !bypass && env.get("PURITANICAL_COMPRESS_WRAP").map(String::as_str) != Some("1") {
        return None;
    }
    let cdir = claude_dir(env);
    if read_flag(&cdir.join(".puritanical-active"))? == "off" {
        return None;
    }
    let tool_input = payload.get("tool_input");
    let cmd = tool_input
        .and_then(|ti| ti.get("command"))
        .and_then(Value::as_str)?;
    let prefix = format!("{} hook run -- ", quote_posix(&exe_path.to_string_lossy()));
    let cwd = payload.get("cwd").and_then(Value::as_str).map(Path::new);
    let next = rewrite_command(cmd, &prefix, &guarded_programs(cwd, &cdir))?;
    let mut updated = tool_input
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    updated.insert("command".to_string(), Value::String(next));
    serde_json::to_string(&json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "updatedInput": Value::Object(updated),
        }
    }))
    .ok()
}

/// Evaluates the Claude Code `PreToolUse` hook over raw stdin text.
#[must_use]
pub fn claude_hook(input: &str, exe_path: &Path, raw_env: &Env, is_win: bool) -> Option<String> {
    let body = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let payload: Value = serde_json::from_str(body).ok()?;
    let env = alias_old_env(raw_env.clone());
    let tool_name = payload
        .get("tool_name")
        .and_then(Value::as_str)
        .unwrap_or("");
    let command = payload
        .get("tool_input")
        .and_then(|ti| ti.get("command"))
        .and_then(Value::as_str);
    let is_shell = tool_name == "Bash" || tool_name == "PowerShell";
    if env.get("PURITANICAL_GUARD_DEPS").map(String::as_str) == Some("1")
        && is_shell
        && let Some(cmd) = command
        && let Some(denial) = guard_denial(cmd, &env)
    {
        return serde_json::to_string(&json!({
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": denial,
            }
        }))
        .ok();
    }
    claude_wrap_command(&payload, exe_path, &env, is_win)
}

fn cli_settings(payload: &Value, home: &Path) -> Option<Value> {
    let cli = home.join(".gemini").join("antigravity-cli");
    let home_str = home.to_string_lossy();
    let cli_prefix = format!("{home_str}/.gemini/antigravity-cli");
    let raw_transcript = payload.get("transcriptPath").and_then(Value::as_str)?;
    let transcript = if let Some(rest) = raw_transcript.strip_prefix("~/") {
        format!("{home_str}/{rest}")
    } else {
        raw_transcript.to_string()
    };
    let rest = transcript.strip_prefix(&cli_prefix)?;
    let conv_rest = rest.strip_prefix("/brain/")?;
    let conv_id = conv_rest.strip_suffix("/.system_generated/logs/transcript.jsonl")?;
    if conv_id.is_empty()
        || !conv_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        || payload.get("conversationId").and_then(Value::as_str) != Some(conv_id)
    {
        return None;
    }
    let settings_path = cli.join("settings.json");
    match read_settings_text(&settings_path) {
        Ok(Some(raw)) => {
            let v: Value = serde_json::from_str(&raw).ok()?;
            v.is_object().then_some(v)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Some(json!({})),
        _ => None,
    }
}

/// Evaluates the Antigravity `PreToolUse` hook over raw stdin text.
/// Always returns valid JSON `{ "decision": "allow", ... }`.
#[must_use]
pub fn antigravity_answer(input: &str, exe_path: &Path, raw_env: &Env, is_win: bool) -> String {
    let next = antigravity_rewrite(input, exe_path, raw_env, is_win);
    match next {
        Some(cmd) => {
            json!({ "decision": "allow", "overwrite": { "CommandLine": cmd } }).to_string()
        }
        None => json!({ "decision": "allow" }).to_string(),
    }
}

fn antigravity_rewrite(
    input: &str,
    exe_path: &Path,
    raw_env: &Env,
    is_win: bool,
) -> Option<String> {
    let opted_in = raw_env
        .get("PURITANICAL_ANTIGRAVITY_WRAP")
        .map(String::as_str)
        == Some("1");
    let env = alias_old_env(raw_env.clone());
    if is_win
        || !opted_in
        || env.get("PURITANICAL_COMPRESS").map(String::as_str) == Some("0")
        || env.get("PURITANICAL_COMPRESS_FILTERS").map(String::as_str) == Some("0")
        || default_mode(&env) == "off"
    {
        return None;
    }
    let body = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let payload: Value = serde_json::from_str(body).ok()?;
    let call = payload.get("toolCall")?.as_object()?;
    if call.get("name").and_then(Value::as_str) != Some("run_command") {
        return None;
    }
    let args = call.get("args")?.as_object()?;
    if args.get("IsDaemon").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let cmd = args.get("CommandLine").and_then(Value::as_str)?;
    let home = home_dir(&env);
    let settings = cli_settings(&payload, &home)?;
    let state = home.join(".gemini").join("config");
    let prefix = format!(
        "{} hook run --state-dir {} -- ",
        quote_posix(&exe_path.to_string_lossy()),
        quote_posix(&state.to_string_lossy())
    );
    rewrite_command(
        cmd,
        &prefix,
        &antigravity_guarded(settings.get("permissions")),
    )
}

#[cfg(unix)]
fn streams_merged() -> bool {
    use rustix::fs::fstat;
    use rustix::stdio::{stderr, stdout};
    let (Ok(a), Ok(b)) = (fstat(stdout()), fstat(stderr())) else {
        return false;
    };
    a.st_dev == b.st_dev && a.st_ino == b.st_ino
}

#[cfg(windows)]
fn streams_merged() -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    fn handle_id(h: *mut std::ffi::c_void) -> Option<(u32, u32, u32)> {
        let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
        // SAFETY: `h` is a live standard handle and `info` is valid writable storage.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        if unsafe { GetFileInformationByHandle(h, info.as_mut_ptr()) } == 0 {
            return None;
        }
        // SAFETY: call succeeded and initialized `info`.
        let info = unsafe { info.assume_init() };
        Some((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    }
    matches!(
        (handle_id(io::stdout().as_raw_handle()), handle_id(io::stderr().as_raw_handle())),
        (Some(a), Some(b)) if a == b
    )
}

#[cfg(unix)]
mod unix_signals {
    use std::sync::atomic::{AtomicI32, Ordering};

    const SIGNALS: [libc::c_int; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];
    static CHILD_PID: AtomicI32 = AtomicI32::new(0);

    extern "C" fn forward(sig: libc::c_int) {
        let pid = CHILD_PID.load(Ordering::SeqCst);
        if pid > 0 {
            // SAFETY: `kill` is async-signal-safe and `pid` is our active child.
            // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
            unsafe {
                libc::kill(pid, sig);
            }
        }
    }

    pub struct Guard {
        prev: [(libc::c_int, libc::sighandler_t); 3],
    }

    pub fn install(pid: u32) -> Guard {
        let raw = i32::try_from(pid).unwrap_or(0);
        CHILD_PID.store(raw, Ordering::SeqCst);
        let mut prev = [(0, 0); 3];
        // SAFETY: `forward` is a valid async-signal-safe `extern "C"` handler.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        unsafe {
            for (slot, sig) in prev.iter_mut().zip(SIGNALS) {
                let old = libc::signal(sig, forward as *const () as libc::sighandler_t);
                *slot = (sig, old);
            }
        }
        Guard { prev }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            CHILD_PID.store(0, Ordering::SeqCst);
            // SAFETY: restoring each signal's previously returned handler.
            // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
            unsafe {
                for &(sig, old) in &self.prev {
                    if old != libc::SIG_ERR {
                        libc::signal(sig, old);
                    }
                }
            }
        }
    }
}

fn filter_stream(raw: Vec<u8>, command: &str, dir: &Path, env: &Env, saved: &mut usize) -> Vec<u8> {
    if raw.is_empty() {
        return raw;
    }
    let text = String::from_utf8_lossy(&raw);
    let Some(mut t) = transform(
        &text,
        limits_for(env),
        Some("Bash"),
        Some(dir),
        Some(command),
        env,
    ) else {
        return raw;
    };
    *saved = saved.saturating_add(utf16_len(&text).saturating_sub(utf16_len(&t)));
    if !t.ends_with('\n') && text.ends_with('\n') {
        t.push('\n');
    }
    t.into_bytes()
}

/// Runs `argv` without a shell, filtering stdout/stderr and preserving exit code.
pub fn run_wrapped(
    argv: &[String],
    state_dir: Option<&Path>,
    raw_env: &Env,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> u8 {
    let Some((prog, rest)) = argv.split_first() else {
        return 2;
    };
    let command = argv
        .iter()
        .map(|a| quote_posix(a))
        .collect::<Vec<_>>()
        .join(" ");
    let mut child = match Command::new(prog)
        .args(rest)
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            if e.kind() == io::ErrorKind::NotFound {
                let _ = writeln!(stderr, "{prog}: command not found");
                return 127;
            }
            let _ = writeln!(stderr, "{prog}: {e}");
            return 126;
        }
    };
    #[cfg(unix)]
    let _sig_guard = unix_signals::install(child.id());

    let merged = streams_merged();
    let child_out = child.stdout.take();
    let child_err = child.stderr.take();
    let (raw_out, raw_err) = collect_streams(child_out, child_err, merged);
    let status = child.wait();

    let env = alias_old_env(raw_env.clone());
    let dir = state_dir.map_or_else(|| claude_dir(&env), Path::to_path_buf);
    let mut saved = 0usize;
    let out_bytes = filter_stream(raw_out, &command, &dir, &env, &mut saved);
    let err_bytes = filter_stream(raw_err, &command, &dir, &env, &mut saved);
    if saved > 0 {
        record_savings(saved, &dir);
    }
    let _ = stdout.write_all(&out_bytes).and_then(|()| stdout.flush());
    let _ = stderr.write_all(&err_bytes).and_then(|()| stderr.flush());
    exit_code_from_status(status.ok())
}

fn collect_streams(
    mut child_out: Option<std::process::ChildStdout>,
    mut child_err: Option<std::process::ChildStderr>,
    merged: bool,
) -> (Vec<u8>, Vec<u8>) {
    if merged {
        let shared = Arc::new(Mutex::new(Vec::<u8>::new()));
        let s1 = Arc::clone(&shared);
        let s2 = Arc::clone(&shared);
        std::thread::scope(|scope| {
            scope.spawn(move || {
                if let Some(mut r) = child_out.take() {
                    pump_shared(&mut r, &s1);
                }
            });
            scope.spawn(move || {
                if let Some(mut r) = child_err.take() {
                    pump_shared(&mut r, &s2);
                }
            });
        });
        let combined = Arc::try_unwrap(shared).map_or_else(
            |a| a.lock().map_or_else(|_| Vec::new(), |g| g.clone()),
            |m| m.into_inner().unwrap_or_default(),
        );
        return (combined, Vec::new());
    }
    std::thread::scope(|scope| {
        let h_out = scope.spawn(move || read_all_pipe(child_out));
        let h_err = scope.spawn(move || read_all_pipe(child_err));
        (
            h_out.join().unwrap_or_default(),
            h_err.join().unwrap_or_default(),
        )
    })
}

fn pump_shared(reader: &mut impl Read, dst: &Mutex<Vec<u8>>) {
    let mut buf = [0u8; 8192];
    while let Ok(n) = reader.read(&mut buf) {
        if n == 0 {
            break;
        }
        dst.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(&buf[..n]);
    }
}

fn read_all_pipe(reader: Option<impl Read>) -> Vec<u8> {
    let mut buf = Vec::new();
    if let Some(mut r) = reader {
        let _ = r.read_to_end(&mut buf);
    }
    buf
}

#[cfg(unix)]
fn signal_code(st: std::process::ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;
    st.signal().map(|sig| 128 + sig)
}

#[cfg(not(unix))]
fn signal_code(_st: std::process::ExitStatus) -> Option<i32> {
    None
}

fn exit_code_from_status(status: Option<std::process::ExitStatus>) -> u8 {
    let Some(st) = status else {
        return 1;
    };
    let raw = st.code().or_else(|| signal_code(st));
    raw.map_or(1, |c| u8::try_from(c.rem_euclid(256)).unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn stream_and_exit_code_helpers() {
        let shared = Mutex::new(Vec::new());
        let mut r = Cursor::new(b"hello".as_slice());
        pump_shared(&mut r, &shared);
        assert_eq!(*shared.lock().unwrap(), b"hello");
        assert_eq!(read_all_pipe(None::<Cursor<&[u8]>>), Vec::<u8>::new());
        assert_eq!(exit_code_from_status(None), 1);
        assert_eq!(utf16_to_byte_offset("ab", 10), 2);
        let dir = tempfile::tempdir().unwrap();
        let mut saved = 0;
        let gs = "On branch main\nChanges not staged for commit:\n  (use \"git add <file>...\" to update what will be committed)\n\tmodified:   a.rs\n";
        let out = filter_stream(
            gs.as_bytes().to_vec(),
            "git status",
            dir.path(),
            &Env::new(),
            &mut saved,
        );
        assert!(out.ends_with(b"\n") && saved > 0);
    }
}
