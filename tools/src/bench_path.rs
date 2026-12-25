// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Windows executable and `.cmd`/`.bat` shim resolution on a child's `PATH`.
//! Uses `std::env::split_paths` for `&OsStr` handling and quoted semicolons,
//! leaving `hooks::config::win_launch` untouched.

use crate::Ctx;
use std::ffi::{OsStr, OsString};
use std::path::Path;
#[cfg(any(windows, test))]
use std::path::{Component, PathBuf};

/// Returns the child's `PATH` (case-insensitive), preferring the last matching
/// entry in `extra`, then `ctx.env`.
#[cfg(any(windows, test))]
pub(super) fn find_path_env<'a>(ctx: &'a Ctx, extra: &'a [(&str, &Path)]) -> Option<&'a OsStr> {
    extra
        .iter()
        .rev()
        .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
        .map(|(_, v)| v.as_os_str())
        .or_else(|| {
            ctx.env
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
                .map(|(_, v)| OsStr::new(v))
        })
}

/// Resolves a bare command name (no path separators and no extension) against
/// `path` using Windows executable precedence (`.exe`, `.cmd`, `.bat`),
/// returning the first regular file found.
#[cfg(any(windows, test))]
pub(super) fn resolve_in_path(program: &OsStr, path: &OsStr) -> Option<PathBuf> {
    let p = Path::new(program);
    let mut comps = p.components();
    if !matches!(
        (comps.next(), comps.next()),
        (Some(Component::Normal(name)), None) if name == program
    ) || p.extension().is_some()
    {
        return None;
    }
    for dir in std::env::split_paths(path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for ext in ["exe", "cmd", "bat"] {
            let mut file = program.to_os_string();
            file.push(".");
            file.push(ext);
            let candidate = dir.join(file);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(windows)]
// Skipped for `cargo-mutants` because the Linux runner never compiles Windows.
#[cfg_attr(false, mutants::skip)]
pub(super) fn program_for_os(ctx: &Ctx, program: &OsStr, extra: &[(&str, &Path)]) -> OsString {
    find_path_env(ctx, extra)
        .and_then(|path| resolve_in_path(program, path))
        .map_or_else(|| program.to_os_string(), PathBuf::into_os_string)
}

#[cfg(not(windows))]
pub(super) fn program_for_os(_ctx: &Ctx, program: &OsStr, _extra: &[(&str, &Path)]) -> OsString {
    program.to_os_string()
}
