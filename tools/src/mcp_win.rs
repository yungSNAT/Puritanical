//! Timed file open for Windows so an unbroken oplock cannot hang MCP reads.

use std::path::Path;
use std::time::Duration;

/// Maximum time to wait for `File::open` on Windows when a path may block
/// (for instance, when another handle holds an unbroken Level 1 oplock).
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);

#[cfg_attr(false, mutants::skip)]
pub(super) fn open_file(path: &Path) -> std::io::Result<std::fs::File> {
    open_file_timeout(path, OPEN_TIMEOUT)
}

/// Owned duplicated Win32 thread handle; closes itself even if dropped unread.
struct ThreadHandle(usize);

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
#[cfg_attr(false, mutants::skip)]
fn open_file_timeout(path: &Path, timeout: Duration) -> std::io::Result<std::fs::File> {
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

#[cfg_attr(false, mutants::skip)]
fn timed_out_open() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::TimedOut, "timed out opening file")
}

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

#[cfg_attr(false, mutants::skip)]
fn cancel_blocked_open(
    thread_h: &ThreadHandle,
    r_rx: &std::sync::mpsc::Receiver<std::io::Result<std::fs::File>>,
    handle: std::thread::JoinHandle<()>,
) -> std::io::Result<std::fs::File> {
    use std::ffi::c_void;
    use std::time::Instant;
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

#[cfg(test)]
mod tests {
    use super::open_file_timeout;
    use std::path::Path;
    use std::time::{Duration, Instant};

    struct OplockGuard {
        handle: windows_sys::Win32::Foundation::HANDLE,
        // Boxed so its address stays stable whilst the kernel holds the pending request.
        ov: Box<[usize; 5]>,
    }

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

    fn open_overlapped_read(path: &Path) -> windows_sys::Win32::Foundation::HANDLE {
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

    fn hold_level1_oplock(path: &Path) -> Option<OplockGuard> {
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
    #[test]
    fn an_unbroken_level1_oplock_times_out_instead_of_hanging() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("a.txt");
        std::fs::write(&target, "inside").expect("write");
        let Some(guard) = hold_level1_oplock(&target) else {
            return;
        };
        let started = Instant::now();
        let res = open_file_timeout(&target, Duration::from_millis(150));
        let elapsed = started.elapsed();
        drop(guard);
        assert_eq!(
            res.expect_err("must time out").kind(),
            std::io::ErrorKind::TimedOut
        );
        assert!(elapsed < Duration::from_secs(3), "took {elapsed:?}");
    }
}
