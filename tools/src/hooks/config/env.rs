// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Environment resolution (`CHISLE_*` aliasing, case-insensitive Windows lookup)
//! and OS account lookups (`os.homedir()`, `os.userInfo().username`).

use std::collections::BTreeMap;
use std::path::PathBuf;

/// Environment map passed through hook entrypoints.
pub type Env = BTreeMap<String, String>;

/// Environment lookup: case-insensitive on Windows, case-sensitive on Unix.
#[must_use]
pub fn env_get<'a>(env: &'a Env, key: &str) -> Option<&'a str> {
    #[cfg(windows)]
    {
        env.get(key)
            .or_else(|| {
                env.iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(key))
                    .map(|(_, v)| v)
            })
            .map(String::as_str)
    }
    #[cfg(not(windows))]
    {
        env.get(key).map(String::as_str)
    }
}

/// Non-empty environment value lookup.
#[must_use]
pub fn env_non_empty<'a>(env: &'a Env, key: &str) -> Option<&'a str> {
    env_get(env, key).filter(|v| !v.is_empty())
}

/// Applies `CHISLE_*` -> `PURITANICAL_*` fallback aliasing matching `aliasOldEnv`.
/// A present `PURITANICAL_*` key (even empty) always wins over `CHISLE_*`.
#[must_use]
pub fn alias_old_env(mut env: Env) -> Env {
    let additions: Vec<(String, String)> = env
        .iter()
        .filter_map(|(k, v)| {
            #[cfg(windows)]
            let new_key = {
                let head = k.as_bytes().get(..7)?;
                if !head.eq_ignore_ascii_case(b"CHISLE_") {
                    return None;
                }
                format!("PURITANICAL_{}", k[7..].to_ascii_uppercase())
            };
            #[cfg(not(windows))]
            let new_key = format!("PURITANICAL_{}", k.strip_prefix("CHISLE_")?);
            env_get(&env, &new_key)
                .is_none()
                .then_some((new_key, v.clone()))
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
        .filter_map(|(k, v)| {
            let key = k.into_string().ok()?;
            let val = v.into_string().ok()?;
            #[cfg(windows)]
            let key = key.to_ascii_uppercase();
            Some((key, val))
        })
        .collect()
}

#[cfg(unix)]
fn unix_passwd_for(uid: u32) -> Option<(String, PathBuf)> {
    use std::ffi::CStr;
    let mut pwd = std::mem::MaybeUninit::<libc::passwd>::zeroed();
    let mut buf = vec![0u8; 4096];
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: `pwd`, `buf`, and `result` are valid writable buffers for `getpwuid_r`.
    // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
    let rc = unsafe {
        libc::getpwuid_r(
            uid,
            pwd.as_mut_ptr(),
            buf.as_mut_ptr().cast::<libc::c_char>(),
            buf.len(),
            &raw mut result,
        )
    };
    // SAFETY: `pwd` was zero-initialized and populated by `getpwuid_r` on success.
    // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
    let entry = unsafe { pwd.assume_init() };
    if rc != 0 || result.is_null() || entry.pw_name.is_null() || entry.pw_dir.is_null() {
        return None;
    }
    // SAFETY: `getpwuid_r` succeeded with non-null `pw_name` and `pw_dir` pointing into `buf`.
    // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
    let (name, dir) = unsafe {
        let n = CStr::from_ptr(entry.pw_name).to_string_lossy().into_owned();
        let d = CStr::from_ptr(entry.pw_dir).to_string_lossy().into_owned();
        (n, d)
    };
    (!dir.is_empty()).then(|| (name, PathBuf::from(dir)))
}

/// Current OS account home directory (mirroring `os.homedir()` when env is unset).
#[must_use]
pub fn os_home_dir() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        unix_passwd_for(rustix::process::getuid().as_raw()).map(|(_, d)| d)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        use windows_sys::Win32::Security::TOKEN_QUERY;
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        use windows_sys::Win32::UI::Shell::GetUserProfileDirectoryW;
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: `GetCurrentProcess` returns a valid pseudo-handle; `token` receives the opened handle.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
            return None;
        }
        let mut len: u32 = 260;
        let mut buf = vec![0u16; len as usize];
        // SAFETY: `token` is a live handle and `buf` has capacity `len`.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        let ok = unsafe {
            let mut ok = GetUserProfileDirectoryW(token, buf.as_mut_ptr(), &raw mut len);
            if ok == 0 && len as usize > buf.len() {
                buf.resize(len as usize, 0);
                ok = GetUserProfileDirectoryW(token, buf.as_mut_ptr(), &raw mut len);
            }
            CloseHandle(token);
            ok
        };
        if ok == 0 || len <= 1 {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(PathBuf::from(String::from_utf16_lossy(&buf[..end])))
    }
}

/// Current OS account username (mirroring `os.userInfo().username`).
#[must_use]
pub fn os_username() -> Option<String> {
    #[cfg(unix)]
    {
        unix_passwd_for(rustix::process::getuid().as_raw())
            .map(|(n, _)| n)
            .filter(|n| !n.is_empty())
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::WindowsProgramming::GetUserNameW;
        let mut len: u32 = 257;
        let mut buf = vec![0u16; len as usize];
        // SAFETY: `buf` has capacity `len` UTF-16 code units.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        let ok = unsafe { GetUserNameW(buf.as_mut_ptr(), &raw mut len) };
        if ok == 0 || len <= 1 {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let name = String::from_utf16_lossy(&buf[..end]);
        (!name.is_empty()).then_some(name)
    }
}

/// Resolves home directory with an injectable OS-account fallback (never `"."`).
pub fn home_dir_with(env: &Env, fallback: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(p) = env_non_empty(env, "USERPROFILE") {
            return Some(PathBuf::from(p));
        }
        if let (Some(drive), Some(path)) = (
            env_non_empty(env, "HOMEDRIVE"),
            env_non_empty(env, "HOMEPATH"),
        ) {
            return Some(PathBuf::from(format!("{drive}{path}")));
        }
        if let Some(p) = env_non_empty(env, "HOME") {
            return Some(PathBuf::from(p));
        }
        fallback()
    }
    #[cfg(not(windows))]
    {
        env_non_empty(env, "HOME")
            .map(PathBuf::from)
            .or_else(fallback)
    }
}

/// Current user's home directory, mirroring Node `os.homedir()`.
#[must_use]
pub fn home_dir(env: &Env) -> Option<PathBuf> {
    home_dir_with(env, os_home_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn unix_passwd_lookup_handles_current_and_missing_uid() {
        let cur = unix_passwd_for(rustix::process::getuid().as_raw());
        assert!(cur.is_some());
        assert!(os_username().is_some());
        assert_eq!(unix_passwd_for(u32::MAX - 1), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_os_account_helpers_return_profile_and_name() {
        assert!(os_home_dir().is_some());
        assert!(os_username().is_some());
    }
}
