//! Both guards hold the same per-user event. Its existence reserves
//! the slot, even after retirement, until the last handle closes.
use crate::security::*;
use display2mqtt_core::TransitionError;
use std::{
    io,
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::{Child, Command},
    ptr::null_mut,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::*,
    Security::Authorization::SE_KERNEL_OBJECT,
    Storage::FileSystem::{READ_CONTROL, SYNCHRONIZE},
    System::{JobObjects::IsProcessInJob, SystemInformation::GetTickCount64, Threading::*},
};

pub fn now() -> Duration {
    // SAFETY: parameterless uptime query, no retained references.
    Duration::from_millis(unsafe { GetTickCount64() })
}
pub fn configure(cmd: &mut Command) {
    cmd.creation_flags(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB);
}
pub fn parent_token(child: &Child) -> io::Result<u64> {
    let mut remote = null_mut();
    // SAFETY: duplicate the caller pseudo-handle into the live child only.
    // The resulting value belongs to that process and is never closed here.
    check(unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            GetCurrentProcess(),
            child.as_raw_handle(),
            &mut remote,
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            0,
        )
    })?;
    Ok(remote as u64)
}
pub struct Parent(OwnedHandle);
pub fn parent(value: u64) -> io::Result<Parent> {
    let mut in_job = 0;
    // SAFETY: a null job queries all jobs, including outer nested jobs.
    check(unsafe { IsProcessInJob(GetCurrentProcess(), null_mut(), &mut in_job) })?;
    let mut local = null_mut();
    // SAFETY: the kernel validates the input handle. Only wait on our
    // own duplicate, never on a number another thread might close.
    check(unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            value as HANDLE,
            GetCurrentProcess(),
            &mut local,
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            0,
        )
    })?;
    let p = Parent(owned(local)?);
    // SAFETY: GetProcessId validates the untrusted handle value in the kernel.
    // Do not assume ownership of an input number. Process exit closes the duplicate.
    let pid = unsafe { GetProcessId(p.0.as_raw_handle()) };
    if in_job != 0 || pid == 0 || pid == std::process::id() || !running(&p) {
        return Err(io::Error::other("Watchdog isolation failed"));
    }
    Ok(p)
}
pub fn running(parent: &Parent) -> bool {
    // SAFETY: process handle validated during setup and retained until process exit.
    unsafe { WaitForSingleObject(parent.0.as_raw_handle(), 0) == WAIT_TIMEOUT }
}
fn owned(h: HANDLE) -> io::Result<OwnedHandle> {
    if h.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: callers pass only newly opened synchronization handles, which fail with NULL.
    Ok(unsafe { OwnedHandle::from_raw_handle(h) })
}
const EVENT_RIGHTS: u32 = READ_CONTROL | SYNCHRONIZE | EVENT_MODIFY_STATE;
pub struct Slot {
    event: OwnedHandle,
    // Keep the verified name reserved until the event closes, even if the
    // other process dies. Only lock() waits for ownership.
    _mutex: OwnedHandle,
}
impl Slot {
    fn new(event: OwnedHandle) -> io::Result<Self> {
        Ok(Self {
            event,
            _mutex: mutex()?,
        })
    }
}

fn name(user: &str) -> io::Result<Vec<u16>> {
    let prefix = if cfg!(test) {
        "Display2MQTT.Test"
    } else {
        "Display2MQTT"
    };
    wide(format!("Global\\{prefix}.{user}.guard").as_ref())
}
pub fn claim(_: &Path) -> io::Result<Slot> {
    let user = sid()?;
    let sd = Descriptor::private(&user, EVENT_RIGHTS, false)?;
    let w = name(&user)?;
    // SAFETY: the name and descriptor live through creation. Initially nonsignalled.
    let h = unsafe {
        CreateEventExW(
            &sd.attributes(),
            w.as_ptr(),
            CREATE_EVENT_MANUAL_RESET,
            EVENT_RIGHTS,
        )
    };
    // SAFETY: read the same thread's creation status immediately.
    let existing = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let event = owned(h)?;
    if existing {
        return Err(io::Error::other("Duplicate watchdog"));
    }
    Slot::new(event)
}
fn event(rights: u32) -> io::Result<OwnedHandle> {
    let user = sid()?;
    let w = name(&user)?;
    // SAFETY: terminated name, non-inheritable handle with requested access.
    let e = owned(unsafe { OpenEventW(READ_CONTROL | rights, 0, w.as_ptr()) })?;
    Descriptor::private(&user, EVENT_RIGHTS, false)?.verify(&e, SE_KERNEL_OBJECT)?;
    Ok(e)
}
pub fn join(_: &Path) -> io::Result<Slot> {
    Slot::new(event(SYNCHRONIZE)?)
}
pub fn occupied(_: &Path) -> io::Result<bool> {
    match event(SYNCHRONIZE) {
        Ok(_) => Ok(true),
        Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => Ok(false),
        Err(e) => Err(e),
    }
}
pub fn retired(slot: &Slot) -> bool {
    // SAFETY: this process holds the event handle throughout the probe.
    unsafe { WaitForSingleObject(slot.event.as_raw_handle(), 0) == WAIT_OBJECT_0 }
}
pub fn retire(_: &Path) -> io::Result<()> {
    let e = match event(EVENT_MODIFY_STATE) {
        Ok(e) => e,
        Err(err) if err.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => return Ok(()),
        Err(err) => return Err(err),
    };
    // SAFETY: borrowed live event with modification rights.
    check(unsafe { SetEvent(e.as_raw_handle()) })
}
// The owning thread alone can release a mutex. The raw pointer marker
// prevents sending the guard to another thread.
pub struct Guard(OwnedHandle, std::marker::PhantomData<*mut ()>);
impl Drop for Guard {
    fn drop(&mut self) {
        // SAFETY: constructed only after acquiring ownership on this thread.
        if unsafe { ReleaseMutex(self.0.as_raw_handle()) } == 0 {
            // Continuing on the owning thread could retain a recursive lock
            // forever. Process exit lets the next guard take an abandoned lock.
            std::process::abort();
        }
    }
}
fn mutex() -> io::Result<OwnedHandle> {
    let user = sid()?;
    let rights = READ_CONTROL | SYNCHRONIZE | MUTEX_MODIFY_STATE;
    let sd = Descriptor::private(&user, rights, false)?;
    let prefix = if cfg!(test) {
        "Display2MQTT.Test"
    } else {
        "Display2MQTT"
    };
    let w = wide(format!("Global\\{prefix}.{user}").as_ref())?;
    // SAFETY: live descriptor and terminated name. Ownership is requested only by wait.
    let h = owned(unsafe { CreateMutexExW(&sd.attributes(), w.as_ptr(), 0, rights) })?;
    sd.verify(&h, SE_KERNEL_OBJECT)?;
    Ok(h)
}
pub fn lock(_: &Path) -> Result<Guard, TransitionError> {
    let h = mutex().map_err(|_| TransitionError::LockUnavailable)?;
    // SAFETY: live borrow for a finite wait. Both success statuses grant ownership.
    match unsafe { WaitForSingleObject(h.as_raw_handle(), 500) } {
        WAIT_OBJECT_0 | WAIT_ABANDONED => {
            // Every caller re-reads the journal inside the guard, including
            // startup recovery and guard_step after an abandoned wait.
            let guard = Guard(h, std::marker::PhantomData);
            Ok(guard)
        }
        WAIT_TIMEOUT => Err(TransitionError::Busy),
        _ => Err(TransitionError::LockUnavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // These tests use the same test-only legacy mutex name.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn legacy_mutex_exists() -> bool {
        let w = wide(format!("Global\\Display2MQTT.Test.{}", sid().unwrap()).as_ref()).unwrap();
        // SAFETY: the terminated name lives through the open. No ownership requested.
        match owned(unsafe { OpenMutexW(SYNCHRONIZE, 0, w.as_ptr()) }) {
            Ok(_) => true,
            Err(e) => {
                assert_eq!(e.raw_os_error(), Some(ERROR_FILE_NOT_FOUND as i32));
                false
            }
        }
    }

    #[test]
    fn timed_slots_preserve_legacy_mutex_without_owning_it() {
        let _serial = SERIAL.lock().unwrap();
        let dir = Path::new(".");
        for parent_first in [true, false] {
            let guard = lock(dir).unwrap();
            std::thread::spawn(|| {
                assert!(legacy_mutex_exists());
                assert!(matches!(lock(Path::new(".")), Err(TransitionError::Busy)));
            })
            .join()
            .unwrap();
            let parent = claim(dir).unwrap();
            let child = join(dir).unwrap();
            drop(guard);
            let (first, last) = if parent_first {
                (parent, child)
            } else {
                (child, parent)
            };
            drop(first);
            assert!(legacy_mutex_exists());
            std::thread::spawn(|| {
                let _guard = lock(Path::new(".")).unwrap();
                retire(Path::new(".")).unwrap();
            })
            .join()
            .unwrap();
            assert!(retired(&last));
            assert!(legacy_mutex_exists());
            drop(last);
            assert!(!legacy_mutex_exists());
            drop(lock(dir).unwrap());
        }
    }

    #[test]
    fn event_lifetime_and_retirement() {
        let _serial = SERIAL.lock().unwrap();
        let dir = Path::new(".");
        assert!(!occupied(dir).unwrap());
        let foreground = claim(dir).unwrap();
        let child = join(dir).unwrap();
        assert!(occupied(dir).unwrap());
        assert!(!retired(&child));
        assert!(claim(dir).is_err());
        retire(dir).unwrap();
        assert!(retired(&child));
        drop(child);
        assert!(retired(&foreground));
        assert!(occupied(dir).unwrap());
        assert!(claim(dir).is_err());
        drop(foreground);
        assert!(!occupied(dir).unwrap());
        assert!(!retired(&claim(dir).unwrap()));
    }
    #[test]
    fn abandoned_mutex_grants_ownership() {
        let _serial = SERIAL.lock().unwrap();
        let h = mutex().unwrap();
        std::thread::spawn(|| {
            let owner = mutex().unwrap();
            // SAFETY: owner is a live handle. End the thread without
            // releasing the mutex while the test retains another handle.
            assert_eq!(
                unsafe { WaitForSingleObject(owner.as_raw_handle(), 500) },
                WAIT_OBJECT_0
            );
        })
        .join()
        .unwrap();
        let _owned = lock(Path::new(".")).unwrap();
        drop(h);
    }
}
