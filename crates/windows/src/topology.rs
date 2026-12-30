use super::*;

// EDID bytes 8..10 are big endian EISA letters, 10..12 little endian product.
// Windows loads both as little endian WORDs. Only use valid EDID fields.
pub(super) fn hardware(valid: bool, manufacturer: u16, product: u16) -> Option<String> {
    let id = manufacturer.swap_bytes();
    if !valid || id >> 15 != 0 {
        return None;
    }
    let mut name = String::new();
    for shift in [10, 5, 0] {
        let n = ((id >> shift) & 31) as u8;
        if !(1..=26).contains(&n) {
            return None;
        }
        name.push(char::from(b'A' + n - 1));
    }
    Some(format!("{name}{product:04X}"))
}
pub(super) fn preferences(r: i32, s: i32, f: i32) -> ResultOf<Preferences> {
    Ok(Preferences {
        rotation: match r {
            1 => Rotation::Identity,
            2 => Rotation::Clockwise90,
            3 => Rotation::Clockwise180,
            4 => Rotation::Clockwise270,
            _ => return Err(BackendErrorKind::Unsupported),
        },
        scaling: match s {
            1 => Scaling::Identity,
            2 => Scaling::Centered,
            3 => Scaling::Stretched,
            4 => Scaling::AspectRatio,
            DISPLAYCONFIG_SCALING_CUSTOM => Scaling::Custom,
            128 => Scaling::Preferred,
            _ => return Err(BackendErrorKind::Unsupported),
        },
        pixel_format: match f {
            1 => PixelFormat::Indexed8,
            2 => PixelFormat::Rgb16,
            3 => PixelFormat::Rgb24,
            4 => PixelFormat::Rgb32,
            5 => PixelFormat::Other,
            _ => return Err(BackendErrorKind::Unsupported),
        },
    })
}
pub(super) fn adapter(a: windows_sys::Win32::Foundation::LUID) -> i64 {
    (i64::from(a.HighPart) << 32) | i64::from(a.LowPart)
}
pub(super) fn key(p: &Path) -> OutputKey {
    OutputKey::new(adapter(p.targetInfo.adapterId), p.targetInfo.id)
}
pub(super) fn source(p: &Path) -> (i64, u32) {
    (adapter(p.sourceInfo.adapterId), p.sourceInfo.id)
}
pub(super) fn active(p: &Path) -> bool {
    p.flags & 1 != 0
}

pub(super) fn current(
    p: &Path,
    m: &[Mode],
) -> ResultOf<(DISPLAYCONFIG_SOURCE_MODE, Signal, DisplayMode)> {
    // SAFETY: legacy QueryDisplayConfig initializes both full-width modeInfoIdx fields.
    let (si, ti) = unsafe {
        (
            p.sourceInfo.Anonymous.modeInfoIdx,
            p.targetInfo.Anonymous.modeInfoIdx,
        )
    };
    let a = m.get(si as usize).ok_or(CHANGED)?;
    let b = m.get(ti as usize).ok_or(CHANGED)?;
    if a.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE
        || b.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_TARGET
        || (adapter(a.adapterId), a.id) != source(p)
        || (adapter(b.adapterId), b.id) != key(p).backend_parts()
    {
        return Err(CHANGED);
    }
    // SAFETY: the checked infoType tags designate initialized source and target arms.
    let (d, v) = unsafe {
        (
            a.Anonymous.sourceMode,
            b.Anonymous.targetMode.targetVideoSignalInfo,
        )
    };
    let refresh =
        RefreshRate::new(v.vSyncFreq.Numerator, v.vSyncFreq.Denominator).map_err(|_| CHANGED)?;
    if d.width == 0 || d.height == 0 {
        return Err(CHANGED);
    }
    Ok((
        d,
        v,
        DisplayMode {
            resolution: Resolution {
                width: d.width,
                height: d.height,
            },
            refresh,
        },
    ))
}
pub(super) fn topology(
    paths: &[Path],
    m: &[Mode],
    mut identity: impl FnMut(&Path) -> ResultOf<(OutputIdentity, Option<bool>)>,
) -> ResultOf<Topology> {
    let mut desktops = std::collections::HashMap::new();
    let mut outputs: Vec<Output> = vec![];
    // Active routes take priority over alternate inactive routes to the same target.
    for p in paths
        .iter()
        .filter(|p| active(p))
        .chain(paths.iter().filter(|p| !active(p)))
    {
        if p.targetInfo.targetAvailable == 0 || outputs.iter().any(|o| o.key == key(p)) {
            if active(p) {
                return Err(CHANGED);
            }
            continue;
        }
        let state = if active(p) {
            let (d, v, mode) = current(p, m)?;
            let t = p.targetInfo;
            let position = Position {
                x: d.position.x,
                y: d.position.y,
            };
            // Clones share a desktop. Contradictory records for one source
            // must never appear to core as an extended layout.
            if let Some(previous) = desktops.insert(source(p), (position, mode.resolution))
                && previous != (position, mode.resolution)
            {
                return Err(CHANGED);
            }
            let preferences = preferences(t.rotation, t.scaling, d.pixelFormat)?;
            // Recovery needs the observed desktop even when its timing cannot be reused.
            let timing = timing::encode(d, t, v)
                .ok()
                .filter(|value| timing::decode(value, mode).is_ok());
            Some(ActiveState {
                mode,
                position,
                primary: position == Position::default(),
                preferences: Some(preferences),
                timing,
            })
        } else {
            None
        };
        let (identity, hdr_enabled) = identity(p)?;
        outputs.push(Output {
            key: key(p),
            identity,
            active: state,
            hdr_enabled,
        });
    }
    Ok(Topology { outputs })
}
pub(super) fn verified_id(
    valid: bool,
    manufacturer: u16,
    product: u16,
    path: Option<&str>,
) -> Option<String> {
    let decoded = hardware(valid, manufacturer, product)?;
    if let Some(component) = path.and_then(|s| s.split('#').nth(1))
        && component.len() == 7
        && !component.eq_ignore_ascii_case(&decoded)
    {
        return None;
    }
    Some(decoded)
}
