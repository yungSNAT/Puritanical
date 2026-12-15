// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Symlink-safe, bounded file reads and atomic private writes for Puritanical
//! hooks (`hooks/puritanical-config.js`), with equivalent protection on POSIX
//! and Windows.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Maximum bytes accepted from a user settings or config file (4 MiB).
pub const MAX_CONFIG_BYTES: usize = 4 * 1024 * 1024;
/// Maximum bytes accepted from a mode flag file.
pub const MAX_FLAG_BYTES: usize = 64;
/// Maximum bytes accepted from a compression state or ledger file (1 MiB).
pub const MAX_STATE_BYTES: usize = 1024 * 1024;

/// Result of reading a state file: distinguishes missing files (`NotFound`)
/// from unsafe entries (symlinks, reparse points, directories, oversized files).
#[derive(Debug, PartialEq, Eq)]
pub enum SafeRead {
    Ok(String),
    Missing,
    Unsafe,
}

/// Inspects `path` without following a final link and returns true if it is a
/// symlink or (on Windows) any reparse point.
#[must_use]
pub fn is_link(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    is_reparse_or_symlink(&meta)
}

#[cfg(windows)]
fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    meta.file_type().is_symlink() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// Reads at most `max_bytes` UTF-8 bytes from `file`, rejecting files that grow
/// past `max_bytes` whilst being read.
fn read_limited_text(mut file: File, max_bytes: usize) -> io::Result<Option<String>> {
    let limit = max_bytes.saturating_add(1);
    let mut buf = Vec::with_capacity(limit.min(64 * 1024));
    let mut take = (&mut file).take(limit as u64);
    take.read_to_end(&mut buf)?;
    if buf.len() > max_bytes {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

/// Reads a regular non-link file bounded to `max_bytes`, verifying descriptor
/// identity after open (POSIX: `O_NOFOLLOW | O_NONBLOCK` + `dev`/`ino`;
/// Windows: single-handle open with `FILE_FLAG_OPEN_REPARSE_POINT` + `GetFileType`
/// + `GetFileInformationByHandle`).
///
/// # Errors
/// Returns `io::Error` when the file does not exist or cannot be stat/opened.
#[cfg(unix)]
pub fn read_regular_file(path: &Path, max_bytes: usize) -> io::Result<Option<String>> {
    let before = fs::symlink_metadata(path)?;
    if is_reparse_or_symlink(&before) || !before.is_file() || before.len() > max_bytes as u64 {
        return Ok(None);
    }
    open_and_verify_regular(path, &before, max_bytes)
}

#[cfg(unix)]
fn open_and_verify_regular(
    path: &Path,
    before: &fs::Metadata,
    max_bytes: usize,
) -> io::Result<Option<String>> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let after = file.metadata()?;
    if !after.is_file()
        || after.dev() != before.dev()
        || after.ino() != before.ino()
        || after.len() > max_bytes as u64
    {
        return Ok(None);
    }
    read_limited_text(file, max_bytes)
}

/// Reads a regular non-reparse file bounded to `max_bytes` through one opened handle,
/// eliminating open-vs-inspect races on Windows.
///
/// # Errors
/// Returns `io::Error` when the file does not exist or cannot be opened/inspected.
#[cfg(windows)]
pub fn read_regular_file(path: &Path, max_bytes: usize) -> io::Result<Option<String>> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_TYPE_DISK,
        GetFileInformationByHandle, GetFileType,
    };
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let handle = file.as_raw_handle();
    let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
    // SAFETY: `file` owns a live OS handle and `info` is valid writable storage.
    // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
    let (ftype, info) = unsafe {
        let ftype = GetFileType(handle);
        let ok = GetFileInformationByHandle(handle, info.as_mut_ptr());
        (ftype, (ok != 0).then(|| info.assume_init()))
    };
    if ftype != FILE_TYPE_DISK {
        return Ok(None);
    }
    let Some(info) = info else {
        return Err(io::Error::last_os_error());
    };
    let bad_attrs = FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY;
    let size = (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow);
    if info.dwFileAttributes & bad_attrs != 0 || size > max_bytes as u64 {
        return Ok(None);
    }
    read_limited_text(file, max_bytes)
}

/// Reads a state file, separating `NotFound` from unsafe or unreadable entries.
#[must_use]
pub fn safe_read_text(path: &Path, max_bytes: usize) -> SafeRead {
    match read_regular_file(path, max_bytes) {
        Ok(Some(text)) => SafeRead::Ok(text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => SafeRead::Missing,
        Ok(None) | Err(_) => SafeRead::Unsafe,
    }
}

/// Resolves user-managed dotfile symlinks, then reads a bounded regular file.
///
/// # Errors
/// Returns `io::Error` when `path` cannot be resolved or read.
pub fn read_settings_text(path: &Path) -> io::Result<Option<String>> {
    let target = fs::canonicalize(path)?;
    read_regular_file(&target, MAX_CONFIG_BYTES)
}

/// Returns true if `path` does not exist or is a regular non-link file.
#[must_use]
pub fn replaceable_file(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(meta) => !is_reparse_or_symlink(&meta) && meta.is_file(),
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    }
}

/// Ensures `dir` exists (mode `0700` on POSIX) and every path segment beneath
/// `root` is a real directory, not a symlink or reparse point. `root` itself
/// may be a deliberate symlink (such as a stow-managed dotfiles directory).
/// On Unix, missing descendants are created through open directory descriptors
/// with `O_NOFOLLOW`; on Windows, each descendant segment is validated with
/// `symlink_metadata` before creation (handle-relative Windows directory
/// creation remains a separate follow-up).
#[must_use]
pub fn secure_directory(dir: &Path, root: Option<&Path>) -> bool {
    let dir_abs = absolute_clean(dir);
    let root_abs = root.map_or_else(|| dir_abs.clone(), absolute_clean);
    #[cfg(unix)]
    {
        secure_directory_unix(&dir_abs, &root_abs)
    }
    #[cfg(not(unix))]
    {
        secure_directory_non_unix(&dir_abs, &root_abs)
    }
}

#[cfg(unix)]
fn secure_directory_unix(dir_abs: &Path, root_abs: &Path) -> bool {
    let Ok(rel) = dir_abs.strip_prefix(root_abs) else {
        return false;
    };
    let mut current = root_abs.to_path_buf();
    for seg in rel {
        current.push(seg);
        match fs::symlink_metadata(&current) {
            Ok(st) if st.is_dir() => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return open_secure_dir_fd(dir_abs, Some(root_abs)).is_some();
            }
            _ => return false,
        }
    }
    if root_abs.is_dir() {
        return true;
    }
    open_secure_dir_fd(dir_abs, Some(root_abs)).is_some()
}

#[cfg(not(unix))]
fn secure_directory_non_unix(dir_abs: &Path, root_abs: &Path) -> bool {
    let Ok(rel) = dir_abs.strip_prefix(root_abs) else {
        return false;
    };
    if create_dir_private(root_abs).is_err() || !fs::metadata(root_abs).is_ok_and(|st| st.is_dir())
    {
        return false;
    }
    let mut current = root_abs.to_path_buf();
    for seg in rel {
        current.push(seg);
        match fs::symlink_metadata(&current) {
            Ok(st) if st.is_dir() && !is_reparse_or_symlink(&st) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let ok = match fs::create_dir(&current) {
                    Ok(()) => true,
                    Err(err) => err.kind() == io::ErrorKind::AlreadyExists,
                };
                if !ok
                    || !fs::symlink_metadata(&current)
                        .is_ok_and(|st| st.is_dir() && !is_reparse_or_symlink(&st))
                {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

pub(crate) fn absolute_clean(path: &Path) -> PathBuf {
    let raw = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map_or_else(|_| path.to_path_buf(), |cwd| cwd.join(path))
    };
    let mut out = PathBuf::new();
    for comp in raw.components() {
        if comp == std::path::Component::ParentDir {
            out.pop();
        } else {
            out.push(comp.as_os_str());
        }
    }
    out
}

fn create_dir_private(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut b = fs::DirBuilder::new();
        b.recursive(true).mode(0o700);
        b.create(dir)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir)
    }
}

/// Validates and resolves the directory holding a flag file. If the directory
/// itself is a symlink/reparse point, accepts it only when its target is a
/// directory owned by the current uid (POSIX) or inside `home` (Windows).
#[must_use]
pub fn flag_write_directory(flag_path: &Path, home: &Path, debug: bool) -> Option<PathBuf> {
    let dir = flag_path.parent().unwrap_or_else(|| Path::new("."));
    let meta = match fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(dir).ok()?;
            fs::symlink_metadata(dir).ok()?
        }
        Err(_) => return None,
    };
    if !is_reparse_or_symlink(&meta) {
        return meta.is_dir().then(|| dir.to_path_buf());
    }
    let resolved = fs::canonicalize(dir).ok()?;
    let target = fs::metadata(&resolved).ok()?;
    if !target.is_dir() {
        return reject_flag_dir("symlink target not a directory", debug);
    }
    if !linked_dir_permitted(&resolved, &target, home, debug) {
        return None;
    }
    Some(resolved)
}

#[cfg(unix)]
fn linked_dir_permitted(
    _resolved: &Path,
    target: &fs::Metadata,
    _home: &Path,
    debug: bool,
) -> bool {
    use std::os::unix::fs::MetadataExt;
    if target.uid() != rustix::process::getuid().as_raw() {
        reject_flag_dir("symlink target owned by different uid", debug);
        return false;
    }
    true
}

#[cfg(not(unix))]
fn linked_dir_permitted(resolved: &Path, _target: &fs::Metadata, home: &Path, debug: bool) -> bool {
    let Ok(home_real) = fs::canonicalize(home) else {
        reject_flag_dir("symlink target outside home dir", debug);
        return false;
    };
    if !resolved.starts_with(&home_real) {
        reject_flag_dir("symlink target outside home dir", debug);
        return false;
    }
    true
}

fn reject_flag_dir(reason: &str, debug: bool) -> Option<PathBuf> {
    if debug {
        let _ = writeln!(io::stderr(), "[puritanical] safeWriteFlag: {reason}");
    }
    None
}

/// Atomically writes a private `0600` mode flag file, refusing symlinks.
pub fn safe_write_flag(flag_path: &Path, content: &str, home: &Path, debug: bool) {
    let Some(real_dir) = flag_write_directory(flag_path, home, debug) else {
        return;
    };
    let Some(name) = flag_path.file_name().and_then(std::ffi::OsStr::to_str) else {
        return;
    };
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let nonce = fastrand::u64(..);
    let tmp_name = format!(
        ".puritanical-active.{}.{millis}.{nonce:x}",
        std::process::id()
    );
    #[cfg(unix)]
    {
        use rustix::fs::{CWD, Mode, OFlags, openat};
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        if let Ok(dir_fd) = openat(CWD, &real_dir, flags, Mode::empty()) {
            let _ = write_private_in_dir(&dir_fd, &tmp_name, name, content.as_bytes());
        }
    }
    #[cfg(not(unix))]
    {
        let dest = real_dir.join(name);
        if replaceable_file(&dest) {
            let tmp = real_dir.join(tmp_name);
            let _ = write_private_temp_and_rename(&tmp, &dest, content.as_bytes());
        }
    }
}

/// Atomically writes a private `0600` state file beneath `root`, binding writes
/// to the validated parent directory on POSIX and rechecking destination safety.
#[must_use]
pub fn safe_atomic_write(path: &Path, content: &str, root: Option<&Path>) -> bool {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let Some(name) = path.file_name().and_then(std::ffi::OsStr::to_str) else {
        return false;
    };
    let tmp_name = format!(
        "{name}.{}.{:012x}.tmp",
        std::process::id(),
        fastrand::u64(..) & 0xffff_ffff_ffff
    );
    #[cfg(unix)]
    {
        let Some(dir_fd) = open_secure_dir_fd(dir, root) else {
            return false;
        };
        if !replaceable_in_dir(&dir_fd, name) {
            return false;
        }
        write_private_in_dir(&dir_fd, &tmp_name, name, content.as_bytes()).is_ok()
    }
    #[cfg(not(unix))]
    {
        if !secure_directory(dir, root) || !replaceable_file(path) {
            return false;
        }
        let tmp = dir.join(tmp_name);
        write_private_temp_and_rename(&tmp, path, content.as_bytes()).is_ok()
    }
}

/// Removes entries named `names` inside `dir` beneath `root`, binding removals
/// to an open `O_NOFOLLOW` directory descriptor on Unix so a swapped directory
/// symlink cannot redirect deletions outside `root`.
pub fn remove_files_in_secure_dir(dir: &Path, root: &Path, names: &[String]) {
    if names.is_empty() {
        return;
    }
    #[cfg(unix)]
    if let Some(dir_fd) = open_secure_dir_fd(dir, Some(root)) {
        for name in names {
            let _ = rustix::fs::unlinkat(&dir_fd, name.as_str(), rustix::fs::AtFlags::empty());
        }
    }
    #[cfg(not(unix))]
    if secure_directory(dir, Some(root)) {
        for name in names {
            let _ = fs::remove_file(dir.join(name));
        }
    }
}

#[cfg(unix)]
fn open_secure_dir_fd(dir: &Path, root: Option<&Path>) -> Option<rustix::fd::OwnedFd> {
    use rustix::fs::{CWD, Mode, OFlags, mkdirat, openat};
    let dir_abs = absolute_clean(dir);
    let root_abs = root.map_or_else(|| dir_abs.clone(), absolute_clean);
    let rel = dir_abs.strip_prefix(&root_abs).ok()?;
    create_dir_private(&root_abs).ok()?;
    let root_real = fs::canonicalize(&root_abs).ok()?;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    let mut fd = openat(CWD, &root_real, flags, Mode::empty()).ok()?;
    for seg in rel {
        fd = match openat(&fd, seg, flags, Mode::empty()) {
            Err(rustix::io::Errno::NOENT) => {
                // A concurrent creator is harmless; accept only an opened directory.
                let _ = mkdirat(&fd, seg, Mode::RWXU);
                openat(&fd, seg, flags, Mode::empty())
            }
            result => result,
        }
        .ok()?;
    }
    Some(fd)
}

#[cfg(unix)]
struct DirTempCleanup<'a>(&'a rustix::fd::OwnedFd, &'a str, bool);

#[cfg(unix)]
impl Drop for DirTempCleanup<'_> {
    fn drop(&mut self) {
        if self.2 {
            let _ = rustix::fs::unlinkat(self.0, self.1, rustix::fs::AtFlags::empty());
        }
    }
}

#[cfg(unix)]
fn replaceable_in_dir(dir_fd: &rustix::fd::OwnedFd, name: &str) -> bool {
    use rustix::fs::{AtFlags, FileType, statat};
    match statat(dir_fd, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(st) => FileType::from_raw_mode(st.st_mode) == FileType::RegularFile,
        Err(e) => e == rustix::io::Errno::NOENT,
    }
}

#[cfg(unix)]
fn write_private_in_dir(
    dir_fd: &rustix::fd::OwnedFd,
    tmp: &str,
    dest: &str,
    bytes: &[u8],
) -> io::Result<()> {
    use rustix::fs::{Mode, OFlags, fchmod, openat, renameat};
    let mode = Mode::RUSR | Mode::WUSR;
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = openat(dir_fd, tmp, flags, mode).map_err(io::Error::from)?;
    let mut guard = DirTempCleanup(dir_fd, tmp, true);
    let mut file = File::from(fd);
    file.write_all(bytes)?;
    let _ = fchmod(&file, mode);
    drop(file);
    if !replaceable_in_dir(dir_fd, dest) {
        return Err(io::Error::other("destination is not a replaceable file"));
    }
    renameat(dir_fd, tmp, dir_fd, dest).map_err(io::Error::from)?;
    guard.2 = false;
    Ok(())
}

#[cfg(not(unix))]
struct TempCleanup<'a>(&'a Path, bool);

#[cfg(not(unix))]
impl Drop for TempCleanup<'_> {
    fn drop(&mut self) {
        if self.1 {
            let _ = fs::remove_file(self.0);
        }
    }
}

#[cfg(not(unix))]
fn write_private_temp_and_rename(tmp: &Path, dest: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(tmp)?;
    let mut guard = TempCleanup(tmp, true);
    file.write_all(bytes)?;
    drop(file);
    if !replaceable_file(dest) {
        return Err(io::Error::other("destination is not a replaceable file"));
    }
    fs::rename(tmp, dest)?;
    guard.1 = false;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_limited_rejects_oversized_and_absolute_clean_normalizes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("big.txt");
        fs::write(&file, "0123456789").unwrap();
        let f = File::open(&file).unwrap();
        assert_eq!(read_limited_text(f, 5).unwrap(), None);
        let f2 = File::open(&file).unwrap();
        assert_eq!(
            read_limited_text(f2, 10).unwrap().as_deref(),
            Some("0123456789")
        );

        let cleaned = absolute_clean(Path::new("./a/b/../c"));
        assert!(cleaned.is_absolute());
        assert!(cleaned.ends_with(Path::new("a").join("c")));
    }

    #[cfg(unix)]
    #[test]
    fn open_and_verify_rejects_mismatched_inode_and_dir_recheck_cleans_temp() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.txt");
        let b = dir.path().join("b.txt");
        fs::write(&a, "one").unwrap();
        fs::write(&b, "two").unwrap();
        let meta_a = fs::symlink_metadata(&a).unwrap();
        assert_eq!(open_and_verify_regular(&b, &meta_a, 64).unwrap(), None);

        let link = dir.path().join("dest.link");
        symlink(&a, &link).unwrap();
        let dir_fd = open_secure_dir_fd(dir.path(), Some(dir.path())).unwrap();
        assert!(write_private_in_dir(&dir_fd, "tmp.file", "dest.link", b"hi").is_err());
        assert!(!dir.path().join("tmp.file").exists());
        assert!(!safe_atomic_write(Path::new("/"), "x", Some(dir.path())));
    }

    #[cfg(unix)]
    #[test]
    fn rooted_writes_create_nested_directories_without_traversing_links() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let link = root.path().join("linked");
        symlink(other.path(), &link).unwrap();

        assert!(!safe_atomic_write(
            &link.join("child/data"),
            "x",
            Some(root.path())
        ));
        assert!(!secure_directory(&link.join("child"), Some(root.path())));
        assert!(!secure_directory(
            &other.path().join("outside"),
            Some(root.path())
        ));
        assert!(fs::read_dir(other.path()).unwrap().next().is_none());

        let victim = other.path().join("keep.txt");
        fs::write(&victim, "stay").unwrap();
        remove_files_in_secure_dir(&link, root.path(), &["keep.txt".to_string()]);
        assert!(victim.is_file());
        fs::remove_file(&victim).unwrap();

        let fresh = other.path().join("new-root");
        assert!(secure_directory(&fresh, Some(&fresh)));
        assert!(fresh.is_dir());

        let root_link = other.path().join("root-link");
        symlink(root.path(), &root_link).unwrap();
        let allowed = root_link.join("nested/child/data");
        assert!(safe_atomic_write(&allowed, "x", Some(&root_link)));
        assert_eq!(fs::read_to_string(allowed).unwrap(), "x");
    }

    #[cfg(windows)]
    #[test]
    fn write_temp_recheck_cleans_up_when_dest_is_dir() {
        let dir = tempfile::tempdir().unwrap();
        let subdir = dir.path().join("dest-dir");
        fs::create_dir(&subdir).unwrap();
        let tmp = dir.path().join("tmp.file");
        assert!(write_private_temp_and_rename(&tmp, &subdir, b"hi").is_err());
        assert!(!tmp.exists());
    }
}
