#![cfg(any(windows, test))]
use display2mqtt_core::DisplayMode;
use display2mqtt_core::*;
use windows_sys::Win32::Devices::Display::*;
type Path = DISPLAYCONFIG_PATH_INFO;
type Mode = DISPLAYCONFIG_MODE_INFO;
type Signal = DISPLAYCONFIG_VIDEO_SIGNAL_INFO;
type ResultOf<T> = Result<T, BackendErrorKind>;
use BackendErrorKind::{TopologyChanged as CHANGED, ValidationFailed as INVALID};
mod config;
mod timing;
mod topology;
use config::build;
use topology::*;
mod native;
pub use native::WindowsBackend;
#[cfg(test)]
mod tests;

// QueryDisplayConfig requires a new sizing call after ERROR_INSUFFICIENT_BUFFER.
fn retry<T>(mut query: impl FnMut() -> Result<T, u32>) -> Result<T, u32> {
    for _ in 0..3 {
        match query() {
            Err(122) => continue,
            other => return other,
        }
    }
    query()
}
fn flags(save: Option<Persistence>, extra: u32) -> u32 {
    SDC_USE_SUPPLIED_DISPLAY_CONFIG
        | extra
        | match save {
            None => SDC_VALIDATE,
            Some(Persistence::Temporary) => SDC_APPLY,
            Some(Persistence::Save) => SDC_APPLY | SDC_SAVE_TO_DATABASE,
        }
}
fn prepare(
    p: &[Path],
    m: &[Mode],
    plan: &Plan,
    t: &Topology,
) -> ResultOf<(Vec<Path>, Vec<Mode>, u32)> {
    plan.check_current(t)?;
    build(p, m, plan)
}
fn error(operation: Operation, code: u32) -> BackendError {
    let kind = match code {
        5 => BackendErrorKind::AccessDenied,
        50 => BackendErrorKind::Unsupported,
        122 => CHANGED,
        _ if operation == Operation::Validate => INVALID,
        _ => BackendErrorKind::Failure,
    };
    BackendError {
        operation,
        kind,
        code: Some(code),
    }
}

#[cfg(windows)]
mod files;
#[cfg(windows)]
mod security;
#[cfg(windows)]
pub mod watch;
#[cfg(windows)]
pub use files::{create_like, create_private_dir, create_stage, replace_config, state_dir};
mod access;
#[cfg(windows)]
pub mod credentials;
#[cfg(windows)]
pub mod lifecycle;
mod messages;
#[cfg(any(windows, test))]
mod password_line;
#[cfg(windows)]
pub mod startup;

/// Transfer foreground permission from a second launch to this user's tray.
#[cfg(windows)]
pub fn allow_tray_foreground(pid: u32) -> std::io::Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
    if pid == 0 || pid == u32::MAX {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    // SAFETY: this API accepts a process identifier by value. Never grant ASFW_ANY.
    if unsafe { AllowSetForegroundWindow(pid) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Window, window text, selection and selection text in RGB order.
/// A failed query is distinct from turning contrast mode off.
#[cfg(windows)]
pub fn contrast_colors() -> std::io::Result<Option<[[u8; 3]; 4]>> {
    use windows_sys::Win32::{
        Graphics::Gdi::{
            COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT, GetSysColor,
        },
        UI::WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW},
    };
    // HIGHCONTRASTW (winuser.h). The scheme pointer is owned by Windows.
    // https://learn.microsoft.com/windows/win32/api/winuser/ns-winuser-highcontrastw
    use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    let size = size_of::<HIGHCONTRASTW>() as u32;
    let mut info = HIGHCONTRASTW {
        cbSize: size,
        ..Default::default()
    };
    // SAFETY: Both sizes describe the live writable HIGHCONTRASTW passed for
    // this synchronous query. We never dereference the returned scheme name.
    if unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            size,
            std::ptr::from_mut(&mut info).cast(),
            0,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    if info.dwFlags & HCF_HIGHCONTRASTON == 0 {
        return Ok(None);
    }
    Ok(Some(
        [
            COLOR_WINDOW,
            COLOR_WINDOWTEXT,
            COLOR_HIGHLIGHT,
            COLOR_HIGHLIGHTTEXT,
        ]
        .map(|index| {
            // SAFETY: GetSysColor takes a documented system colour index by value.
            let [red, green, blue, _] = unsafe { GetSysColor(index) }.to_le_bytes();
            [red, green, blue]
        }),
    ))
}
