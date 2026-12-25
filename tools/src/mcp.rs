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
    let f = std::fs::File::open(path).map_err(fail)?;
    if !opened_inside(root, path, &f).map_err(fail)? {
        return Err(format!("{rel}: outside the working root"));
    }
    read_capped(f, rel)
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

/// Whether `error` is a BSD-specific `O_NOFOLLOW` symlink errno (`EMLINK` on
/// FreeBSD/DragonFly BSD, `EFTYPE` on NetBSD).
#[cfg(all(unix, any(target_os = "freebsd", target_os = "dragonfly")))]
// Skipped for `cargo-mutants` because the Linux runner never compiles FreeBSD/DragonFly.
#[cfg_attr(false, mutants::skip)]
fn is_bsd_symlink_errno(error: rustix::io::Errno) -> bool {
    error == rustix::io::Errno::MLINK
}

#[cfg(target_os = "netbsd")]
// Skipped for `cargo-mutants` because the Linux runner never compiles NetBSD.
#[cfg_attr(false, mutants::skip)]
fn is_bsd_symlink_errno(error: rustix::io::Errno) -> bool {
    error == rustix::io::Errno::FTYPE
}

#[cfg(all(
    unix,
    not(any(target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd")),
    any(not(target_os = "linux"), test)
))]
fn is_bsd_symlink_errno(_: rustix::io::Errno) -> bool {
    false
}

/// Whether `error` indicates a missing path, non-directory intermediate or
/// symbolic link refused by `O_NOFOLLOW` across Unix systems.
#[cfg(all(unix, any(not(target_os = "linux"), test)))]
fn is_missing_or_link(error: rustix::io::Errno) -> bool {
    use rustix::io::Errno;
    matches!(error, Errno::NOENT | Errno::NOTDIR | Errno::LOOP) || is_bsd_symlink_errno(error)
}

/// Maps a missing, non-directory or symlink lookup error to `Ok(None)`,
/// keeping unexpected OS errors (`ENAMETOOLONG`, `EACCES`, ...) as `Err`.
#[cfg(all(unix, any(not(target_os = "linux"), test)))]
fn map_lookup<T>(result: rustix::io::Result<T>) -> std::io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if is_missing_or_link(error) => Ok(None),
        Err(error) => Err(std::io::Error::from(error)),
    }
}

/// Walks `path` beneath `root` without following any symbolic link, returning
/// `true` if and only if `path` lies inside `root` and names the same file
/// `(dev, ino)` as `opened`. Used on macOS for hard-linked and unlinked files
/// (where `F_GETPATH` reads XNU's vnode name cache) and on other Unix systems
/// where no descriptor-path call exists.
#[cfg(all(unix, any(not(target_os = "linux"), test)))]
fn path_names_open_file(
    root: &Path,
    path: &Path,
    opened: &std::fs::Metadata,
) -> std::io::Result<bool> {
    use rustix::fs::{AtFlags, CWD, FileType, Mode, OFlags, openat, statat};
    use std::os::unix::fs::MetadataExt;

    let Ok(rel) = path.strip_prefix(root) else {
        return Ok(false);
    };
    let mut parts = Vec::new();
    for component in rel.components() {
        match component {
            Component::Normal(segment) => parts.push(segment),
            Component::CurDir => {}
            _ => return Ok(false),
        }
    }
    let Some((file, dirs)) = parts.split_last() else {
        return Ok(false);
    };
    let dir_flags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::CLOEXEC)
        .union(OFlags::NOFOLLOW);
    let mut dir = openat(CWD, root, dir_flags, Mode::empty()).map_err(std::io::Error::from)?;
    for segment in dirs {
        let Some(next) = map_lookup(openat(&dir, *segment, dir_flags, Mode::empty()))? else {
            return Ok(false);
        };
        dir = next;
    }
    let Some(stat) = map_lookup(statat(&dir, *file, AtFlags::SYMLINK_NOFOLLOW))? else {
        return Ok(false);
    };
    #[allow(
        clippy::unnecessary_cast,
        reason = "st_dev and st_ino integer widths vary across Unix targets"
    )]
    let identity = (stat.st_dev as u64, stat.st_ino as u64);
    Ok(FileType::from_raw_mode(stat.st_mode) != FileType::Symlink
        && identity == (opened.dev(), opened.ino()))
}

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
    let meta = f.metadata()?;
    if meta.nlink() != 1 {
        return path_names_open_file(root, path, &meta);
    }
    const F_GETPATH: c_int = 50;
    unsafe extern "C" {
        fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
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
