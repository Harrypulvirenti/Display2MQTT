//! One daemon per user. The window and its class belong to the pump thread.
use crate::{
    messages::{Action, action},
    security::*,
};
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null_mut,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::Authorization::SE_KERNEL_OBJECT,
    Storage::FileSystem::{READ_CONTROL, SYNCHRONIZE},
    System::{Console::*, LibraryLoader::GetModuleHandleW, RemoteDesktop::*, Threading::*},
    UI::WindowsAndMessaging::*,
};

static STOP: OnceLock<&'static AtomicBool> = OnceLock::new();
static DONE: AtomicBool = AtomicBool::new(false);
static REFRESH: AtomicBool = AtomicBool::new(false);
pub fn take_refresh() -> bool {
    REFRESH.swap(false, Ordering::AcqRel)
}
fn stop() {
    if let Some(flag) = STOP.get() {
        flag.store(true, Ordering::Release)
    }
}

const RIGHTS: u32 = READ_CONTROL | SYNCHRONIZE | EVENT_MODIFY_STATE;
fn event(create: bool) -> io::Result<OwnedHandle> {
    named_event(create, "daemon.stop")
}
fn named_event(create: bool, suffix: &str) -> io::Result<OwnedHandle> {
    let user = sid()?;
    let name = wide(format!("Global\\Display2MQTT.{user}.{suffix}").as_ref())?;
    let descriptor = Descriptor::private(&user, RIGHTS, false)?;
    // SAFETY: name and descriptor live throughout the call. A new event starts clear.
    let raw = unsafe {
        if create {
            CreateEventExW(
                &descriptor.attributes(),
                name.as_ptr(),
                CREATE_EVENT_MANUAL_RESET,
                RIGHTS,
            )
        } else {
            OpenEventW(READ_CONTROL | EVENT_MODIFY_STATE, 0, name.as_ptr())
        }
    };
    let status = io::Error::last_os_error();
    if raw.is_null() {
        return Err(status);
    }
    // SAFETY: each successful open or create transfers exactly one handle.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    if create && status.raw_os_error() == Some(ERROR_ALREADY_EXISTS as i32) {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    descriptor.verify(&handle, SE_KERNEL_OBJECT)?;
    Ok(handle)
}
pub fn active() -> io::Result<bool> {
    match event(false) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}
pub fn request_stop() -> io::Result<bool> {
    let handle = match event(false) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        r => r?,
    };
    // SAFETY: verified event with modify rights held for the call.
    check(unsafe { SetEvent(handle.as_raw_handle()) })?;
    Ok(true)
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match action(msg, w) {
        Action::Allow => return 1,
        Action::Stop => {
            end_session();
        }
        Action::Refresh => REFRESH.store(true, Ordering::Release),
        Action::Handled => (),
        Action::Default => {
            // SAFETY: forward the original arguments synchronously.
            return unsafe { DefWindowProcW(hwnd, msg, w, l) };
        }
    }
    crate::messages::handled_result(msg)
}
fn end_session() {
    stop();
    // The main thread signals after MQTT and the transition worker finish,
    // before joining this thread. Never kill a worker on timeout.
    let start = Instant::now();
    while !DONE.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(4) {
        thread::sleep(Duration::from_millis(10));
    }
}
unsafe extern "system" fn control(kind: u32) -> i32 {
    match kind {
        CTRL_C_EVENT | CTRL_BREAK_EVENT => stop(),
        CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT | CTRL_CLOSE_EVENT => end_session(),
        _ => return 0,
    }
    1
}
pub struct Pump(Option<thread::JoinHandle<io::Result<()>>>);
impl Pump {
    pub fn start(flag: &'static AtomicBool, foreground: bool) -> io::Result<Self> {
        let signal = event(true)?;
        STOP.set(flag)
            .map_err(|_| io::Error::other("Already started"))?;
        if foreground {
            // SAFETY: static callback reads process-lifetime atomic flags only.
            check(unsafe { SetConsoleCtrlHandler(Some(control), 1) })?;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let pump = Self(Some(thread::Builder::new().name("window".into()).spawn(
            move || {
                let result = run(tx, signal);
                if result.is_err() {
                    stop()
                }
                result
            },
        )?));
        rx.recv()
            .map_err(|_| io::Error::other("Cannot start daemon window"))?;
        Ok(pump)
    }
    pub fn finish(mut self) -> io::Result<()> {
        DONE.store(true, Ordering::Release);
        self.0
            .take()
            .unwrap()
            .join()
            .map_err(|_| io::Error::other("Window thread failed"))?
    }
}
impl Drop for Pump {
    fn drop(&mut self) {
        DONE.store(true, Ordering::Release);
        if let Some(t) = self.0.take() {
            let _ = t.join();
        }
    }
}
fn run(ready: mpsc::SyncSender<()>, signal: OwnedHandle) -> io::Result<()> {
    let name = wide("Display2MQTT.Daemon".as_ref())?;
    // SAFETY: null selects this executable, loaded throughout the process.
    let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
    if instance.is_null() {
        return Err(io::Error::last_os_error());
    }
    let class = WNDCLASSW {
        lpfnWndProc: Some(procedure),
        hInstance: instance,
        lpszClassName: name.as_ptr(),
        ..Default::default()
    };
    // SAFETY: class fields and the callback are live through destruction.
    if unsafe { RegisterClassW(&class) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: local class, no parent or WS_VISIBLE, no user pointers.
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            name.as_ptr(),
            name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        return Err(io::Error::last_os_error());
    }
    let mut registered = false;
    let mut result = Ok(());
    let mut retry = Instant::now();
    let _ = ready.send(());
    while !DONE.load(Ordering::Acquire) {
        if !registered && Instant::now() >= retry {
            // SAFETY: window owned by this thread. Session services may still be starting.
            registered =
                unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) } != 0;
            retry = Instant::now() + Duration::from_secs(5);
        }
        let h = signal.as_raw_handle();
        let count = u32::from(!STOP.get().is_some_and(|s| s.load(Ordering::Acquire)));
        // SAFETY: at most one borrowed event, plus this thread's message queue.
        match unsafe {
            MsgWaitForMultipleObjectsEx(count, &h, 250, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        } {
            WAIT_FAILED => {
                result = Err(io::Error::last_os_error());
                break;
            }
            WAIT_OBJECT_0 if count == 1 => stop(),
            _ => (),
        }
        for _ in 0..64 {
            let mut msg = MSG::default();
            // SAFETY: writable local message, retrieved and dispatched on its owning thread.
            if unsafe { PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) } == 0 {
                break;
            }
            // SAFETY: dispatch the unmodified message just removed from our queue.
            unsafe { DispatchMessageW(&msg) };
        }
    }
    // SAFETY: unregister exactly once on success, before destroying our window and class.
    unsafe {
        if registered {
            WTSUnRegisterSessionNotification(hwnd);
        }
        DestroyWindow(hwnd);
        UnregisterClassW(name.as_ptr(), instance);
    }
    result
}

/// Keep the private signal alive only for the lifetime of the hold.
pub fn maintenance_signal() -> io::Result<OwnedHandle> {
    named_event(true, "maintenance")
}
pub fn maintenance_active() -> io::Result<bool> {
    match named_event(false, "maintenance") {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

pub struct Installer(OwnedHandle);
impl Installer {
    pub fn open(pid: u32) -> io::Result<Self> {
        if pid == std::process::id() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // SAFETY: request a non-inheritable process handle with query and wait rights only.
        let raw = unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            )
        };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: OpenProcess transferred one valid handle.
        let owner = Self(unsafe { OwnedHandle::from_raw_handle(raw) });
        fn created(process: HANDLE) -> io::Result<u64> {
            let (mut start, mut end, mut kernel, mut user) = Default::default();
            // SAFETY: live process handle and four distinct writable FILETIMEs.
            check(unsafe {
                GetProcessTimes(process, &mut start, &mut end, &mut kernel, &mut user)
            })?;
            Ok((u64::from(start.dwHighDateTime) << 32) | u64::from(start.dwLowDateTime))
        }
        // SAFETY: the pseudo-handle is valid for this process and never closed.
        let this = unsafe { GetCurrentProcess() };
        if created(raw)? >= created(this)? {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(owner)
    }
    pub fn alive(&self) -> bool {
        // SAFETY: the borrowed process handle stays open throughout the zero-time wait.
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }
}
