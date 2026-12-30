use super::*;
use std::collections::HashSet;

// Augment a matching among inactive targets. An active wanted route is fixed.
// Greedy selection alone can strand a target with just one possible source.
fn assign(
    i: usize,
    paths: &[Path],
    wanted: &[PlannedOutput],
    chosen: &mut [Option<Path>],
    seen: &mut HashSet<(i64, u32)>,
) -> bool {
    for p in paths
        .iter()
        .filter(|p| key(p) == wanted[i].key && p.targetInfo.targetAvailable != 0)
    {
        if !seen.insert(source(p)) {
            continue;
        }
        if let Some(j) = chosen
            .iter()
            .position(|q| q.is_some_and(|q| source(&q) == source(p)))
            && (chosen[j].as_ref().is_some_and(active) || !assign(j, paths, wanted, chosen, seen))
        {
            continue;
        }
        chosen[i] = Some(*p);
        return true;
    }
    false
}
pub(super) fn build(
    paths: &[Path],
    m: &[Mode],
    plan: &Plan,
) -> ResultOf<(Vec<Path>, Vec<Mode>, u32)> {
    let wanted = plan.outputs();
    let mut chosen: Vec<_> = wanted
        .iter()
        .map(|o| paths.iter().find(|p| active(p) && key(p) == o.key).copied())
        .collect();
    for i in 0..wanted.len() {
        if chosen[i].is_none() && !assign(i, paths, wanted, &mut chosen, &mut HashSet::new()) {
            return Err(CHANGED);
        }
    }
    let mut out = vec![];
    let mut modes = vec![];
    let mut flags = 0;
    for (p, o) in chosen.into_iter().zip(wanted) {
        let mut p = p.ok_or(CHANGED)?;
        if p.targetInfo.targetAvailable == 0 || out.iter().any(|q| source(q) == source(&p)) {
            return Err(CHANGED);
        }
        let a = &o.state;
        let capture = a
            .timing
            .as_ref()
            .map(|t| timing::decode(t, a.mode))
            .transpose()?;
        let mut d = DISPLAYCONFIG_SOURCE_MODE::default();
        // A plan may carry known preferences even for an inactive rollback target.
        // Resolve once for validation, temporary apply and persistence alike.
        let prefs = a
            .preferences
            .or_else(|| capture.as_ref().map(|c| c.preferences))
            .unwrap_or_default();
        let running = if active(&p) {
            let (_, v, mode) = current(&p, m)?;
            (mode.resolution == a.mode.resolution && mode.refresh.matches(a.mode.refresh))
                .then_some(v)
        } else {
            None
        };
        p.targetInfo.rotation = match prefs.rotation {
            Rotation::Identity => 1,
            Rotation::Clockwise90 => 2,
            Rotation::Clockwise180 => 3,
            Rotation::Clockwise270 => 4,
        };
        p.targetInfo.scaling = match prefs.scaling {
            Scaling::Identity => 1,
            Scaling::Centered => 2,
            Scaling::Stretched => 3,
            Scaling::AspectRatio => 4,
            // Only vendor software can supply private CUSTOM context.
            Scaling::Preferred | Scaling::Custom => DISPLAYCONFIG_SCALING_PREFERRED,
        };
        d.pixelFormat = match prefs.pixel_format {
            PixelFormat::Indexed8 => 1,
            PixelFormat::Rgb16 => 2,
            PixelFormat::Rgb24 => 3,
            PixelFormat::Rgb32 => 4,
            PixelFormat::Other => 5,
        };
        d.width = a.mode.resolution.width;
        d.height = a.mode.resolution.height;
        d.position.x = a.position.x;
        d.position.y = a.position.y;
        p.flags = 1;
        p.sourceInfo.Anonymous.modeInfoIdx = modes.len() as u32;
        let mut sm = Mode {
            infoType: DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
            id: p.sourceInfo.id,
            adapterId: p.sourceInfo.adapterId,
            ..Default::default()
        };
        sm.Anonymous.sourceMode = d;
        modes.push(sm);
        let t = &mut p.targetInfo;
        let running = running.filter(|v| {
            timing::validate_geometry(v, a.mode.resolution, t.rotation, t.scaling).is_ok()
        });
        let signal = match (running, capture) {
            (Some(v), _) => Some(v),
            (None, Some(c)) => {
                timing::validate_geometry(&c.signal, a.mode.resolution, t.rotation, t.scaling)?;
                Some(c.signal)
            }
            (None, None) => None,
        };
        if let Some(v) = signal {
            t.Anonymous.modeInfoIdx = modes.len() as u32;
            t.refreshRate = v.vSyncFreq;
            t.scanLineOrdering = v.scanLineOrdering;
            let mut tm = Mode {
                infoType: DISPLAYCONFIG_MODE_INFO_TYPE_TARGET,
                id: t.id,
                adapterId: t.adapterId,
                ..Default::default()
            };
            tm.Anonymous.targetMode = DISPLAYCONFIG_TARGET_MODE {
                targetVideoSignalInfo: v,
            };
            modes.push(tm);
        } else {
            t.Anonymous.modeInfoIdx = u32::MAX;
            t.refreshRate = DISPLAYCONFIG_RATIONAL {
                Numerator: a.mode.refresh.numerator(),
                Denominator: a.mode.refresh.denominator(),
            };
            t.scanLineOrdering = DISPLAYCONFIG_SCANLINE_ORDERING_UNSPECIFIED;
            flags |= SDC_ALLOW_CHANGES;
        }
        out.push(p);
    }
    Ok((out, modes, flags))
}
