//! Small Win32 helpers shared by the client and the host process.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::time::Duration;

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Pipes::*;
use windows_sys::Win32::System::Threading::*;

pub fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

fn owned(h: HANDLE) -> io::Result<OwnedHandle> {
    if h.is_null() || h == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { OwnedHandle::from_raw_handle(h as RawHandle) })
    }
}

pub fn raw(h: &OwnedHandle) -> HANDLE {
    h.as_raw_handle() as HANDLE
}

/// A named auto-reset event.
pub fn create_event(name: &str) -> io::Result<OwnedHandle> {
    let w = wide(name);
    owned(unsafe { CreateEventW(std::ptr::null(), 0, 0, w.as_ptr()) })
}

pub fn open_event(name: &str) -> io::Result<OwnedHandle> {
    let w = wide(name);
    owned(unsafe { OpenEventW(EVENT_MODIFY_STATE | SYNCHRONIZATION_SYNCHRONIZE, 0, w.as_ptr()) })
}

/// An unnamed auto-reset event.
pub fn anon_event() -> io::Result<OwnedHandle> {
    owned(unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) })
}

#[inline]
pub fn set_event(h: HANDLE) {
    unsafe { SetEvent(h) };
}

/// A high-resolution waitable timer (sub-millisecond deadlines without changing the system
/// timer resolution). Falls back to a normal waitable timer on Windows older than 10 1803.
pub fn hires_timer() -> io::Result<OwnedHandle> {
    const CREATE_WAITABLE_TIMER_HIGH_RESOLUTION: u32 = 0x2;
    let h = unsafe {
        CreateWaitableTimerExW(std::ptr::null(), std::ptr::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS)
    };
    if !h.is_null() {
        return owned(h);
    }
    owned(unsafe { CreateWaitableTimerExW(std::ptr::null(), std::ptr::null(), 0, TIMER_ALL_ACCESS) })
}

/// Arms `timer` to fire `after` from now. No allocation, no locks.
#[inline]
pub fn arm_timer(timer: HANDLE, after: Duration) -> bool {
    let due: i64 = -((after.as_nanos() / 100).max(1) as i64);
    unsafe { SetWaitableTimer(timer, &due, 0, None, std::ptr::null(), 0) != 0 }
}

/// Waits for any of the handles. Returns the index that fired, or None on timeout.
#[inline]
pub fn wait_any(handles: &[HANDLE], timeout: Option<Duration>) -> Option<usize> {
    let ms = timeout.map(|t| t.as_millis().min(u32::MAX as u128 - 1) as u32).unwrap_or(INFINITE);
    let r = unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, ms) };
    if r < WAIT_OBJECT_0 + handles.len() as u32 {
        Some((r - WAIT_OBJECT_0) as usize)
    } else if r >= WAIT_ABANDONED_0 && r < WAIT_ABANDONED_0 + handles.len() as u32 {
        Some((r - WAIT_ABANDONED_0) as usize)
    } else {
        None
    }
}

/// True when the process handle is signaled (the process has exited).
pub fn process_exited(h: HANDLE) -> bool {
    unsafe { WaitForSingleObject(h, 0) == WAIT_OBJECT_0 }
}

pub fn exit_code(h: HANDLE) -> Option<u32> {
    let mut c = 0u32;
    if unsafe { GetExitCodeProcess(h, &mut c) } != 0 && c != STILL_ACTIVE as u32 {
        Some(c)
    } else {
        None
    }
}

pub fn duplicate(h: HANDLE) -> io::Result<OwnedHandle> {
    let mut out: HANDLE = std::ptr::null_mut();
    let me = unsafe { GetCurrentProcess() };
    if unsafe { DuplicateHandle(me, h, me, &mut out, 0, 0, DUPLICATE_SAME_ACCESS) } == 0 {
        return Err(io::Error::last_os_error());
    }
    owned(out)
}

/// Host side: creates one end of a one-way pipe and waits for the client to open it.
pub fn pipe_server(name: &str, inbound: bool) -> io::Result<File> {
    let w = wide(name);
    let dir = if inbound { PIPE_ACCESS_INBOUND } else { PIPE_ACCESS_OUTBOUND };
    let h = unsafe {
        CreateNamedPipeW(
            w.as_ptr(),
            dir | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            1 << 16,
            1 << 16,
            0,
            std::ptr::null(),
        )
    };
    let h = owned(h)?;
    let ok = unsafe { ConnectNamedPipe(raw(&h), std::ptr::null_mut()) };
    if ok == 0 {
        let e = unsafe { GetLastError() };
        if e != ERROR_PIPE_CONNECTED {
            return Err(io::Error::from_raw_os_error(e as i32));
        }
    }
    Ok(File::from(h))
}

/// Client side: opens a pipe the host created, retrying until `ready` says to stop.
pub fn pipe_client(name: &str, write: bool, mut keep_trying: impl FnMut() -> bool) -> io::Result<File> {
    let w = wide(name);
    loop {
        let access = if write { GENERIC_WRITE } else { GENERIC_READ };
        let h = unsafe {
            CreateFileW(w.as_ptr(), access, 0, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut())
        };
        if h != INVALID_HANDLE_VALUE {
            return Ok(File::from(owned(h)?));
        }
        let e = unsafe { GetLastError() };
        if e != ERROR_FILE_NOT_FOUND && e != ERROR_PIPE_BUSY {
            return Err(io::Error::from_raw_os_error(e as i32));
        }
        if !keep_trying() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "host pipe did not appear"));
        }
        unsafe { WaitNamedPipeW(w.as_ptr(), 20) };
    }
}

/// A job object that kills every process in it when the last handle closes (when the app exits
/// or crashes, its host processes go too).
pub fn kill_on_close_job() -> io::Result<OwnedHandle> {
    use windows_sys::Win32::System::JobObjects::*;
    let h = owned(unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) })?;
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let ok = unsafe {
        SetInformationJobObject(
            raw(&h),
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(h)
}

pub fn assign_to_job(job: &OwnedHandle, process: HANDLE) -> bool {
    use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
    unsafe { AssignProcessToJobObject(raw(job), process) != 0 }
}

/// Raises the calling thread to the MMCSS "Pro Audio" class (what audio drivers' threads use).
pub fn audio_thread_priority() {
    #[link(name = "avrt")]
    extern "system" {
        fn AvSetMmThreadCharacteristicsW(task: *const u16, index: *mut u32) -> HANDLE;
    }
    let task = wide("Pro Audio");
    let mut idx = 0u32;
    let h = unsafe { AvSetMmThreadCharacteristicsW(task.as_ptr(), &mut idx) };
    if h.is_null() {
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
    }
}

/// Process-unique names for shared memory, events and pipes.
pub fn unique_name(kind: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("music-plughost-{}-{}-{}-{:x}", kind, std::process::id(), n, t & 0xffff_ffff)
}

/// Stops Windows Error Reporting from showing a dialog when a plugin crashes the host, so the
/// process exits at once and the client sees it.
pub fn no_crash_dialogs() {
    use windows_sys::Win32::System::Diagnostics::Debug::*;
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX);
    }
}

/// Handles the calling thread's pending window messages.
pub fn pump_messages() {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
