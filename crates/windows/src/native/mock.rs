//! Non-Windows unit tests only. No native calls or monitor changes.
#![allow(non_snake_case)]
use super::*;
use std::cell::Cell;
thread_local! {
    static EXTEND_CODE: Cell<i32> = const { Cell::new(0) };
    static SESSION_FAILURE: Cell<bool> = const { Cell::new(false) };
}
pub(super) const SM_REMOTESESSION: u32 = 0x1000;
pub(super) unsafe fn GetLastError() -> u32 {
    1234
}
pub(super) unsafe fn GetCurrentProcessId() -> u32 {
    1
}
pub(super) unsafe fn ProcessIdToSessionId(_: u32, id: &mut u32) -> i32 {
    *id = 1;
    i32::from(!SESSION_FAILURE.get())
}
pub(super) unsafe fn GetSystemMetrics(_: u32) -> i32 {
    0
}
pub(super) unsafe fn WTSGetActiveConsoleSessionId() -> u32 {
    1
}
pub(super) unsafe fn SetDisplayConfig(
    n: u32,
    p: *const Path,
    m: u32,
    b: *const Mode,
    flags: u32,
) -> i32 {
    if flags == SDC_APPLY | SDC_TOPOLOGY_EXTEND {
        assert!(n == 0 && m == 0 && p.is_null() && b.is_null());
        return EXTEND_CODE.get();
    }
    assert!(n > 0 && m > 0);
    // SAFETY: submit passes the exact lengths of two live, initialized arrays.
    // Copy any retained elements before returning to the caller.
    let (paths, modes) = unsafe {
        (
            std::slice::from_raw_parts(p, n as usize),
            std::slice::from_raw_parts(b, m as usize),
        )
    };
    DESKTOP.with_borrow_mut(|state| {
        let desktop = state.as_mut().unwrap();
        let submitted = paths
            .iter()
            .map(|p| {
                let (d, _, _) = current(p, modes).unwrap();
                let t = p.targetInfo;
                (
                    t.id,
                    preferences(t.rotation, t.scaling, d.pixelFormat).unwrap(),
                )
            })
            .collect();
        desktop.calls.push((flags, submitted));
        if flags & SDC_VALIDATE != 0 {
            return 0;
        }
        assert_ne!(flags & SDC_APPLY, 0);
        let mut next = paths.to_vec();
        for old in &desktop.paths {
            if !paths.iter().any(|p| key(p) == key(old)) {
                let mut off = *old;
                off.flags = 0;
                off.sourceInfo.Anonymous.modeInfoIdx = u32::MAX;
                off.targetInfo.Anonymous.modeInfoIdx = u32::MAX;
                next.push(off);
            }
        }
        desktop.paths = next;
        desktop.modes = modes.to_vec();
        // Fail after changing the desktop so recovery must actually apply a snapshot.
        if std::mem::take(&mut desktop.fail_after_apply) {
            31
        } else {
            0
        }
    })
}
pub(super) unsafe fn GetDisplayConfigBufferSizes(_: u32, n: &mut u32, m: &mut u32) -> i32 {
    DESKTOP.with_borrow(|state| {
        let Some(d) = state else { return 5 };
        *n = d.paths.len() as u32;
        *m = d.modes.len() as u32;
        0
    })
}
pub(super) unsafe fn QueryDisplayConfig(
    _: u32,
    n: &mut u32,
    p: *mut Path,
    m: &mut u32,
    b: *mut Mode,
    _: *mut DISPLAYCONFIG_TOPOLOGY_ID,
) -> i32 {
    DESKTOP.with_borrow(|state| {
        let d = state.as_ref().unwrap();
        assert_eq!(*n as usize, d.paths.len());
        assert_eq!(*m as usize, d.modes.len());
        // SAFETY: query allocated distinct writable buffers of the checked lengths.
        // Neither overlaps the thread-local fixture arrays.
        unsafe {
            p.copy_from_nonoverlapping(d.paths.as_ptr(), d.paths.len());
            b.copy_from_nonoverlapping(d.modes.as_ptr(), d.modes.len());
        }
        0
    })
}
pub(super) unsafe fn DisplayConfigGetDeviceInfo(
    header: *mut DISPLAYCONFIG_DEVICE_INFO_HEADER,
) -> i32 {
    // SAFETY: packet! passes the initialized header at the start of its SDK packet.
    if unsafe { (*header).r#type } == GET_COLOR_INFO_2 {
        5
    } else {
        0
    }
}
#[test]
fn session_keeps_last_error() {
    SESSION_FAILURE.set(true);
    let err = WindowsBackend.session().unwrap_err();
    SESSION_FAILURE.set(false);
    assert_eq!(err.operation, Operation::Session);
    assert_eq!(err.code, Some(1234));
}
#[test]
fn failed_color_query_is_optional() {
    let (_, hdr) = identity(&Path::default()).unwrap();
    assert_eq!(hdr, None);
}
#[test]
fn extend_returns_before_engine_poll() {
    assert_eq!(WindowsBackend.extend_all(), Ok(()));
    EXTEND_CODE.set(1610);
    let result = WindowsBackend.extend_all();
    EXTEND_CODE.set(0);
    assert_eq!(result, Err(error(Operation::ExtendAll, 1610)));
}

mod engine;

struct Desktop {
    paths: Vec<Path>,
    modes: Vec<Mode>,
    calls: Vec<(u32, Vec<(u32, Preferences)>)>,
    fail_after_apply: bool,
}
thread_local! {
    static DESKTOP: std::cell::RefCell<Option<Desktop>> = const { std::cell::RefCell::new(None) };
}
pub(super) unsafe fn EnumDisplaySettingsW(_: *const u16, _: u32, _: &mut DEVMODEW) -> i32 {
    0
}
