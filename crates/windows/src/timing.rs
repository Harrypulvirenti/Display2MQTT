use super::*;

// v1 stores desktop dimensions, path preferences and individual signal fields.
// Never serialize ABI padding, identifiers, path indices or device names.
pub(super) fn encode(
    d: DISPLAYCONFIG_SOURCE_MODE,
    t: DISPLAYCONFIG_PATH_TARGET_INFO,
    v: Signal,
) -> ResultOf<Timing> {
    // SAFETY: videoStandard aliases the entire initialized 32-bit signal union.
    let standard = unsafe { v.Anonymous.videoStandard };
    // Live and recovery timings always contain a submit-ready v1 preference.
    let custom = t.scaling == DISPLAYCONFIG_SCALING_CUSTOM;
    let fields = [
        d.width,
        d.height,
        t.rotation as u32,
        if custom {
            DISPLAYCONFIG_SCALING_PREFERRED
        } else {
            t.scaling
        } as u32,
        d.pixelFormat as u32,
        v.hSyncFreq.Numerator,
        v.hSyncFreq.Denominator,
        v.vSyncFreq.Numerator,
        v.vSyncFreq.Denominator,
        v.activeSize.cx,
        v.activeSize.cy,
        v.totalSize.cx,
        v.totalSize.cy,
        standard,
        v.scanLineOrdering as u32,
    ];
    Timing::try_from(format!(
        "v1:{},{}",
        v.pixelRate,
        fields.map(|x| x.to_string()).join(",")
    ))
    .map_err(|_| INVALID)
}
pub(super) struct Capture {
    pub signal: Signal,
    pub preferences: Preferences,
}
pub(super) fn decode(t: &Timing, mode: DisplayMode) -> ResultOf<Capture> {
    let s = t.as_str();
    if s.len() > 200 {
        return Err(INVALID);
    }
    let mut parts = s
        .strip_prefix("v1:")
        .or_else(|| s.strip_prefix("v2:custom:"))
        .ok_or(INVALID)?
        .split(',');
    let mut next = || {
        parts
            .next()
            .filter(|x| x.bytes().all(|b| b.is_ascii_digit()))
            .ok_or(INVALID)
    };
    let pixel_rate = next()?.parse::<u64>().map_err(|_| INVALID)?;
    let mut fields = [0u32; 15];
    for x in &mut fields {
        *x = next()?.parse().map_err(|_| INVALID)?;
    }
    let [w, h, r, s, f, hn, hd, vn, vd, x, y, tx, ty, standard, scan] = fields;
    if parts.next().is_some() || (w, h) != (mode.resolution.width, mode.resolution.height) {
        return Err(INVALID);
    }
    if s == DISPLAYCONFIG_SCALING_CUSTOM as u32
        || (t.custom_scaling() && s != DISPLAYCONFIG_SCALING_PREFERRED as u32)
    {
        return Err(INVALID);
    }
    let preferences = preferences(r as i32, s as i32, f as i32).map_err(|_| INVALID)?;
    let mut signal = Signal {
        pixelRate: pixel_rate,
        hSyncFreq: DISPLAYCONFIG_RATIONAL {
            Numerator: hn,
            Denominator: hd,
        },
        vSyncFreq: DISPLAYCONFIG_RATIONAL {
            Numerator: vn,
            Denominator: vd,
        },
        scanLineOrdering: scan as i32,
        ..Default::default()
    };
    signal.activeSize.cx = x;
    signal.activeSize.cy = y;
    signal.totalSize.cx = tx;
    signal.totalSize.cy = ty;
    signal.Anonymous.videoStandard = standard;
    validate_signal(&signal, mode, r as i32, s as i32)?;
    Ok(Capture {
        signal,
        preferences,
    })
}

// Compare capture rates by cross multiplication. Allow 0.5% for nominal
// rates, including 60 Hz reduced blanking. Products use at most
// 97 bits before scaling. Requested refresh matching stays stricter in core.
fn near(a: u128, b: u128) -> bool {
    a.abs_diff(b) * 200 <= b
}

pub(super) fn validate_geometry(
    v: &Signal,
    Resolution {
        width: w,
        height: h,
    }: Resolution,
    rotation: i32,
    scaling: i32,
) -> ResultOf<()> {
    let (dw, dh) = if matches!(rotation, 2 | 4) {
        (h, w)
    } else {
        (w, h)
    };
    let (x, y) = (v.activeSize.cx, v.activeSize.cy);
    if (scaling == DISPLAYCONFIG_SCALING_IDENTITY && (x, y) != (dw, dh))
        || (scaling == DISPLAYCONFIG_SCALING_CENTERED && (x < dw || y < dh))
    {
        return Err(INVALID);
    }
    Ok(())
}

fn validate_signal(v: &Signal, mode: DisplayMode, rotation: i32, scaling: i32) -> ResultOf<()> {
    validate_geometry(v, mode.resolution, rotation, scaling)?;
    let (x, y) = (v.activeSize.cx, v.activeSize.cy);
    let (tx, ty) = (v.totalSize.cx, v.totalSize.cy);
    let (vn, vd) = (v.vSyncFreq.Numerator, v.vSyncFreq.Denominator);
    let (hn, hd) = (v.hSyncFreq.Numerator, v.hSyncFreq.Denominator);
    // SAFETY: the initialized signal union spans exactly one videoStandard word.
    let standard = unsafe { v.Anonymous.videoStandard };
    if !mode
        .refresh
        .matches(RefreshRate::new(vn, vd).map_err(|_| INVALID)?)
        || x == 0
        || y == 0
        || tx < x
        || ty < y
        || v.pixelRate == 0
        || hn == 0
        || hd == 0
        || standard >> 22 != 0
        || !(0..=3).contains(&v.scanLineOrdering)
    {
        return Err(INVALID);
    }
    let lines = u128::from(ty) * u128::from(vn);
    let pixels = lines * u128::from(tx);
    let agrees = |fields: u128| {
        near(u128::from(v.pixelRate) * u128::from(vd) * fields, pixels)
            && near(
                u128::from(hn) * u128::from(vd) * fields,
                lines * u128::from(hd),
            )
    };
    // Interlaced timings may report fields per second with full-frame totals.
    if agrees(1) || (matches!(v.scanLineOrdering, 2 | 3) && agrees(2)) {
        Ok(())
    } else {
        Err(INVALID)
    }
}
