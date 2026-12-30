//! Win32 contracts and proof-of-concept differences are in ../README.md.
use super::*;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Graphics::Gdi::*;
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::GetLastError,
    System::{RemoteDesktop::*, Threading::*},
    UI::WindowsAndMessaging::*,
};

#[cfg(not(windows))]
mod mock;
#[cfg(not(windows))]
use mock::{
    DisplayConfigGetDeviceInfo, EnumDisplaySettingsW, GetCurrentProcessId,
    GetDisplayConfigBufferSizes, GetLastError, GetSystemMetrics, ProcessIdToSessionId,
    QueryDisplayConfig, SM_REMOTESESSION, SetDisplayConfig, WTSGetActiveConsoleSessionId,
};

const _: () = {
    assert!(size_of::<Path>() == 72);
    assert!(size_of::<DISPLAYCONFIG_PATH_SOURCE_INFO>() == 20);
    assert!(size_of::<DISPLAYCONFIG_PATH_TARGET_INFO>() == 48);
    assert!(size_of::<Mode>() == 64);
};

pub struct WindowsBackend;
type Result<T> = std::result::Result<T, BackendError>;
fn failure(operation: Operation, kind: BackendErrorKind) -> BackendError {
    BackendError {
        operation,
        kind,
        code: None,
    }
}
fn check(op: Operation, code: u32) -> Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(error(op, code))
    }
}

fn query() -> Result<(Vec<Path>, Vec<Mode>)> {
    retry(|| {
        let (mut n, mut m) = (0, 0);
        // SAFETY: both distinct writable counts live through the synchronous call.
        let rc = unsafe { GetDisplayConfigBufferSizes(QDC_ALL_PATHS, &mut n, &mut m) };
        if rc != 0 {
            return Err(rc as u32);
        }
        if n == 0 {
            return Ok((Vec::new(), Vec::new()));
        }
        let mut paths = vec![Path::default(); n as usize];
        m = m.max(1);
        let mut modes = vec![Mode::default(); m as usize];
        // SAFETY: counts match allocated writable arrays, with no topology ID for ALL_PATHS.
        let rc = unsafe {
            QueryDisplayConfig(
                QDC_ALL_PATHS,
                &mut n,
                paths.as_mut_ptr(),
                &mut m,
                modes.as_mut_ptr(),
                null_mut(),
            )
        };
        if rc != 0 {
            return Err(rc as u32);
        }
        paths.truncate(n as usize);
        modes.truncate(m as usize);
        Ok((paths, modes))
    })
    .map_err(|code| error(Operation::Topology, code))
}

// Tie each packet to its request discriminator in a single typed function.
macro_rules! packet {
    ($name:ident,$ty:ty,$kind:ident) => {
        fn $name(adapter: windows_sys::Win32::Foundation::LUID, id: u32) -> Result<$ty> {
            let mut data = <$ty>::default();
            data.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: $kind,
                size: size_of::<$ty>() as u32,
                adapterId: adapter,
                id,
            };
            // SAFETY: each invocation pairs the SDK packet and matching request type.
            // Its repr(C) header is first, and the complete writable packet lives through the call.
            let rc = unsafe { DisplayConfigGetDeviceInfo((&raw mut data).cast()) };
            check(Operation::Topology, rc as u32)?;
            Ok(data)
        }
    };
}
packet!(
    target_name,
    DISPLAYCONFIG_TARGET_DEVICE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME
);
packet!(
    source_name,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME
);
packet!(
    adapter_name,
    DISPLAYCONFIG_ADAPTER_NAME,
    DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME
);
// SDK wingdi.h, DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO_2. The bindings
// expose only the older packet, which cannot distinguish WCG from HDR.
#[repr(C)]
#[derive(Default)]
struct ColorInfo {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    flags: u32,
    encoding: i32,
    bits_per_channel: u32,
    active_mode: i32,
}
const _: () = assert!(size_of::<ColorInfo>() == 36);
const GET_COLOR_INFO_2: i32 = 15;
packet!(color, ColorInfo, GET_COLOR_INFO_2);

fn string(buf: &[u16]) -> Option<String> {
    let end = buf.iter().position(|&x| x == 0)?;
    if end == 0 {
        return None;
    }
    String::from_utf16(&buf[..end]).ok()
}
fn identity(p: &Path) -> Result<(OutputIdentity, Option<bool>)> {
    let t = p.targetInfo;
    let name = target_name(t.adapterId, t.id)?;
    let adapter = adapter_name(t.adapterId, 0)?;
    // SAFETY: value reads the initialized full-width flags union of the returned packet.
    let valid = unsafe { name.flags.Anonymous.value } & 4 != 0;
    let device_path = string(&name.monitorDevicePath);
    let hardware_id = verified_id(
        valid,
        name.edidManufactureId,
        name.edidProductCodeId,
        device_path.as_deref(),
    );
    let technology = match t.outputTechnology {
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI => Technology::Hdmi,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL => Technology::DisplayPort,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DVI => Technology::Dvi,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HD15 => Technology::Vga,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
        | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS
        | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
        | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED => Technology::Internal,
        _ => Technology::Other,
    };
    let hdr = match color(t.adapterId, t.id) {
        Ok(c) => match c.active_mode {
            2 => Some(true),
            0 | 1 => Some(false),
            _ => None,
        },
        Err(_) => None,
    };
    Ok((
        OutputIdentity {
            technology,
            hardware_id,
            friendly_name: string(&name.monitorFriendlyDeviceName),
            device_path,
            adapter_path: string(&adapter.adapterDevicePath),
            connector_instance: Some(name.connectorInstance),
        },
        hdr,
    ))
}
fn read() -> Result<(Vec<Path>, Vec<Mode>, Topology)> {
    let (paths, modes) = query()?;
    let mut native_error = None;
    let t = topology(&paths, &modes, |p| {
        identity(p).map_err(|e| {
            native_error = Some(e);
            CHANGED
        })
    })
    .map_err(|kind| native_error.unwrap_or_else(|| failure(Operation::Topology, kind)))?;
    Ok((paths, modes, t))
}

impl WindowsBackend {
    fn console(&self) -> Result<()> {
        if !self.session()?.can_change() {
            return Err(failure(
                Operation::Session,
                BackendErrorKind::SessionUnavailable,
            ));
        }
        Ok(())
    }
    fn submit(&self, plan: &Plan, save: Option<Persistence>) -> Result<()> {
        self.checked_submit(plan, save, || true)
    }
    /// Run the liveness check after rebuilding the native arrays, directly
    /// before the display call. Recovery and permanent saves remain unguarded.
    pub fn checked_submit(
        &self,
        plan: &Plan,
        save: Option<Persistence>,
        ready: impl FnOnce() -> bool,
    ) -> Result<()> {
        self.console()?;
        let op = if save.is_some() {
            Operation::Apply
        } else {
            Operation::Validate
        };
        let (paths, modes, t) = read()?;
        let (p, m, extra) = prepare(&paths, &modes, plan, &t).map_err(|k| failure(op, k))?;
        let options = flags(save, extra);
        if !ready() {
            return Err(failure(op, BackendErrorKind::Failure));
        }
        // SAFETY: Plan is nonempty, both owned arrays remain live, indices were rebuilt
        // against m, and these flags specify supplied arrays with one operation.
        let rc = unsafe {
            SetDisplayConfig(
                p.len() as u32,
                p.as_ptr(),
                m.len() as u32,
                m.as_ptr(),
                options,
            )
        };
        check(op, rc as u32)
    }
}
impl DisplayBackend for WindowsBackend {
    fn topology(&self) -> Result<Topology> {
        read().map(|(_, _, t)| t)
    }
    fn modes(&self, output: &OutputKey) -> Result<Option<Vec<DisplayMode>>> {
        let (paths, _, t) = read()?;
        let o = t
            .outputs
            .iter()
            .find(|o| o.key == *output)
            .ok_or_else(|| failure(Operation::Modes, CHANGED))?;
        let Some(a) = &o.active else { return Ok(None) };
        let p = paths
            .iter()
            .find(|p| active(p) && key(p) == *output)
            .ok_or_else(|| failure(Operation::Modes, CHANGED))?;
        let name = source_name(p.sourceInfo.adapterId, p.sourceInfo.id)?;
        let buf = &name.viewGdiDeviceName;
        if string(buf).is_none() {
            return Ok(None);
        }
        let mut result = vec![a.mode];
        for i in 0..u32::MAX {
            let mut d = DEVMODEW {
                dmSize: size_of::<DEVMODEW>() as u16,
                ..Default::default()
            };
            // SAFETY: checked NUL-terminated source name, initialized DEVMODEW of
            // advertised size, and zero driver-extra bytes. Zero ends enumeration.
            if unsafe { EnumDisplaySettingsW(buf.as_ptr(), i, &mut d) } == 0 {
                break;
            }
            if d.dmDisplayFrequency <= 1 || d.dmPelsWidth == 0 || d.dmPelsHeight == 0 {
                continue;
            }
            let mode = DisplayMode {
                resolution: Resolution {
                    width: d.dmPelsWidth,
                    height: d.dmPelsHeight,
                },
                refresh: RefreshRate::new(d.dmDisplayFrequency, 1)
                    .map_err(|_| failure(Operation::Modes, INVALID))?,
            };
            if !result.contains(&mode) {
                result.push(mode)
            }
        }
        Ok(Some(result))
    }
    fn validate(&self, plan: &Plan) -> Result<()> {
        self.submit(plan, None)
    }
    fn apply(&self, plan: &Plan, persistence: Persistence) -> Result<()> {
        self.submit(plan, Some(persistence))
    }
    fn extend_all(&self) -> Result<()> {
        self.console()?;
        // SAFETY: a topology request requires zero counts and null arrays. Windows
        // chooses the extended topology, never a supplied empty configuration.
        let rc = unsafe { SetDisplayConfig(0, null(), 0, null(), SDC_APPLY | SDC_TOPOLOGY_EXTEND) };
        check(Operation::ExtendAll, rc as u32)
    }
    fn session(&self) -> Result<SessionState> {
        let mut id = 0;
        // SAFETY: current process ID is valid and id is writable for the entire call.
        if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut id) } == 0 {
            // SAFETY: read this thread's last error immediately after the failed BOOL call.
            let code = unsafe { GetLastError() };
            return Err(BackendError {
                operation: Operation::Session,
                kind: BackendErrorKind::SessionUnavailable,
                code: Some(code),
            });
        }
        // SAFETY: neither function takes pointers, SM_REMOTESESSION is a valid metric.
        let (console, remote) = unsafe {
            (
                WTSGetActiveConsoleSessionId(),
                GetSystemMetrics(SM_REMOTESESSION),
            )
        };
        Ok(if id == 0 || console == u32::MAX {
            SessionState::Disconnected
        } else if remote != 0 {
            SessionState::Remote
        } else if id != console {
            SessionState::Disconnected
        } else {
            SessionState::Console
        })
    }
}

#[cfg(test)]
fn edid_matches_path(name: &DISPLAYCONFIG_TARGET_DEVICE_NAME) -> bool {
    // SAFETY: packet flags contain a fully initialized 32-bit value.
    let valid = unsafe { name.flags.Anonymous.value } & 4 != 0;
    let path = string(&name.monitorDevicePath);
    if valid
        && let Some(part) = path.as_deref().and_then(|s| s.split('#').nth(1))
        && part.len() == 7
    {
        return hardware(valid, name.edidManufactureId, name.edidProductCodeId)
            .is_some_and(|id| part.eq_ignore_ascii_case(&id));
    }
    true
}
#[test]
fn raw_edid_comparison_detects_swapped_bytes() {
    let mut name = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
    name.flags.Anonymous.value = 4;
    name.edidManufactureId = 0x4304;
    name.edidProductCodeId = 0x1234;
    for (c, u) in name
        .monitorDevicePath
        .iter_mut()
        .zip(r"\\?\DISPLAY#ABC1234#synthetic".encode_utf16())
    {
        *c = u;
    }
    assert!(edid_matches_path(&name));
    name.edidManufactureId = 0x0443;
    assert!(!edid_matches_path(&name));
}

#[cfg(windows)]
#[test]
fn raw_edid_matches_windows_device_path() {
    let paths = match query() {
        Ok((paths, _)) => paths,
        Err(e)
            if matches!(
                e.kind,
                BackendErrorKind::AccessDenied | BackendErrorKind::Unsupported
            ) =>
        {
            return;
        }
        Err(e) => panic!("{e}"),
    };
    for p in paths
        .into_iter()
        .filter(|p| p.targetInfo.targetAvailable != 0)
    {
        let name = target_name(p.targetInfo.adapterId, p.targetInfo.id).unwrap();
        assert!(edid_matches_path(&name), "EDID mismatch");
    }
}
