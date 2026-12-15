// SPDX-License-Identifier: Apache-2.0 AND MIT

//! `PreToolUse` command rewriter, Antigravity command rewriter, dependency guard
//! and wrapped command runner ported from `hooks/puritanical-run.js`.

mod deps;
mod exec;
mod shell;

pub use deps::{added_packages, guard_denial};
pub use exec::run_wrapped;
pub use shell::{
    antigravity_guarded, guard_words, guarded_programs, quote_posix, rewrite_command, segments,
};

use crate::hooks::config::{
    Env, alias_old_env, claude_dir, default_mode, env_get, home_dir, read_flag, read_settings_text,
};
use crate::js;
use serde_json::{Value, json};
use std::io;
use std::path::Path;

fn launcher_str(exe_path: Option<&Path>) -> Option<&str> {
    exe_path
        .and_then(Path::to_str)
        .filter(|s| s.starts_with('/'))
}

fn claude_wrap_allowed(payload: &Value, env: &Env, is_win: bool) -> bool {
    let is_bash = payload.get("tool_name").and_then(Value::as_str) == Some("Bash");
    if is_win
        || !is_bash
        || env_get(env, "PURITANICAL_COMPRESS") == Some("0")
        || env_get(env, "PURITANICAL_COMPRESS_FILTERS") == Some("0")
        || env_get(env, "PURITANICAL_COMPRESS_WRAP") == Some("0")
    {
        return false;
    }
    payload.get("permission_mode").and_then(Value::as_str) == Some("bypassPermissions")
        || env_get(env, "PURITANICAL_COMPRESS_WRAP") == Some("1")
}

fn claude_wrap_command(
    payload: &Value,
    exe_path: Option<&Path>,
    env: &Env,
    is_win: bool,
) -> Option<String> {
    if !claude_wrap_allowed(payload, env, is_win) {
        return None;
    }
    let cdir = claude_dir(env)?;
    if read_flag(&cdir.join(".puritanical-active"))? == "off" {
        return None;
    }
    let tool_input = payload.get("tool_input");
    let cmd = tool_input?.get("command").and_then(Value::as_str)?;
    let prefix = format!("{} hook run -- ", quote_posix(launcher_str(exe_path)?));
    let cwd = payload.get("cwd").and_then(Value::as_str).map(Path::new);
    let next = rewrite_command(cmd, &prefix, &guarded_programs(cwd, &cdir))?;
    let mut updated = tool_input
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    updated.insert("command".to_string(), Value::String(next));
    Some(js::stringify(
        &json!({
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "updatedInput": Value::Object(updated),
            }
        }),
        0,
    ))
}

/// Evaluates the Claude Code `PreToolUse` hook over raw stdin text.
#[must_use]
pub fn claude_hook(
    input: &str,
    exe_path: Option<&Path>,
    raw_env: &Env,
    is_win: bool,
) -> Option<String> {
    let body = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let payload = js::parse_json_keep_lone(body)?;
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
    if env_get(&env, "PURITANICAL_GUARD_DEPS") == Some("1")
        && is_shell
        && let Some(cmd) = command
        && let Some(denial) = guard_denial(cmd, &env)
    {
        return Some(js::stringify(
            &json!({
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "deny",
                    "permissionDecisionReason": denial,
                }
            }),
            0,
        ));
    }
    claude_wrap_command(&payload, exe_path, &env, is_win)
}

fn cli_settings(payload: &Value, home: &Path) -> Option<Value> {
    let cli = home.join(".gemini").join("antigravity-cli");
    let raw_home = home.to_string_lossy();
    let home_str = raw_home.trim_end_matches('/');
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
pub fn antigravity_answer(
    input: &str,
    exe_path: Option<&Path>,
    raw_env: &Env,
    is_win: bool,
) -> String {
    match antigravity_rewrite(input, exe_path, raw_env, is_win) {
        Some(cmd) => js::stringify(
            &json!({ "decision": "allow", "overwrite": { "CommandLine": cmd } }),
            0,
        ),
        None => js::stringify(&json!({ "decision": "allow" }), 0),
    }
}

fn json_truthy(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(false) => false,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn antigravity_rewrite(
    input: &str,
    exe_path: Option<&Path>,
    raw_env: &Env,
    is_win: bool,
) -> Option<String> {
    let opted_in = env_get(raw_env, "PURITANICAL_ANTIGRAVITY_WRAP") == Some("1");
    let env = alias_old_env(raw_env.clone());
    if is_win
        || !opted_in
        || env_get(&env, "PURITANICAL_COMPRESS") == Some("0")
        || env_get(&env, "PURITANICAL_COMPRESS_FILTERS") == Some("0")
        || default_mode(&env) == "off"
    {
        return None;
    }
    let body = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let payload = js::parse_json_keep_lone(body)?;
    let call = payload.get("toolCall")?.as_object()?;
    if call.get("name").and_then(Value::as_str) != Some("run_command") {
        return None;
    }
    let args = call.get("args")?.as_object()?;
    if args.get("IsDaemon").is_some_and(json_truthy) {
        return None;
    }
    let cmd = args.get("CommandLine").and_then(Value::as_str)?;
    let home = home_dir(&env)?;
    let settings = cli_settings(&payload, &home)?;
    let state = home.join(".gemini").join("config");
    let prefix = format!(
        "{} hook run --state-dir {} -- ",
        quote_posix(launcher_str(exe_path)?),
        quote_posix(state.to_str()?)
    );
    rewrite_command(
        cmd,
        &prefix,
        &antigravity_guarded(settings.get("permissions")),
    )
}

#[cfg(test)]
mod tests {
    use super::json_truthy;
    use serde_json::json;

    #[test]
    fn json_truthy_matches_js_coercion() {
        for falsy in [json!(null), json!(false), json!(0), json!(-0.0), json!("")] {
            assert!(!json_truthy(&falsy));
        }
        for truthy in [json!(true), json!(1), json!("yes"), json!([]), json!({})] {
            assert!(json_truthy(&truthy));
        }
    }
}
