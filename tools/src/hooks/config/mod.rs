// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Shared configuration resolver for Puritanical hooks (`hooks/puritanical-config.js`).

pub mod fs_safe;
pub mod win_launch;

pub use fs_safe::{
    MAX_CONFIG_BYTES, MAX_FLAG_BYTES, MAX_STATE_BYTES, SafeRead, flag_write_directory, is_link,
    read_regular_file, read_settings_text, replaceable_file, safe_atomic_write, safe_read_text,
    safe_write_flag, secure_directory,
};
pub use win_launch::{LaunchPlan, find_on_path, find_program, launch_plan, quote_win, shell_arg};

use puritanical_core::sections::{
    filter_sections as core_filter_sections, is_old_statusline_command, is_owned_statusline_command,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Environment map passed through hook entrypoints.
pub type Env = BTreeMap<String, String>;

pub const NAME: &str = "puritanical";
pub const OLD_NAME: &str = "chisle";
pub const VALID_MODES: [&str; 2] = ["off", "on"];
pub const LEGACY_MODES: [&str; 3] = ["lite", "full", "ultra"];

pub const PROSE_HEADINGS: [&str; 2] = ["Prose: Laconic", "Output Format"];
pub const CODE_HEADINGS: [&str; 3] = [
    "Code: The Efficiency Ladder",
    "Code Rules",
    "Context Diet: Read Less Into the Window",
];

const STATE_ENTRIES: [&str; 8] = [
    ".@-active",
    ".@-session-turns",
    ".@-statusline-suffix",
    ".@-compress-stats.json",
    ".@-compress-last.json",
    ".@-trimmed-tools.json",
    "@-spill",
    "@-dedup",
];

/// Section suppression flags (`config.json` `sections`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sections {
    pub prose: bool,
    pub code: bool,
}

impl Default for Sections {
    fn default() -> Self {
        Self {
            prose: true,
            code: true,
        }
    }
}

/// Final Claude Code section decision with optional active `outputStyle`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSections {
    pub prose: bool,
    pub code: bool,
    pub output_style: Option<String>,
}

/// Applies `CHISLE_*` -> `PURITANICAL_*` fallback aliasing matching `aliasOldEnv`.
/// A present `PURITANICAL_*` key (even empty) always wins over `CHISLE_*`.
#[must_use]
pub fn alias_old_env(mut env: Env) -> Env {
    let old_prefix = "CHISLE_";
    let additions: Vec<(String, String)> = env
        .iter()
        .filter_map(|(k, v)| {
            let suffix = k.strip_prefix(old_prefix)?;
            let new_key = format!("PURITANICAL_{suffix}");
            (!env.contains_key(&new_key)).then_some((new_key, v.clone()))
        })
        .collect();
    for (k, v) in additions {
        env.insert(k, v);
    }
    env
}

/// Captures the current process environment before `CHISLE_*` aliasing.
#[must_use]
pub fn raw_process_env() -> Env {
    std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
}

/// Non-empty environment value lookup.
#[must_use]
pub fn env_non_empty<'a>(env: &'a Env, key: &str) -> Option<&'a str> {
    env.get(key).map(String::as_str).filter(|v| !v.is_empty())
}

/// Current user's home directory, mirroring Node `os.homedir()`.
#[must_use]
pub fn home_dir(env: &Env) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(p) = env_non_empty(env, "USERPROFILE") {
            return PathBuf::from(p);
        }
        if let (Some(drive), Some(path)) = (
            env_non_empty(env, "HOMEDRIVE"),
            env_non_empty(env, "HOMEPATH"),
        ) {
            return PathBuf::from(format!("{drive}{path}"));
        }
        if let Some(p) = env_non_empty(env, "HOME") {
            return PathBuf::from(p);
        }
        PathBuf::from(".")
    }
    #[cfg(not(windows))]
    {
        if let Some(p) = env_non_empty(env, "HOME") {
            return PathBuf::from(p);
        }
        PathBuf::from(".")
    }
}

#[must_use]
pub fn claude_dir(env: &Env) -> PathBuf {
    env_non_empty(env, "CLAUDE_CONFIG_DIR")
        .map_or_else(|| home_dir(env).join(".claude"), PathBuf::from)
}

#[must_use]
pub fn opencode_dir(env: &Env, home_override: Option<&Path>) -> PathBuf {
    if let Some(dir) = env_non_empty(env, "OPENCODE_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    if let Some(xdg) = env_non_empty(env, "XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join("opencode");
    }
    let home = home_override.map_or_else(|| home_dir(env), Path::to_path_buf);
    home.join(".config").join("opencode")
}

#[must_use]
pub fn opencode_state_dir(env: &Env, home_override: Option<&Path>) -> PathBuf {
    env_non_empty(env, "PURITANICAL_STATE_DIR")
        .map_or_else(|| opencode_dir(env, home_override), PathBuf::from)
}

#[must_use]
pub fn copilot_dir(env: &Env) -> PathBuf {
    env_non_empty(env, "COPILOT_HOME").map_or_else(|| home_dir(env).join(".copilot"), PathBuf::from)
}

#[must_use]
pub fn config_dir_for(env: &Env, name: &str) -> PathBuf {
    if let Some(xdg) = env_non_empty(env, "XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join(name);
    }
    #[cfg(windows)]
    let base = env_non_empty(env, "APPDATA").map_or_else(
        || home_dir(env).join("AppData").join("Roaming"),
        PathBuf::from,
    );
    #[cfg(not(windows))]
    let base = home_dir(env).join(".config");
    base.join(name)
}

#[must_use]
pub fn config_dir(env: &Env) -> PathBuf {
    config_dir_for(env, NAME)
}

#[must_use]
pub fn old_config_dir(env: &Env) -> PathBuf {
    config_dir_for(env, OLD_NAME)
}

/// Renames `from` to `to` without following symlinks, if `from` exists and `to`
/// does not exist (nor is a broken symlink).
#[must_use]
pub fn move_if_absent(from: &Path, to: &Path) -> bool {
    if fs::symlink_metadata(from).is_err() {
        return false;
    }
    if to.exists() || is_link(to) {
        return false;
    }
    if let Some(parent) = to.parent()
        && fs::create_dir_all(parent).is_err()
    {
        return false;
    }
    fs::rename(from, to).is_ok()
}

/// Migrates pre-4.0.0 (`chisle`) state files from `from_dir` into `dir`.
#[must_use]
pub fn migrate_old_state(dir: &Path, from_dir: &Path) -> usize {
    let mut moved = 0;
    for entry in STATE_ENTRIES {
        let old = from_dir.join(entry.replace('@', OLD_NAME));
        let new = dir.join(entry.replace('@', NAME));
        if move_if_absent(&old, &new) {
            moved += 1;
        }
    }
    moved
}

/// Migrates `config.json` and old state out of the pre-4.0.0 config directory.
#[must_use]
pub fn migrate_old_config(env: &Env) -> usize {
    let old_dir = old_config_dir(env);
    let dir = config_dir(env);
    let mut moved = migrate_old_state(&dir, &old_dir);
    if move_if_absent(&old_dir.join("config.json"), &dir.join("config.json")) {
        moved += 1;
    }
    let _ = fs::remove_dir(&old_dir);
    moved
}

fn is_statusline_match(val: &Value, check: fn(&[u16]) -> bool) -> bool {
    let Some(obj) = val.as_object() else {
        return false;
    };
    if obj.len() != 2 || obj.get("type").and_then(Value::as_str) != Some("command") {
        return false;
    }
    let Some(cmd) = obj.get("command").and_then(Value::as_str) else {
        return false;
    };
    let units: Vec<u16> = cmd.encode_utf16().collect();
    check(&units)
}

#[must_use]
pub fn is_old_statusline(val: &Value) -> bool {
    is_statusline_match(val, is_old_statusline_command)
}

#[must_use]
pub fn is_owned_statusline(val: &Value) -> bool {
    is_statusline_match(val, is_owned_statusline_command)
}

/// Parses strict JSON or JSON with `//` / `/* */` comments and optional UTF-8 BOM.
#[must_use]
pub fn parse_json_loose(raw: &str) -> Option<Value> {
    let body = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        return Some(v);
    }
    let stripped = strip_comments(body);
    serde_json::from_str::<Value>(&stripped).ok()
}

fn strip_comments(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            out.push_str(&s[start..i]);
        } else if bytes[i..].starts_with(b"/*") {
            i += 2;
            while i + 1 < bytes.len() && !bytes[i..].starts_with(b"*/") {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            out.push(' ');
        } else if bytes[i..].starts_with(b"//") {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            out.push(' ');
        } else {
            let ch = s[i..].chars().next().expect("valid UTF-8 boundary");
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

#[must_use]
pub fn read_json_file(path: &Path, max_bytes: usize) -> Option<Value> {
    let raw = read_regular_file(path, max_bytes).ok().flatten()?;
    parse_json_loose(&raw)
}

fn read_user_config(env: &Env) -> Option<Value> {
    let raw = read_settings_text(&config_dir(env).join("config.json"))
        .ok()
        .flatten()?;
    serde_json::from_str::<Value>(&raw).ok()
}

/// Returns a pre-3.0.0 legacy intensity setting (`lite`/`full`/`ultra`) and its
/// source (`PURITANICAL_DEFAULT_MODE` or `config.json` path), if present.
#[must_use]
pub fn legacy_setting(env: &Env) -> Option<(String, String)> {
    if let Some(raw) = env_non_empty(env, "PURITANICAL_DEFAULT_MODE") {
        let lower = raw.to_ascii_lowercase();
        if LEGACY_MODES.contains(&lower.as_str()) {
            return Some((lower, "PURITANICAL_DEFAULT_MODE".to_string()));
        }
    }
    let cfg = read_user_config(env)?;
    let raw = cfg.get("defaultMode").and_then(Value::as_str)?;
    let lower = raw.to_ascii_lowercase();
    if LEGACY_MODES.contains(&lower.as_str()) {
        let p = config_dir(env).join("config.json");
        return Some((lower, p.to_string_lossy().into_owned()));
    }
    None
}

/// Resolves default mode (`"on"` or `"off"`): env -> user config -> `"on"`.
#[must_use]
pub fn default_mode(env: &Env) -> &'static str {
    if let Some(raw) = env_non_empty(env, "PURITANICAL_DEFAULT_MODE")
        && let Some(mode) = match_valid_mode(raw)
    {
        return mode;
    }
    if let Some(cfg) = read_user_config(env)
        && let Some(raw) = cfg.get("defaultMode").and_then(Value::as_str)
        && let Some(mode) = match_valid_mode(raw)
    {
        return mode;
    }
    "on"
}

fn match_valid_mode(raw: &str) -> Option<&'static str> {
    match raw.to_ascii_lowercase().as_str() {
        "off" => Some("off"),
        "on" => Some("on"),
        _ => None,
    }
}

/// Reads a bounded, symlink-refused mode flag file (`"on"` or `"off"`).
#[must_use]
pub fn read_flag(flag_path: &Path) -> Option<&'static str> {
    let text = read_regular_file(flag_path, MAX_FLAG_BYTES)
        .ok()
        .flatten()?;
    match_valid_mode(text.trim())
}

/// Reads `sections` (`{ prose, code }`) from user `config.json`, defaulting to true.
#[must_use]
pub fn sections(env: &Env) -> Sections {
    let Some(cfg) = read_user_config(env) else {
        return Sections::default();
    };
    let Some(sec) = cfg.get("sections").and_then(Value::as_object) else {
        return Sections::default();
    };
    Sections {
        prose: sec.get("prose").and_then(Value::as_bool).unwrap_or(true),
        code: sec.get("code").and_then(Value::as_bool).unwrap_or(true),
    }
}

/// Filters `## Heading` sections via `puritanical-core`, returning `content`
/// unchanged when nothing is suppressed.
#[must_use]
pub fn filter_sections(
    content: &str,
    sec: Sections,
    prose_headings: Option<&[&str]>,
    code_headings: Option<&[&str]>,
) -> String {
    if content.is_empty() || (sec.prose && sec.code) {
        return content.to_string();
    }
    let units: Vec<u16> = content.encode_utf16().collect();
    let p_owned: Option<Vec<Vec<u16>>> =
        prose_headings.map(|list| list.iter().map(|s| s.encode_utf16().collect()).collect());
    let c_owned: Option<Vec<Vec<u16>>> =
        code_headings.map(|list| list.iter().map(|s| s.encode_utf16().collect()).collect());
    let p_refs: Option<Vec<&[u16]>> = p_owned
        .as_ref()
        .map(|v| v.iter().map(Vec::as_slice).collect());
    let c_refs: Option<Vec<&[u16]>> = c_owned
        .as_ref()
        .map(|v| v.iter().map(Vec::as_slice).collect());
    core_filter_sections(
        &units,
        sec.prose,
        sec.code,
        p_refs.as_deref(),
        c_refs.as_deref(),
    )
    .map_or_else(|| content.to_string(), |out| String::from_utf16_lossy(&out))
}

/// Active Claude Code `outputStyle` (local -> project -> user precedence),
/// treating `"default"` as none.
#[must_use]
pub fn active_output_style(cwd: &Path, claude: &Path) -> Option<String> {
    let sources = [
        cwd.join(".claude").join("settings.local.json"),
        cwd.join(".claude").join("settings.json"),
        claude.join("settings.json"),
    ];
    for file in sources {
        let Some(json) = read_json_file(&file, MAX_CONFIG_BYTES) else {
            continue;
        };
        let Some(style) = json.get("outputStyle").and_then(Value::as_str) else {
            continue;
        };
        let trimmed = style.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.eq_ignore_ascii_case("default") {
            return None;
        }
        return Some(trimmed.to_string());
    }
    None
}

/// Explicit boolean `sections` keys from `config.json` (distinguishing absent
/// from explicitly `true`).
#[must_use]
pub fn explicit_sections(env: &Env) -> (Option<bool>, Option<bool>) {
    let Some(json) = read_json_file(&config_dir(env).join("config.json"), MAX_CONFIG_BYTES) else {
        return (None, None);
    };
    let Some(sec) = json.get("sections").and_then(Value::as_object) else {
        return (None, None);
    };
    (
        sec.get("prose").and_then(Value::as_bool),
        sec.get("code").and_then(Value::as_bool),
    )
}

/// Final prose/code decision for Claude Code hooks, yielding an unset `prose`
/// key to an active output style.
#[must_use]
pub fn resolve_sections(env: &Env, cwd: &Path, claude: &Path) -> ResolvedSections {
    let (explicit_prose, _) = explicit_sections(env);
    let base = sections(env);
    if explicit_prose.is_some() {
        return ResolvedSections {
            prose: base.prose,
            code: base.code,
            output_style: None,
        };
    }
    match active_output_style(cwd, claude) {
        Some(style) => ResolvedSections {
            prose: false,
            code: base.code,
            output_style: Some(style),
        },
        None => ResolvedSections {
            prose: base.prose,
            code: base.code,
            output_style: None,
        },
    }
}
