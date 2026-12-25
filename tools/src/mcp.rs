// SPDX-License-Identifier: Apache-2.0

//! `mcp`: a stdio MCP server with read-only tools. Newline-delimited JSON-RPC
//! for clients of the stateless 2026-07-28 revision (`server/discover`, the
//! version in each request's `_meta`) and of the 2025-06-18 and 2025-11-25 revisions that open
//! with `initialize`.
//!
//! Hostile input: a message over `MAX_MESSAGE` bytes is refused unread, every
//! path must name a file inside the working root through no symbolic link or
//! junction, the file opened must be inside it too (`opened_inside` gives
//! each OS's guarantee), a file is read up to `MAX_FILE` bytes, and no tool
//! starts a process or writes a file.

use crate::report::{self, Args};
use serde_json::{Value, json};
use std::io::{BufRead, Read, Write};
use std::path::{Component, Path, PathBuf};

/// The largest message accepted, newline included.
pub const MAX_MESSAGE: usize = 1 << 20;
/// The largest file a tool reads.
pub const MAX_FILE: u64 = 16 << 20;
const MODERN: &str = "2026-07-28";
// Not 2025-03-26: it requires JSON-RPC batches, which this server refuses.
const LEGACY: [&str; 2] = ["2025-11-25", "2025-06-18"];
const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const AUDIT: &str = include_str!("../../skills/puritanical-audit/SKILL.md");

/// A JSON-RPC error: code, message and optional data.
type Fail = (i64, String, Option<Value>);

/// The `mcp` command: serves `input` from the working root `cwd`. Returns the
/// exit status.
pub fn main(
    cwd: std::io::Result<PathBuf>,
    input: impl BufRead,
    output: impl Write,
    mut stderr: impl Write,
) -> u8 {
    match cwd.and_then(|root| serve(&root, input, output)) {
        Ok(()) => 0,
        Err(e) => {
            let _ = writeln!(stderr, "puritanical-tools mcp: {e}");
            1
        }
    }
}

/// Answers each request in `input` until it ends.
///
/// # Errors
/// The root cannot be resolved, or reading or writing fails.
pub fn serve(root: &Path, mut input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
    let root = root.canonicalize()?;
    loop {
        let mut line = Vec::new();
        let limit = MAX_MESSAGE as u64 + 1;
        if input.by_ref().take(limit).read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        let reply = if line.len() > MAX_MESSAGE {
            if line.last() != Some(&b'\n') {
                skip_line(&mut input)?;
            }
            Some(reply(
                &Value::Null,
                Err((-32600, "message too large".into(), None)),
            ))
        } else {
            handle(&root, &line)
        };
        if let Some(r) = reply {
            writeln!(output, "{r}")?;
            output.flush()?;
        }
    }
}

/// Discards the rest of an oversized line without holding it.
fn skip_line(input: &mut impl BufRead) -> std::io::Result<()> {
    let mut sink = Vec::new();
    loop {
        sink.clear();
        let n = input.by_ref().take(1 << 16).read_until(b'\n', &mut sink)?;
        if n == 0 || sink.last() == Some(&b'\n') {
            return Ok(());
        }
    }
}

fn reply(id: &Value, result: Result<Value, Fail>) -> String {
    match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, message, data)) => {
            let mut error = json!({"code": code, "message": message});
            if let Some(data) = data {
                error["data"] = data;
            }
            json!({"jsonrpc": "2.0", "id": id, "error": error})
        }
    }
    .to_string()
}

/// One message: a reply for a request, none for a notification.
fn handle(root: &Path, line: &[u8]) -> Option<String> {
    if line.trim_ascii().is_empty() {
        return None;
    }
    let Ok(msg) = serde_json::from_slice::<Value>(line) else {
        return Some(reply(
            &Value::Null,
            Err((-32700, "parse error".into(), None)),
        ));
    };
    // A response from the client is never answered (this server sends no
    // requests, so it has nothing to match it with).
    if msg.get("method").is_none() && (msg.get("result").is_some() || msg.get("error").is_some()) {
        return None;
    }
    let id = msg.get("id").cloned();
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        let id = id.unwrap_or(Value::Null);
        return Some(reply(&id, Err((-32600, "invalid request".into(), None))));
    };
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    Some(reply(&id?, respond(root, method, &params)))
}

fn info() -> Value {
    json!({"name": "puritanical-tools", "version": env!("CARGO_PKG_VERSION")})
}

fn respond(root: &Path, method: &str, params: &Value) -> Result<Value, Fail> {
    let requested = params.pointer("/_meta").and_then(|m| m.get(VERSION_KEY));
    if let Some(v) = requested.filter(|v| v.as_str() != Some(MODERN)) {
        let data = json!({"supported": [MODERN], "requested": v});
        return Err((-32022, "Unsupported protocol version".into(), Some(data)));
    }
    Ok(match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = LEGACY.into_iter().find(|v| Some(*v) == asked);
            json!({
                "protocolVersion": version.unwrap_or(LEGACY[0]),
                "capabilities": {"tools": {}},
                "serverInfo": info(),
            })
        }
        "server/discover" => json!({
            "resultType": "complete",
            "supportedVersions": [MODERN],
            "capabilities": {"tools": {}},
            "_meta": {"io.modelcontextprotocol/serverInfo": info()},
            "ttlMs": 0,
            "cacheScope": "public",
        }),
        "ping" => json!({"resultType": "complete"}),
        "tools/list" => json!({
            "resultType": "complete",
            "tools": tools(),
            "ttlMs": 3_600_000,
            "cacheScope": "public",
        }),
        "tools/call" => call(root, params)?,
        _ => return Err((-32601, format!("method not found: {method}"), None)),
    })
}

fn path_schema(what: &str) -> Value {
    json!({"type": "string", "description": format!("{what}, relative to the working root")})
}

fn tools() -> Value {
    let read_only = json!({"readOnlyHint": true, "openWorldHint": false});
    let one_file = |what: &str| json!({"type": "object", "properties": {"path": path_schema(what)}, "required": ["path"]});
    json!([
        {
            "name": "report",
            "description": "Measured before-and-after report as Markdown: tool outputs' bytes before and after the compressor, audit finding lines before and after, and the compressor's savings ledger. No token estimates.",
            "inputSchema": {"type": "object", "properties": {
                "outputs": {"type": "array", "items": path_schema("A saved tool output")},
                "audit_before": path_schema("A puritanical-audit output before the change"),
                "audit_after": path_schema("A puritanical-audit output after the change"),
                "stats": path_schema("The compressor's .puritanical-compress-stats.json"),
            }},
            "annotations": read_only,
        },
        {
            "name": "compress",
            "description": "A file's text after the compressor's generic tiers (hook defaults), with its bytes before and after, or the text alone when that would not be smaller.",
            "inputSchema": one_file("The file to compress"),
            "annotations": read_only,
        },
        {
            "name": "audit_findings",
            "description": "Counts the finding lines (path:line  [code|prose]) in a saved puritanical-audit or review output.",
            "inputSchema": one_file("The saved audit or review output"),
            "annotations": read_only,
        },
        {
            "name": "audit_instructions",
            "description": "The puritanical-audit instructions, for running the audit in a host without Puritanical's skills.",
            "inputSchema": {"type": "object", "properties": {}},
            "annotations": read_only,
        },
    ])
}

fn call(root: &Path, params: &Value) -> Result<Value, Fail> {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return Err((-32602, "tools/call needs a tool name".into(), None));
    };
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let read = |p: &str| file(root, p);
    let out = match name {
        "report" => tool_report(&args, &read),
        "compress" => text_arg(&args, "path").and_then(|p| {
            let text = report::read_text(&read, p)?;
            let out = report::compressed(&text);
            let reply = format!(
                "{p}: {} bytes before, {} bytes after the compressor's generic tiers (hook defaults).\n\n{out}",
                text.len(),
                out.len()
            );
            // Never more to read than the file itself.
            Ok(if reply.len() < text.len() { reply } else { text })
        }),
        "audit_findings" => text_arg(&args, "path").and_then(|p| {
            let [code, prose] = report::findings(&report::read_text(&read, p)?);
            Ok(format!("{p}: {code} code and {prose} prose finding lines."))
        }),
        "audit_instructions" => Ok(AUDIT.to_string()),
        _ => return Err((-32602, format!("unknown tool: {name}"), None)),
    };
    let (text, is_error) = match out {
        Ok(text) => (text, false),
        Err(text) => (text, true),
    };
    Ok(json!({
        "resultType": "complete",
        "content": [{"type": "text", "text": text}],
        "isError": is_error,
    }))
}

fn text_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("argument '{key}' must be a string"))
}

fn tool_report(
    args: &Value,
    read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<String, String> {
    // A null optional argument counts as absent.
    let opt = |key| {
        args.get(key)
            .filter(|v| !v.is_null())
            .map(|_| text_arg(args, key))
            .transpose()
    };
    let outputs = match args.get("outputs") {
        None | Some(Value::Null) => Vec::new(),
        Some(v) => v
            .as_array()
            .and_then(|a| a.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
            .ok_or("argument 'outputs' must be an array of strings")?,
    };
    let r = Args {
        audit_before: opt("audit_before")?,
        audit_after: opt("audit_after")?,
        stats: opt("stats")?,
        svg: None,
        outputs,
    };
    if r.outputs.is_empty() && r.audit_before.or(r.audit_after).or(r.stats).is_none() {
        return Err("report needs outputs, audit_before, audit_after or stats".into());
    }
    Ok(report::markdown(&report::measure(&r, read)?))
}

/// Reads `rel` if it names a file inside `root` through no symbolic link or
/// junction and is at most `MAX_FILE` bytes.
fn file(root: &Path, rel: &str) -> Result<Vec<u8>, String> {
    // Refused by form, before any filesystem call: on Windows, resolving a
    // drive or UNC path opens it, which can reach a host the client names,
    // and resolving `..` would reveal whether a file outside the root exists.
    let escapes = |c| {
        matches!(
            c,
            Component::Prefix(_) | Component::RootDir | Component::ParentDir
        )
    };
    if Path::new(rel).components().any(escapes) {
        return Err(format!("{rel}: outside the working root"));
    }
    // Each component is looked at without following it, and a link or
    // junction is refused wherever it points: following one that names a
    // UNC path would contact that host.
    let mut path = root.to_path_buf();
    for c in Path::new(rel).components() {
        path.push(c);
        let meta = std::fs::symlink_metadata(&path).map_err(|e| format!("{rel}: {e}"))?;
        if meta.file_type().is_symlink() {
            return Err(format!("{rel}: symbolic links are not followed"));
        }
    }
    read_checked(root, &confined(root, &path, rel)?, rel)
}

/// `path` resolved, if it lies inside `root`. With no link on the way it
/// always does; this is a backstop.
fn confined(root: &Path, path: &Path, rel: &str) -> Result<PathBuf, String> {
    let path = path.canonicalize().map_err(|e| format!("{rel}: {e}"))?;
    if path.starts_with(root) {
        Ok(path)
    } else {
        Err(format!("{rel}: outside the working root"))
    }
}

/// Reads `path`, which `file` found inside `root`, refusing the bytes unless
/// the file opened is inside `root` too: a local process can swap a link into
/// the path between the check and the open, and the open follows it.
fn read_checked(root: &Path, path: &Path, rel: &str) -> Result<Vec<u8>, String> {
    let fail = |e: std::io::Error| format!("{rel}: {e}");
    let f = open_file(path).map_err(fail)?;
    if !opened_inside(root, path, &f).map_err(fail)? {
        return Err(format!("{rel}: outside the working root"));
    }
    read_capped(f, rel)
}

#[cfg(not(windows))]
fn open_file(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::File::open(path)
}

/// How long Windows waits for `File::open` before cancelling a blocked open
/// (for instance, when another handle holds an unbroken Level 1 oplock).
#[cfg(windows)]
const OPEN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
fn open_file(path: &Path) -> std::io::Result<std::fs::File> {
    open_file_timeout(path, OPEN_TIMEOUT)
}

/// Owned duplicated Win32 thread handle; closes itself even if dropped unread.
#[cfg(windows)]
struct ThreadHandle(usize);

#[cfg(windows)]
impl Drop for ThreadHandle {
    #[cfg_attr(false, mutants::skip)]
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: `self.0` is an owned duplicated handle from `dup_current_thread`.
            // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(
                    self.0 as windows_sys::Win32::Foundation::HANDLE,
                );
            }
        }
    }
}

/// Opens `path` on a worker thread with a deadline so an unbroken oplock
/// cannot hang the server; cancels synchronous I/O on timeout to let the
/// worker exit without leaking a thread or handle.
#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
fn open_file_timeout(path: &Path, timeout: std::time::Duration) -> std::io::Result<std::fs::File> {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    use std::time::Instant;
    let owned = path.to_path_buf();
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancelled = Arc::clone(&cancelled);
    let (h_tx, h_rx) = mpsc::sync_channel::<ThreadHandle>(1);
    let (r_tx, r_rx) = mpsc::sync_channel(1);
    let handle = std::thread::Builder::new()
        .name("mcp-open".into())
        .spawn(move || {
            if h_tx.send(dup_current_thread()).is_err() || worker_cancelled.load(Ordering::Acquire)
            {
                return;
            }
            let _ = r_tx.send(std::fs::File::open(&owned));
        })?;
    let deadline = Instant::now() + timeout;
    let Ok(thread_h) = h_rx.recv_timeout(timeout) else {
        cancelled.store(true, Ordering::Release);
        return Err(timed_out_open());
    };
    let rem = deadline.saturating_duration_since(Instant::now());
    match r_rx.recv_timeout(rem) {
        Ok(res) => {
            let _ = handle.join();
            res
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            let _ = handle.join();
            Err(std::io::Error::other("open worker exited unexpectedly"))
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            cancelled.store(true, Ordering::Release);
            cancel_blocked_open(&thread_h, &r_rx, handle)
        }
    }
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
fn timed_out_open() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::TimedOut, "timed out opening file")
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
fn dup_current_thread() -> ThreadHandle {
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentThread};
    let mut dup: HANDLE = std::ptr::null_mut();
    // SAFETY: `GetCurrentProcess`/`GetCurrentThread` return valid pseudo-handles;
    // `dup` is a valid aligned out-pointer.
    // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
    let ok = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            GetCurrentThread(),
            GetCurrentProcess(),
            &raw mut dup,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    ThreadHandle(if ok == 0 { 0 } else { dup as usize })
}

#[cfg(windows)]
#[cfg_attr(false, mutants::skip)]
fn cancel_blocked_open(
    thread_h: &ThreadHandle,
    r_rx: &std::sync::mpsc::Receiver<std::io::Result<std::fs::File>>,
    handle: std::thread::JoinHandle<()>,
) -> std::io::Result<std::fs::File> {
    use std::ffi::c_void;
    use std::time::{Duration, Instant};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CancelSynchronousIo(thread: *mut c_void) -> i32;
    }
    let cancel_until = Instant::now() + Duration::from_millis(500);
    loop {
        if let Ok(res) = r_rx.try_recv() {
            let _ = handle.join();
            return res;
        }
        if handle.is_finished() {
            let _ = handle.join();
            break;
        }
        if thread_h.0 != 0 {
            // SAFETY: `thread_h.0` is a live duplicated thread handle owned by `thread_h`.
            // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
            if unsafe { CancelSynchronousIo(thread_h.0 as *mut c_void) } != 0 {
                let _ = r_rx.recv_timeout(Duration::from_millis(100));
                if handle.is_finished() {
                    let _ = handle.join();
                }
                break;
            }
        }
        if Instant::now() >= cancel_until {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err(timed_out_open())
}

/// All of `r` if it is at most `MAX_FILE` bytes. One byte more is read to see
/// it is longer, and no further.
fn read_capped(r: impl Read, rel: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    r.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{rel}: {e}"))?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(format!("{rel}: larger than {MAX_FILE} bytes"));
    }
    Ok(bytes)
}

/// Linux: the kernel's path for the open file, with every link resolved and
/// no name looked up again, so no swap can mislead it. The check is by path:
/// a folder mounted or a file hard-linked into `root` counts as inside it.
#[cfg(target_os = "linux")]
fn opened_inside(root: &Path, _path: &Path, f: &std::fs::File) -> std::io::Result<bool> {
    let fd = std::os::fd::AsRawFd::as_raw_fd(f);
    Ok(std::fs::read_link(format!("/proc/self/fd/{fd}"))?.starts_with(root))
}

#[cfg(all(unix, any(not(target_os = "linux"), test)))]
#[path = "mcp_path.rs"]
mod path;
#[cfg(all(unix, any(not(target_os = "linux"), test)))]
use path::path_names_open_file;

/// macOS: for a single-link file (`nlink == 1`), `F_GETPATH` gives the kernel's
/// path with every link resolved and no name looked up again. For hard-linked
/// or unlinked files (`nlink != 1`), XNU's `F_GETPATH` reads the vnode's name
/// cache (which can hold another link or a stale name), so `path_names_open_file`
/// walks `path` from `root` without following links and matches `(dev, ino)`.
#[cfg(target_os = "macos")]
// Skipped for `cargo-mutants` because the Linux runner never compiles macOS.
#[cfg_attr(false, mutants::skip)]
fn opened_inside(root: &Path, path: &Path, f: &std::fs::File) -> std::io::Result<bool> {
    use std::ffi::c_int;
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    const F_GETPATH: c_int = 50;
    unsafe extern "C" {
        fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    }
    let meta = f.metadata()?;
    if meta.nlink() != 1 {
        return path_names_open_file(root, path, &meta);
    }
    // `MAXPATHLEN`, the least size `F_GETPATH` accepts.
    let mut buf = [0u8; 1024];
    // SAFETY: `f` owns a live descriptor, and `buf` is `MAXPATHLEN` bytes.
    // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
    if unsafe { fcntl(f.as_raw_fd(), F_GETPATH, buf.as_mut_ptr()) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    Ok(Path::new(std::ffi::OsStr::from_bytes(&buf[..len])).starts_with(root))
}

/// Other Unix (the BSDs, iOS and the rest): walk `path` beneath `root` without
/// following any symbolic link (`openat(..., O_NOFOLLOW)` and `statat`), then
/// check that the final entry matches the open file's `(dev, ino)`.
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
// Skipped for `cargo-mutants` because the Linux runner never compiles other Unix targets.
#[cfg_attr(false, mutants::skip)]
fn opened_inside(root: &Path, path: &Path, f: &std::fs::File) -> std::io::Result<bool> {
    path_names_open_file(root, path, &f.metadata()?)
}

/// Windows: the handle's final path, with every link and junction resolved
/// and no name looked up again, so no swap can mislead it. Like Linux, the
/// check is by path.
#[cfg(windows)]
fn opened_inside(root: &Path, _path: &Path, f: &std::fs::File) -> std::io::Result<bool> {
    Ok(final_path(f)?.starts_with(root))
}

/// `GetFinalPathNameByHandleW` for `f`, in the `\\?\` form `canonicalize` gives
/// `root`. Stable std has no safe call for it.
#[cfg(windows)]
fn final_path(f: &std::fs::File) -> std::io::Result<PathBuf> {
    use std::ffi::{OsString, c_void};
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(
            file: *mut c_void,
            path: *mut u16,
            len: u32,
            flags: u32,
        ) -> u32;
    }
    let mut buf = vec![0u16; 512];
    loop {
        // SAFETY: `f` owns a live handle, and `buf` is `buf.len()` u16s long.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        let n = unsafe {
            GetFinalPathNameByHandleW(f.as_raw_handle(), buf.as_mut_ptr(), buf.len() as u32, 0)
        } as usize;
        match n {
            0 => return Err(std::io::Error::last_os_error()),
            // Success: the length without the NUL, which fits the buffer.
            n if n < buf.len() => return Ok(OsString::from_wide(&buf[..n]).into()),
            // Too small: the length the path needs, NUL included.
            n => buf.resize(n, 0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::MAX_FILE;
    use std::io::Read;
    use std::path::PathBuf;

    /// `work/sub/a.txt` and `outside/a.txt`, canonical, with a different text each.
    pub(super) fn tree() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let base = dir.path().canonicalize().expect("canonical");
        let (root, outside) = (base.join("work"), base.join("outside"));
        std::fs::create_dir_all(root.join("sub")).expect("dir");
        std::fs::create_dir(&outside).expect("dir");
        std::fs::write(root.join("sub/a.txt"), "inside").expect("write");
        std::fs::write(outside.join("a.txt"), "secret").expect("write");
        (dir, root, outside)
    }

    /// An endless reader that fails the test when read past `MAX_FILE + 1` bytes.
    struct Endless(u64);

    impl Read for Endless {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.0 += buf.len() as u64;
            assert!(self.0 <= MAX_FILE + 1, "read past the cap");
            buf.fill(b'x');
            Ok(buf.len())
        }
    }

    // The cap reads one byte past `MAX_FILE`, to refuse a longer file, and
    // never more: a file of exactly `MAX_FILE` bytes is read whole.
    #[test]
    fn a_read_stops_one_byte_past_the_cap() {
        let mut endless = Endless(0);
        let big = super::read_capped(&mut endless, "big.log");
        assert_eq!(big, Err(format!("big.log: larger than {MAX_FILE} bytes")));
        assert_eq!(endless.0, MAX_FILE + 1);
        let full = super::read_capped(std::io::repeat(b'x').take(MAX_FILE), "full.log");
        assert_eq!(full.map(|b| b.len() as u64), Ok(MAX_FILE));
    }

    // A path that will not resolve says so; only a path that resolves
    // elsewhere is outside the root.
    #[test]
    fn a_path_that_will_not_resolve_is_not_called_outside_the_root() {
        let (_dir, root, outside) = tree();
        let gone = super::confined(&root, &root.join("gone.txt"), "gone.txt");
        let msg = gone.expect_err("missing");
        assert!(
            msg.starts_with("gone.txt: ") && !msg.contains("outside"),
            "{msg}"
        );
        let elsewhere = super::confined(&root, &outside.join("a.txt"), "a.txt");
        assert_eq!(elsewhere, Err("a.txt: outside the working root".to_owned()));
        let inside = super::confined(&root, &root.join("sub/a.txt"), "a.txt");
        assert_eq!(inside, Ok(root.join("sub/a.txt")));
    }

    #[test]
    fn a_file_open_failure_names_the_requested_path() {
        let (_dir, root, _) = tree();
        let missing = root.join("gone.txt");
        let cause = std::fs::File::open(&missing).expect_err("missing file");
        assert_eq!(
            super::read_checked(&root, &missing, "gone.txt"),
            Err(format!("gone.txt: {cause}"))
        );
    }

    // The open file decides, never the name it was opened by: a link swapped
    // in after the check leaves a name inside the root and an open file
    // outside it.
    #[test]
    fn the_open_file_decides_not_the_checked_name() {
        let (_dir, root, outside) = tree();
        let name = root.join("sub/a.txt");
        let open = |p: PathBuf| std::fs::File::open(p).expect("open");
        assert!(!super::opened_inside(&root, &name, &open(outside.join("a.txt"))).expect("ok"));
        assert!(super::opened_inside(&root, &name, &open(name.clone())).expect("ok"));
        // A folder whose name only starts with the root's is outside it.
        let sibling = root.with_file_name("work2");
        std::fs::create_dir(&sibling).expect("dir");
        std::fs::write(sibling.join("a.txt"), "secret").expect("write");
        assert!(!super::opened_inside(&root, &name, &open(sibling.join("a.txt"))).expect("ok"));
        // Where the system gives the open file's path, the name is not consulted.
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        assert!(super::opened_inside(&root, &root.join("gone"), &open(name)).expect("ok"));
    }

    // A path longer than the first buffer (512 UTF-16 units) is returned
    // whole, not cut: the call is repeated with the length it asked for.
    #[cfg(windows)]
    #[test]
    fn a_final_path_longer_than_the_first_buffer_is_whole() {
        let (_dir, root, _) = tree();
        let mut folder = root.clone();
        for _ in 0..6 {
            folder.push("d".repeat(100));
        }
        std::fs::create_dir_all(&folder).expect("dir");
        let long = folder.join("a.txt");
        std::fs::write(&long, "inside").expect("write");
        let f = std::fs::File::open(&long).expect("open");
        assert!(long.as_os_str().len() > 512, "the path is long enough");
        assert_eq!(super::final_path(&f).expect("final path"), long);
    }

    // A directory on the checked path swapped for a junction: the open
    // follows it, and the handle's final path is outside the root.
    #[cfg(windows)]
    #[test]
    fn a_junction_swapped_in_after_the_check_is_refused() {
        let (_dir, root, outside) = tree();
        let checked = root.join("sub/a.txt");
        let read = || super::read_checked(&root, &checked, "sub/a.txt");
        assert_eq!(read(), Ok(b"inside".to_vec()));
        std::fs::remove_dir_all(root.join("sub")).expect("remove");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(root.join("sub"))
            .arg(&outside)
            .output()
            .expect("mklink");
        assert!(made.status.success(), "{made:?}");
        assert_eq!(
            read(),
            Err("sub/a.txt: outside the working root".to_owned())
        );
    }

    #[cfg(windows)]
    struct OplockGuard {
        handle: windows_sys::Win32::Foundation::HANDLE,
        // Boxed so its address stays stable whilst the kernel holds the pending request.
        ov: Box<[usize; 5]>,
    }

    #[cfg(windows)]
    impl Drop for OplockGuard {
        fn drop(&mut self) {
            use std::ffi::c_void;
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn CancelIoEx(file: *mut c_void, ov: *mut c_void) -> i32;
                fn GetOverlappedResult(
                    file: *mut c_void,
                    ov: *mut c_void,
                    transferred: *mut u32,
                    wait: i32,
                ) -> i32;
            }
            let ov_ptr: *mut c_void = self.ov.as_mut_ptr().cast();
            let mut bytes = 0u32;
            // SAFETY: cancel and await completion of the overlapped oplock request
            // before freeing `self.ov`, then close the live Win32 handle.
            // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
            unsafe {
                CancelIoEx(self.handle, ov_ptr);
                GetOverlappedResult(self.handle, ov_ptr, &raw mut bytes, 1);
                windows_sys::Win32::Foundation::CloseHandle(self.handle);
            }
        }
    }

    #[cfg(windows)]
    fn open_overlapped_read(path: &std::path::Path) -> windows_sys::Win32::Foundation::HANDLE {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, OPEN_EXISTING,
        };
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        // SAFETY: `wide` is NUL-terminated UTF-16; remaining pointers are null.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                0x8000_0000,
                share,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                std::ptr::null_mut(),
            )
        };
        assert_ne!(handle, INVALID_HANDLE_VALUE, "open holder");
        handle
    }

    #[cfg(windows)]
    fn hold_level1_oplock(path: &std::path::Path) -> Option<OplockGuard> {
        use std::ffi::c_void;
        use windows_sys::Win32::Foundation::{CloseHandle, ERROR_IO_PENDING, GetLastError};
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn DeviceIoControl(
                d: *mut c_void,
                c: u32,
                ib: *const c_void,
                il: u32,
                ob: *mut c_void,
                ol: u32,
                r: *mut u32,
                ov: *mut c_void,
            ) -> i32;
        }
        let handle = open_overlapped_read(path);
        let mut ov = Box::new([0usize; 5]);
        // SAFETY: `handle` is overlapped; `ov` is boxed and outlives `handle` via `OplockGuard`.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        let ok = unsafe {
            DeviceIoControl(
                handle,
                0x0009_0000,
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                ov.as_mut_ptr().cast(),
            )
        };
        // SAFETY: `GetLastError` has no preconditions.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        let err = unsafe { GetLastError() };
        if ok != 0 || err != ERROR_IO_PENDING {
            // SAFETY: `handle` is live and not stored in `OplockGuard`.
            // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
            unsafe { CloseHandle(handle) };
            // Only skip if the underlying filesystem explicitly lacks oplock support
            // (ERROR_INVALID_FUNCTION = 1, ERROR_NOT_SUPPORTED = 50).
            assert!(
                ok == 0 && matches!(err, 1 | 50),
                "unexpected oplock request result: ok={ok}, err={err}"
            );
            return None;
        }
        Some(OplockGuard { handle, ov })
    }

    // A handle holding an unbroken Level 1 oplock blocks `File::open` on
    // Windows; `open_file_timeout` cancels the blocked open and returns
    // `TimedOut` instead of hanging indefinitely.
    #[cfg(windows)]
    #[test]
    fn an_unbroken_level1_oplock_times_out_instead_of_hanging() {
        use std::time::{Duration, Instant};
        let (_dir, root, _) = tree();
        let target = root.join("sub/a.txt");
        let Some(guard) = hold_level1_oplock(&target) else {
            return;
        };
        let started = Instant::now();
        let res = super::open_file_timeout(&target, Duration::from_millis(150));
        let elapsed = started.elapsed();
        drop(guard);
        assert_eq!(
            res.expect_err("must time out").kind(),
            std::io::ErrorKind::TimedOut
        );
        assert!(elapsed < Duration::from_secs(3), "took {elapsed:?}");
    }

    // `file` checked the path; a link swapped in before the open must not
    // lead the read outside the root, whether it replaces the file or a
    // directory on its path.
    #[cfg(unix)]
    #[test]
    fn a_link_swapped_in_after_the_check_is_refused() {
        use std::os::unix::fs::symlink;
        let (_dir, root, outside) = tree();
        let checked = root.join("sub/a.txt");
        let read = || super::read_checked(&root, &checked, "sub/a.txt");
        assert_eq!(read(), Ok(b"inside".to_vec()));
        let refused = Err("sub/a.txt: outside the working root".to_owned());

        std::fs::remove_file(&checked).expect("remove");
        symlink(outside.join("a.txt"), &checked).expect("symlink");
        assert_eq!(read(), refused, "the file swapped for a link");

        std::fs::remove_dir_all(root.join("sub")).expect("remove");
        symlink(&outside, root.join("sub")).expect("symlink");
        assert_eq!(read(), refused, "a directory swapped for a link");
    }
}

#[cfg(all(test, unix))]
#[path = "mcp_link_tests.rs"]
mod link_tests;
