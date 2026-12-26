//! Timed file reads for Windows so an unbroken oplock or stalled share cannot hang MCP reads.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// Maximum time to wait for Windows filesystem checks and open/read.
pub(super) const READ_TIMEOUT: Duration = Duration::from_secs(5);

/// Upper bound on live/unjoined worker threads so an uncancellable remote
/// share cannot leak threads without bound across repeated MCP requests.
const MAX_WORKERS: usize = 4;

static ACTIVE_WORKERS: AtomicUsize = AtomicUsize::new(0);

/// Holds one slot in a worker counter until the worker thread exits.
struct WorkerSlot(&'static AtomicUsize);

impl WorkerSlot {
    #[cfg_attr(false, mutants::skip)]
    fn try_acquire(counter: &'static AtomicUsize) -> Option<Self> {
        let mut cur = counter.load(Ordering::Acquire);
        loop {
            if cur >= MAX_WORKERS {
                return None;
            }
            match counter.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Some(Self(counter)),
                Err(actual) => cur = actual,
            }
        }
    }
}

impl Drop for WorkerSlot {
    #[cfg_attr(false, mutants::skip)]
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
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

/// Runs `op` on a bounded worker thread with a deadline covering path checks,
/// open and read; cancels synchronous Win32 I/O on timeout.
#[cfg_attr(false, mutants::skip)]
pub(super) fn run_with_timeout<F>(timeout: Duration, rel: &str, op: F) -> Result<Vec<u8>, String>
where
    F: FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
{
    run_with_timeout_in(&ACTIVE_WORKERS, timeout, rel, op)
}

#[cfg_attr(false, mutants::skip)]
fn run_with_timeout_in<F>(
    counter: &'static AtomicUsize,
    timeout: Duration,
    rel: &str,
    op: F,
) -> Result<Vec<u8>, String>
where
    F: FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
{
    let Some(slot) = WorkerSlot::try_acquire(counter) else {
        return Err(format!("{rel}: too many stalled file reads in progress"));
    };
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancelled = Arc::clone(&cancelled);
    let (h_tx, h_rx) = mpsc::sync_channel::<ThreadHandle>(1);
    let (r_tx, r_rx) = mpsc::sync_channel(1);
    let handle = std::thread::Builder::new()
        .name("mcp-read".into())
        .spawn(move || {
            let _slot = slot;
            if h_tx.send(dup_current_thread()).is_err() || worker_cancelled.load(Ordering::Acquire)
            {
                return;
            }
            let _ = r_tx.send(op());
        })
        .map_err(|e| format!("{rel}: {e}"))?;
    let deadline = Instant::now() + timeout;
    let Ok(thread_h) = h_rx.recv_timeout(timeout) else {
        cancelled.store(true, Ordering::Release);
        return Err(timed_out(rel));
    };
    let rem = deadline.saturating_duration_since(Instant::now());
    match r_rx.recv_timeout(rem) {
        Ok(res) => {
            let _ = handle.join();
            res
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            let _ = handle.join();
            Err(format!("{rel}: read worker exited unexpectedly"))
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            cancelled.store(true, Ordering::Release);
            cancel_blocked_io(&thread_h, &r_rx, handle, rel)
        }
    }
}

#[cfg_attr(false, mutants::skip)]
fn timed_out(rel: &str) -> String {
    format!("{rel}: timed out reading file")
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
fn cancel_blocked_io(
    thread_h: &ThreadHandle,
    r_rx: &mpsc::Receiver<Result<Vec<u8>, String>>,
    handle: std::thread::JoinHandle<()>,
    rel: &str,
) -> Result<Vec<u8>, String> {
    use std::ffi::c_void;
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
    Err(timed_out(rel))
}

#[cfg(test)]
mod tests {
    use super::{MAX_WORKERS, WorkerSlot, run_with_timeout};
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

    // A handle holding an unbroken Level 1 oplock blocks Windows file access;
    // `run_with_timeout` wraps path checks + open and cancels on deadline.
    #[test]
    fn an_unbroken_level1_oplock_times_out_instead_of_hanging() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canon");
        let target = root.join("a.txt");
        std::fs::write(&target, "inside").expect("write");
        let Some(guard) = hold_level1_oplock(&target) else {
            return;
        };
        let started = Instant::now();
        let root_owned = root.clone();
        let res = run_with_timeout(Duration::from_millis(150), "a.txt", move || {
            super::super::file_inner(&root_owned, "a.txt")
        });
        let elapsed = started.elapsed();
        drop(guard);
        let err = res.expect_err("must time out");
        assert!(err.contains("timed out"), "{err}");
        assert!(elapsed < Duration::from_secs(3), "took {elapsed:?}");
    }

    #[test]
    fn worker_slots_bound_concurrent_stalled_reads() {
        static TEST_WORKERS: std::sync::atomic::AtomicUsize =
            std::sync::atomic::AtomicUsize::new(0);
        let slots: Vec<WorkerSlot> = (0..MAX_WORKERS)
            .map(|_| WorkerSlot::try_acquire(&TEST_WORKERS).expect("slot"))
            .collect();
        let err =
            super::run_with_timeout_in(&TEST_WORKERS, Duration::from_millis(50), "a.txt", || {
                Ok(Vec::new())
            })
            .expect_err("cap reached");
        assert!(err.contains("too many stalled file reads"), "{err}");
        drop(slots);
        let ok =
            super::run_with_timeout_in(&TEST_WORKERS, Duration::from_millis(50), "a.txt", || {
                Ok(b"ok".to_vec())
            });
        assert_eq!(ok, Ok(b"ok".to_vec()));
    }
}
