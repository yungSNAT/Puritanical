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
    // SAFETY: lookup receives valid writable storage and delegates entirely to
    // getpwuid_r, whose successful result references that storage.
    // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
    unsafe {
        unix_passwd_from(|pwd, buf, result| {
            libc::getpwuid_r(
                uid,
                pwd.as_mut_ptr(),
                buf.as_mut_ptr().cast::<libc::c_char>(),
                buf.len(),
                result,
            )
        })
    }
}

/// # Safety
/// A successful lookup must follow `getpwuid_r`'s initialization and pointer
/// lifetime contract for the supplied entry, buffer and result.
#[cfg(unix)]
unsafe fn unix_passwd_from(
    lookup: impl FnOnce(
        &mut std::mem::MaybeUninit<libc::passwd>,
        &mut [u8],
        &mut *mut libc::passwd,
    ) -> libc::c_int,
) -> Option<(String, PathBuf)> {
    use std::ffi::CStr;
    let mut pwd = std::mem::MaybeUninit::<libc::passwd>::zeroed();
    let mut buf = vec![0u8; 4096];
    let mut result = std::ptr::null_mut();
    let rc = lookup(&mut pwd, &mut buf, &mut result);
    if rc != 0 || result.is_null() {
        return None;
    }
    // SAFETY: success with a non-null result guarantees an initialized entry.
    // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
    let entry = unsafe { pwd.assume_init() };
    if entry.pw_name.is_null() || entry.pw_dir.is_null() {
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
    fn unix_passwd_lookup_returns_the_current_account() {
        let cur = unix_passwd_for(rustix::process::getuid().as_raw());
        assert!(cur.is_some());
        assert!(os_username().is_some());
    }

    #[cfg(unix)]
    #[test]
    fn unix_passwd_lookup_handles_missing_and_failed_results() {
        // SAFETY: each stub populates `pwd` with static C strings or null
        // pointers and sets `*result` according to the `getpwuid_r` contract.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        unsafe {
            assert_eq!(
                unix_passwd_from(|pwd, _, _| {
                    let entry = pwd.assume_init_mut();
                    entry.pw_name = c"fixture".as_ptr().cast_mut();
                    entry.pw_dir = c"/fixture".as_ptr().cast_mut();
                    0
                }),
                None
            );
            assert_eq!(
                unix_passwd_from(|pwd, _, result| {
                    pwd.assume_init_mut().pw_dir = c"/fixture".as_ptr().cast_mut();
                    *result = pwd.as_mut_ptr();
                    0
                }),
                None
            );
            assert_eq!(
                unix_passwd_from(|pwd, _, result| {
                    pwd.assume_init_mut().pw_name = c"fixture".as_ptr().cast_mut();
                    *result = pwd.as_mut_ptr();
                    0
                }),
                None
            );
            assert_eq!(
                unix_passwd_from(|pwd, _, result| {
                    let entry = pwd.assume_init_mut();
                    entry.pw_name = c"fixture".as_ptr().cast_mut();
                    entry.pw_dir = c"/fixture".as_ptr().cast_mut();
                    *result = pwd.as_mut_ptr();
                    libc::ERANGE
                }),
                None
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_os_account_helpers_return_profile_and_name() {
        assert!(os_home_dir().is_some());
        assert!(os_username().is_some());
    }
}
