// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Windows program resolution and command-line quoting helpers ported from
//! `hooks/puritanical-config.js` (`quoteWin`, `shellArg`, `findProgram`,
//! `launchPlan`).

#[cfg(windows)]
use std::path::Path;

/// How to start a command on Windows or POSIX without shell injection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchPlan {
    Exec {
        file: String,
        args: Vec<String>,
        shell: bool,
    },
    Error(&'static str),
}

/// Windows argv quoting in one pass: inside quotes, `n` backslashes before a
/// quote become `2n+1` plus the quote, `n` at the end become `2n`, others stay.
#[must_use]
pub fn quote_win(arg: &str) -> String {
    let needs_quote = arg.is_empty()
        || arg.chars().any(|c| {
            c.is_whitespace()
                || matches!(c, '"' | '&' | '|' | '<' | '>' | '^' | '(' | ')' | '%' | '!')
        });
    if !needs_quote {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut run = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            run += 1;
            continue;
        }
        let count = if ch == '"' { 2 * run + 1 } else { run };
        for _ in 0..count {
            out.push('\\');
        }
        out.push(ch);
        run = 0;
    }
    for _ in 0..(2 * run) {
        out.push('\\');
    }
    out.push('"');
    out
}

fn pct(s: &str) -> String {
    s.replace('%', "%%cd:~,%")
}

fn caret_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '(' | ')' | '!' | '^' | '"' | '<' | '>' | '&' | '|') {
            out.push('^');
        }
        out.push(ch);
    }
    out
}

/// Escapes one argument for a line `cmd.exe` reads and a `.cmd`/`.bat` shim
/// reads again via `%*`.
#[must_use]
pub fn shell_arg(arg: &str) -> String {
    pct(&caret_escape(&caret_escape(&quote_win(arg))))
}

/// Resolves `name` across `path_var` directories and `path_ext` suffixes.
pub fn find_program<F>(name: &str, path_var: &str, path_ext: &str, mut exists: F) -> Option<String>
where
    F: FnMut(&str) -> bool,
{
    let exts: Vec<&str> = path_ext.split(';').filter(|s| !s.is_empty()).collect();
    let has_sep = name.contains('\\') || name.contains('/');
    let dirs: Vec<String> = if has_sep {
        vec![String::new()]
    } else {
        path_var
            .replace('"', "")
            .split(';')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    };
    let name_ext = win_extname(name);
    let has_known_ext = exts.iter().any(|e| e.eq_ignore_ascii_case(name_ext));
    let suffixes: Vec<&str> = if has_known_ext { vec![""] } else { exts };
    for dir in &dirs {
        for ext in &suffixes {
            let file = if dir.is_empty() {
                format!("{name}{ext}")
            } else {
                win_join(dir, &format!("{name}{ext}"))
            };
            if exists(&file) {
                return Some(file);
            }
        }
    }
    None
}

fn win_extname(name: &str) -> &str {
    let tail = name.rsplit(['\\', '/']).next().unwrap_or(name);
    match tail.rfind('.') {
        Some(idx) if idx > 0 => &tail[idx..],
        _ => "",
    }
}

fn win_join(dir: &str, leaf: &str) -> String {
    let trimmed = dir.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        format!("\\{leaf}")
    } else {
        format!("{trimmed}\\{leaf}")
    }
}

/// Resolves a Windows command name against `PATH` and `PATHEXT` on the live machine.
#[cfg(windows)]
#[must_use]
pub fn find_on_path(name: &str, path_var: &str, path_ext: &str) -> Option<String> {
    let ext = if path_ext.is_empty() {
        ".COM;.EXE;.BAT;.CMD"
    } else {
        path_ext
    };
    find_program(name, path_var, ext, |candidate| {
        match std::fs::metadata(Path::new(candidate)) {
            Ok(st) => st.is_file(),
            Err(e) => e.kind() == std::io::ErrorKind::PermissionDenied,
        }
    })
}

/// Computes how to spawn `cmd` safely (directly for executables, escaped via
/// `cmd.exe` only for Windows `.cmd`/`.bat` shims).
pub fn launch_plan<F>(cmd: &[String], is_win: bool, mut find: F) -> LaunchPlan
where
    F: FnMut(&str) -> Option<String>,
{
    let Some((first, rest)) = cmd.split_first() else {
        return LaunchPlan::Error("missing command");
    };
    let file = if is_win { find(first) } else { None };
    if is_win && file.is_none() && !first.contains('\\') && !first.contains('/') {
        return LaunchPlan::Error("not found on PATH");
    }
    let Some(resolved) = file else {
        return LaunchPlan::Exec {
            file: first.clone(),
            args: rest.to_vec(),
            shell: false,
        };
    };
    let is_batch = resolved
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"));
    if !is_batch {
        return LaunchPlan::Exec {
            file: resolved,
            args: rest.to_vec(),
            shell: false,
        };
    }
    if rest.iter().any(|a| a.contains('\r') || a.contains('\n')) {
        return LaunchPlan::Error("a .cmd or .bat shim cannot take an argument with a line break");
    }
    let mut parts = Vec::with_capacity(rest.len() + 1);
    parts.push(pct(&format!("\"{resolved}\"")));
    for a in rest {
        parts.push(shell_arg(a));
    }
    LaunchPlan::Exec {
        file: parts.join(" "),
        args: Vec::new(),
        shell: true,
    }
}
