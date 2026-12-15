// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Opt-in dependency-addition guard (`PURITANICAL_GUARD_DEPS=1`) ported from
//! `hooks/puritanical-run.js`.

use crate::hooks::config::{Env, env_get};
use crate::hooks::run::shell::segments;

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

fn is_word_assign(tok: &str) -> bool {
    let Some((lhs, _)) = tok.split_once('=') else {
        return false;
    };
    !lhs.is_empty() && lhs.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn extract_segment_packages(seg: &str, pkgs: &mut Vec<String>) {
    let head = seg.split('|').next().unwrap_or("");
    let mut w = words(head);
    let drop_n = w.iter().take_while(|tok| is_word_assign(tok)).count();
    w.drain(..drop_n);
    if w.len() < 2 || !is_adds_cmd(&w[0], &w[1]) {
        return;
    }
    let tool = &w[0];
    let rest = &w[2..];
    if rest
        .iter()
        .any(|a| matches!(a.as_str(), "-g" | "--global" | "--dry-run"))
    {
        return;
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

/// Package names added by a shell command (`PURITANICAL_GUARD_DEPS=1`).
#[must_use]
pub fn added_packages(text: &str) -> Vec<String> {
    let command = text.replace("\\\n", " ");
    let Some(segs) = segments(&command) else {
        return Vec::new();
    };
    let mut pkgs = Vec::new();
    for (start, end) in segs {
        extract_segment_packages(&command[start..end], &mut pkgs);
    }
    pkgs
}

#[must_use]
pub fn guard_denial(command: &str, env: &Env) -> Option<String> {
    let allowed: Vec<String> = env_get(env, "PURITANICAL_GUARD_DEPS_ALLOW")
        .unwrap_or("")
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
