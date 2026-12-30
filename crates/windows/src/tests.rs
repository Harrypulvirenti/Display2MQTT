use super::*;

fn path(adapter: u32, s: u32, t: u32) -> Path {
    let mut p = Path::default();
    p.sourceInfo.adapterId.LowPart = adapter;
    p.targetInfo.adapterId.LowPart = adapter;
    p.sourceInfo.id = s;
    p.targetInfo.id = t;
    p.targetInfo.targetAvailable = 1;
    p.sourceInfo.Anonymous.modeInfoIdx = u32::MAX;
    p.targetInfo.Anonymous.modeInfoIdx = u32::MAX;
    p
}
pub(crate) fn fixture() -> (Vec<Path>, Vec<Mode>) {
    let mut paths = vec![];
    let mut modes = vec![];
    for (i, hz) in [144, 85].into_iter().enumerate() {
        let mut p = path(42, i as u32, 70 + i as u32);
        p.flags = 1;
        p.targetInfo.rotation = DISPLAYCONFIG_ROTATION_IDENTITY;
        p.targetInfo.scaling = DISPLAYCONFIG_SCALING_IDENTITY;
        p.sourceInfo.Anonymous.modeInfoIdx = modes.len() as u32;
        let mut m = Mode {
            adapterId: p.sourceInfo.adapterId,
            id: p.sourceInfo.id,
            infoType: DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
            ..Default::default()
        };
        let mut d = DISPLAYCONFIG_SOURCE_MODE {
            width: 1920,
            height: 1080,
            pixelFormat: DISPLAYCONFIG_PIXELFORMAT_32BPP,
            ..Default::default()
        };
        d.position.x = 1920 * i as i32;
        m.Anonymous.sourceMode = d;
        modes.push(m);
        p.targetInfo.Anonymous.modeInfoIdx = modes.len() as u32;
        let mut m = Mode {
            adapterId: p.targetInfo.adapterId,
            id: p.targetInfo.id,
            infoType: DISPLAYCONFIG_MODE_INFO_TYPE_TARGET,
            ..Default::default()
        };
        let mut v = Signal {
            pixelRate: 2200 * 1125 * hz as u64,
            scanLineOrdering: DISPLAYCONFIG_SCANLINE_ORDERING_PROGRESSIVE,
            ..Default::default()
        };
        v.activeSize.cx = 1920;
        v.activeSize.cy = 1080;
        v.totalSize.cx = 2200;
        v.totalSize.cy = 1125;
        v.vSyncFreq = DISPLAYCONFIG_RATIONAL {
            Numerator: hz,
            Denominator: 1,
        };
        v.hSyncFreq = DISPLAYCONFIG_RATIONAL {
            Numerator: 1125 * hz,
            Denominator: 1,
        };

        m.Anonymous.targetMode = DISPLAYCONFIG_TARGET_MODE {
            targetVideoSignalInfo: v,
        };
        modes.push(m);
        paths.push(p);
    }
    (paths, modes)
}
fn read(p: &[Path], m: &[Mode]) -> ResultOf<Topology> {
    topology(p, m, |a| {
        Ok((
            OutputIdentity {
                technology: if a.targetInfo.id == 70 {
                    Technology::DisplayPort
                } else {
                    Technology::Hdmi
                },
                hardware_id: Some(format!("ABC{:04X}", a.targetInfo.id)),
                device_path: None,
                adapter_path: None,
                friendly_name: None,
                connector_instance: None,
            },
            None,
        ))
    })
}
fn desired(t: &Topology) -> Vec<PlannedOutput> {
    t.active()
        .map(|(o, a)| PlannedOutput {
            key: o.key,
            identity: o.identity.clone(),
            state: a.clone(),
        })
        .collect()
}
#[test]
fn round_trip() {
    let (mut p, mut m) = fixture();
    let baseline = read(&p, &m).unwrap();
    let both = desired(&baseline);
    assert_eq!(both.len(), 2);
    assert!(both.iter().all(|o| o.state.timing.is_some()));
    for ids in [&[0usize][..], &[1][..], &[0, 1][..]] {
        let mut wanted: Vec<_> = ids.iter().map(|&i| both[i].clone()).collect();
        wanted[0].state.primary = true;
        wanted[0].state.position = Position::default();
        let live = read(&p, &m).unwrap();
        let plan = Plan::new(wanted.clone(), &live).unwrap();
        let (paths, modes, flags) = build(&p, &m, &plan).unwrap();
        assert_eq!(flags, 0);
        p = paths;
        m = modes;
        p.extend([path(42, 0, 70), path(42, 1, 71)]);
        let after = read(&p, &m).unwrap();
        assert_eq!(after.outputs.len(), 2);
        for w in wanted {
            assert!(after.active().any(|(o, a)| o.key == w.key && *a == w.state));
        }
    }
}
#[test]
fn edid_order() {
    assert_eq!(hardware(true, 0x4304, 0x1234).as_deref(), Some("ABC1234"));
    assert_eq!(hardware(false, 0x4304, 0x1234), None);
    assert_eq!(hardware(true, 0, 0), None);
}
#[test]
fn invalid_index_or_owner() {
    for i in 0..4 {
        let (mut p, mut m) = fixture();
        match i {
            0 => p[0].targetInfo.Anonymous.modeInfoIdx = u32::MAX,
            1 => m[0].adapterId.LowPart += 1,
            2 => m[1].id += 1,
            _ => p[0].sourceInfo.Anonymous.modeInfoIdx = 1,
        }
        assert!(read(&p, &m).is_err());
    }
}
#[test]
fn clone_and_distinct_adapters() {
    let (mut p, mut m) = fixture();
    p[1].sourceInfo = p[0].sourceInfo;
    assert!(read(&p, &m).unwrap().has_clone());
    p[1].sourceInfo.adapterId.LowPart = 43;
    p[1].sourceInfo.Anonymous.modeInfoIdx = 2;
    m[2].id = 0;
    m[2].adapterId = p[1].sourceInfo.adapterId;
    let t = read(&p, &m).unwrap();
    let plan = Plan::new(desired(&t), &t).unwrap();
    assert!(build(&p, &m, &plan).is_ok());
}
#[test]
fn assign_free_sources() {
    let (p, m) = fixture();
    let t = read(&p, &m).unwrap();
    let plan = Plan::new(desired(&t), &t).unwrap();
    let mut choices = vec![path(42, 3, 70), path(42, 3, 71)];
    assert!(build(&choices, &[], &plan).is_err());
    choices.push(path(42, 4, 70));
    let (out, _, _) = build(&choices, &[], &plan).unwrap();
    assert_eq!((out[0].sourceInfo.id, out[1].sourceInfo.id), (4, 3));
}
#[test]
fn timing_order_and_invalid_capture() {
    let (mut p, m) = fixture();
    let t = read(&p, &m).unwrap();
    let mut w = desired(&t);
    p[0].targetInfo.scaling = DISPLAYCONFIG_SCALING_CENTERED;
    let plan = Plan::new(w.clone(), &t).unwrap();
    let (out, _, _) = build(&p, &m, &plan).unwrap();
    assert_eq!(out[0].targetInfo.scaling, DISPLAYCONFIG_SCALING_IDENTITY);
    w[0].state.mode.refresh = RefreshRate::new(60000, 1001).unwrap();
    for bad in [
        w[0].state.timing.clone().unwrap(),
        Timing::try_from("v1:bad".to_string()).unwrap(),
    ] {
        w[0].state.timing = Some(bad);
        assert!(matches!(
            build(&p, &m, &Plan::new(w.clone(), &t).unwrap()),
            Err(BackendErrorKind::ValidationFailed)
        ));
    }
    w[0].state.timing = None;
    let (out, modes, flags) = build(&p, &m, &Plan::new(w, &t).unwrap()).unwrap();
    assert_eq!(flags, SDC_ALLOW_CHANGES);
    assert_eq!(modes.len(), 3);
    assert_eq!(out[0].targetInfo.refreshRate.Denominator, 1001);
}
#[test]
fn bounded_retry() {
    let mut calls = 0;
    assert_eq!(
        retry(|| {
            calls += 1;
            Err::<(), _>(122)
        }),
        Err(122)
    );
    assert_eq!(calls, 4);
    assert_eq!(retry(|| Err::<(), _>(5)), Err(5));
}
#[test]
fn persistence_flags() {
    assert_eq!(flags(None, 0), 0x60);
    assert_eq!(flags(Some(Persistence::Temporary), 0), 0xa0);
    assert_eq!(
        flags(Some(Persistence::Save), SDC_ALLOW_CHANGES),
        0xa0 | SDC_ALLOW_CHANGES | SDC_SAVE_TO_DATABASE
    );
}
#[test]
fn vanished_target_and_replaced_key() {
    let (p, m) = fixture();
    let t = read(&p, &m).unwrap();
    let plan = Plan::new(desired(&t), &t).unwrap();
    let mut live = t.clone();
    live.outputs[0].key = OutputKey::new(1, 2);
    assert!(matches!(prepare(&p, &m, &plan, &live), Err(CHANGED)));
    live.outputs.remove(0);
    assert!(matches!(prepare(&p, &m, &plan, &live), Err(CHANGED)));
}
#[test]
fn native_error_codes() {
    for (code, kind) in [
        (5, BackendErrorKind::AccessDenied),
        (50, BackendErrorKind::Unsupported),
        (1610, INVALID),
    ] {
        let e = error(Operation::Validate, code);
        assert_eq!(e.code, Some(code));
        assert_eq!(e.kind, kind);
    }
}

#[test]
fn conflicting_source_indices_are_refused() {
    let (mut p, mut m) = fixture();
    p[1].sourceInfo.id = p[0].sourceInfo.id;
    m[2].id = m[0].id;
    assert!(matches!(read(&p, &m), Err(CHANGED)));
}
#[test]
fn capture_rejects_impossible_unscaled_signal() {
    let (p, m) = fixture();
    let t = read(&p, &m).unwrap();
    let mut w = desired(&t);
    let raw = w[0]
        .state
        .timing
        .as_ref()
        .unwrap()
        .as_str()
        .replace(",1920,1080,2200", ",1,1080,2200");
    w[0].state.timing = Some(Timing::try_from(raw).unwrap());
    assert!(matches!(
        build(&p, &m, &Plan::new(w, &t).unwrap()),
        Err(INVALID)
    ));
}

#[test]
fn edid_must_agree_with_device_path() {
    assert_eq!(
        verified_id(true, 0x4304, 0x1234, Some(r"\\?\DISPLAY#ABC1234#synthetic")).as_deref(),
        Some("ABC1234")
    );
    assert_eq!(
        verified_id(true, 0x4304, 0x1234, Some(r"\\?\DISPLAY#DEF1234#synthetic")),
        None
    );
    assert_eq!(
        verified_id(
            false,
            0x4304,
            0x1234,
            Some(r"\\?\DISPLAY#ABC1234#synthetic")
        ),
        None
    );
}

#[test]
fn changed_live_mode_restores_planned_desktop() {
    for rotation in [1, 2] {
        let (mut p, mut m) = fixture();
        if rotation == 1 {
            m[0].Anonymous.sourceMode.width = 1280;
            m[0].Anonymous.sourceMode.height = 720;
            p[0].targetInfo.scaling = 3;
        } else {
            m[0].Anonymous.sourceMode.width = 1080;
            m[0].Anonymous.sourceMode.height = 1920;
            p[0].targetInfo.rotation = rotation;
        }
        m[0].Anonymous.sourceMode.pixelFormat = 3;
        let saved = read(&p, &m).unwrap();
        let plan = Plan::new(desired(&saved), &saved).unwrap();
        let (p, m) = fixture();
        let (out, modes, _) = prepare(&p, &m, &plan, &read(&p, &m).unwrap()).unwrap();
        assert!(read(&out, &modes).is_ok_and(|t| t == saved));
    }
}

#[test]
fn captured_geometry_must_fit_active_plan() {
    let (p, m) = fixture();
    let t = read(&p, &m).unwrap();
    let mut w = desired(&t);
    // This older stretched signal fits its capture, but the plan requires identity.
    let (mut old, mut modes) = fixture();
    old[0].targetInfo.scaling = DISPLAYCONFIG_SCALING_STRETCHED;
    change_signal(&mut modes, |v| v.activeSize.cx = 2000);
    w[0].state.timing = desired(&read(&old, &modes).unwrap())[0]
        .state
        .timing
        .clone();
    assert!(w[0].state.timing.is_some());
    let plan = Plan::new(w, &t).unwrap();
    let mut live = m;
    set_sixty_hz(&mut live);
    assert!(matches!(
        prepare(&p, &live, &plan, &read(&p, &live).unwrap()),
        Err(INVALID)
    ));
}

fn change_signal(m: &mut [Mode], edit: impl FnOnce(&mut Signal)) {
    // SAFETY: fixture initializes mode 1 as the first target.
    let mut v = unsafe { m[1].Anonymous.targetMode.targetVideoSignalInfo };
    edit(&mut v);
    m[1].Anonymous.targetMode = DISPLAYCONFIG_TARGET_MODE {
        targetVideoSignalInfo: v,
    };
}

#[test]
fn contradictory_clocks_are_refused() {
    let (mut p, m) = fixture();
    let t = read(&p, &m).unwrap();
    let mut w = desired(&t);
    let raw = w[0].state.timing.as_ref().unwrap().as_str().to_owned();
    p[0] = path(42, 0, 70);
    for field in [0, 6, 13] {
        let mut fields: Vec<_> = raw.strip_prefix("v1:").unwrap().split(',').collect();
        fields[field] = if field == 13 { "4096" } else { "1" };
        w[0].state.timing = Some(Timing::try_from(format!("v1:{}", fields.join(","))).unwrap());
        let plan = Plan::new(w.clone(), &t).unwrap();
        assert!(
            matches!(prepare(&p, &m, &plan, &read(&p, &m).unwrap()), Err(INVALID)),
            "field {field}"
        );
    }
}

#[test]
fn recovery_keeps_outputs_without_usable_timing() {
    let (p, mut m) = fixture();
    for rate in [0, 1] {
        change_signal(&mut m, |v| v.pixelRate = rate);
        let t = read(&p, &m).unwrap();
        let outputs = desired(&t);
        assert_eq!(outputs.len(), 2);
        assert!(outputs[0].state.timing.is_none());
        assert!(outputs[1].state.timing.is_some());
    }
}

#[test]
fn unsupported_live_preferences() {
    let (mut p, m) = fixture();
    p[0].targetInfo.scaling = 6;
    assert!(matches!(read(&p, &m), Err(BackendErrorKind::Unsupported)));
    for (r, s, f) in [(0, 1, 1), (1, 99, 1), (1, 1, 99)] {
        assert_eq!(preferences(r, s, f), Err(BackendErrorKind::Unsupported));
    }
}

#[test]
fn trial_signals_survive_capture_but_corrupt_copies_fail() {
    let (mut p, mut m) = fixture();
    // Test C signal fields only. Fixture supplies all route and endpoint IDs.
    for (i, (clock, x, y)) in [(799750000, 3680, 1510), (471520000, 3664, 1514)]
        .into_iter()
        .enumerate()
    {
        let j = i * 2;
        m[j].Anonymous.sourceMode.width = 3440;
        m[j].Anonymous.sourceMode.height = 1440;
        m[j].Anonymous.sourceMode.position.x = i as i32 * 3440;
        change_signal(&mut m[j..], |v| {
            v.pixelRate = clock;
            v.hSyncFreq = DISPLAYCONFIG_RATIONAL {
                Numerator: clock as u32,
                Denominator: x,
            };
            v.activeSize.cx = 3440;
            v.activeSize.cy = 1440;
            v.totalSize.cx = x;
            v.totalSize.cy = y;
            v.Anonymous.videoStandard = 255;
        });
    }
    let t = read(&p, &m).unwrap();
    let w = desired(&t);
    assert!(w.iter().all(|o| o.state.timing.is_some()));
    let plan = Plan::new(w, &t).unwrap();
    p[0] = path(42, 0, 70);
    p[1] = path(42, 1, 71);
    let (out, modes, flags) = prepare(&p, &m, &plan, &read(&p, &m).unwrap()).unwrap();
    assert_eq!(flags, 0);
    assert!(read(&out, &modes).is_ok_and(|after| after == t));
    for o in plan.outputs() {
        let raw = o.state.timing.as_ref().unwrap().as_str();
        let bad = Timing::try_from(format!("v1:1,{}", raw.split_once(',').unwrap().1)).unwrap();
        assert!(matches!(timing::decode(&bad, o.state.mode), Err(INVALID)));
    }
}

#[test]
fn interlaced_field_rate_is_supported() {
    let (p, mut m) = fixture();
    change_signal(&mut m, |v| {
        v.scanLineOrdering = 2;
        v.pixelRate /= 2;
        v.hSyncFreq.Numerator /= 2;
    });
    let t = read(&p, &m).unwrap();
    assert!(desired(&t)[0].state.timing.is_some());
    change_signal(&mut m, |v| v.scanLineOrdering = 1);
    assert!(desired(&read(&p, &m).unwrap())[0].state.timing.is_none());
}

fn set_sixty_hz(m: &mut [Mode]) {
    change_signal(m, |v| {
        v.pixelRate = 148_500_000;
        v.hSyncFreq.Numerator = 67_500;
        v.vSyncFreq.Numerator = 60;
    });
}

#[test]
fn live_signal_survives_apply_and_rollback_without_totals() {
    let (mut p, mut m) = fixture();
    change_signal(&mut m, |v| v.totalSize.cy = 0);
    let t = read(&p, &m).unwrap();
    let snapshot = Snapshot::capture(&t).unwrap();
    let first = desired(&t).remove(0);
    assert!(first.state.timing.is_none());
    let plan = Plan::new(vec![first], &t).unwrap();
    let (out, modes, flags) = prepare(&p, &m, &plan, &t).unwrap();
    assert_eq!(flags, 0);
    assert_eq!(current(&out[0], &modes).unwrap().1.totalSize.cy, 0);
    p[1] = path(42, 1, 71);
    let now = read(&p, &m).unwrap();
    let restore = snapshot.resolve(&now).unwrap();
    let (out, modes, flags) = prepare(&p, &m, &restore, &now).unwrap();
    assert_eq!(flags, 0);
    assert!(read(&out, &modes).is_ok_and(|after| after == t));
}

#[test]
fn reduced_blanking_nominal_capture_and_clock_limits() {
    let (p, mut m) = fixture();
    for (clock, valid) in [(138_500_000, true), (137_000_000, false), (1, false)] {
        change_signal(&mut m, |v| {
            v.totalSize.cx = 2080;
            v.totalSize.cy = 1111;
            v.pixelRate = clock;
            v.hSyncFreq = DISPLAYCONFIG_RATIONAL {
                Numerator: clock as u32,
                Denominator: 2080,
            };
            v.vSyncFreq.Numerator = 60;
        });
        let t = read(&p, &m).unwrap();
        let state = &desired(&t)[0].state;
        assert_eq!(state.timing.is_some(), valid, "clock {clock}");
        let (d, v, mode) = current(&p[0], &m).unwrap();
        let raw = timing::encode(d, p[0].targetInfo, v).unwrap();
        assert_eq!(timing::decode(&raw, mode).is_ok(), valid);
    }
}

#[test]
fn upright_refresh_change_ignores_old_capture_preferences() {
    let (p, m) = fixture();
    let now = read(&p, &m).unwrap();
    let mut w = desired(&now);
    assert_eq!(w[0].state.mode.refresh, RefreshRate::new(144, 1).unwrap());
    let (mut old, mut modes) = fixture();
    old[0].targetInfo.rotation = DISPLAYCONFIG_ROTATION_ROTATE180;
    old[0].targetInfo.scaling = DISPLAYCONFIG_SCALING_CENTERED;
    modes[0].Anonymous.sourceMode.pixelFormat = DISPLAYCONFIG_PIXELFORMAT_24BPP;
    set_sixty_hz(&mut modes);
    let saved = desired(&read(&old, &modes).unwrap()).remove(0);
    w[0].state.mode = saved.state.mode;
    w[0].state.timing = saved.state.timing;
    let expected = w[0].state.preferences;
    let plan = Plan::new(w, &now).unwrap();
    let (out, modes, flags) = prepare(&p, &m, &plan, &now).unwrap();
    assert_eq!(flags, 0);
    let after = desired(&read(&out, &modes).unwrap());
    assert_eq!(
        after[0].state.mode.refresh,
        RefreshRate::new(60, 1).unwrap()
    );
    assert_eq!(after[0].state.preferences, expected);
    // Known preferences remain authoritative even if the target goes inactive.
    let mut off = p;
    off[0] = path(42, 0, 70);
    let (out, modes, _) = prepare(&off, &m, &plan, &read(&off, &m).unwrap()).unwrap();
    assert_eq!(
        desired(&read(&out, &modes).unwrap())[0].state.preferences,
        expected
    );
}

#[test]
fn rollback_restores_rotation_even_when_live_signal_fits() {
    let (mut p, mut m) = fixture();
    let before = read(&p, &m).unwrap();
    let snapshot = Snapshot::capture(&before).unwrap();
    p[0].targetInfo.rotation = DISPLAYCONFIG_ROTATION_ROTATE180;
    p[0].targetInfo.scaling = DISPLAYCONFIG_SCALING_CENTERED;
    m[0].Anonymous.sourceMode.pixelFormat = DISPLAYCONFIG_PIXELFORMAT_24BPP;
    let now = read(&p, &m).unwrap();
    let plan = snapshot.resolve(&now).unwrap();
    let (out, modes, _) = prepare(&p, &m, &plan, &now).unwrap();
    assert!(read(&out, &modes).is_ok_and(|after| after == before));
}

fn restore_identity_from_stretched(with_capture: bool) -> (Vec<Path>, Vec<Mode>, u32) {
    let (mut paths, mut modes) = fixture();
    modes[0].Anonymous.sourceMode.width = 1280;
    modes[0].Anonymous.sourceMode.height = 720;
    set_sixty_hz(&mut modes);
    let stretched = modes.clone();
    change_signal(&mut modes, |v| {
        v.activeSize.cx = 1280;
        v.activeSize.cy = 720;
        v.totalSize.cx = 1650;
        v.totalSize.cy = 750;
        v.pixelRate = 74_250_000;
        v.hSyncFreq.Numerator = 45_000;
    });
    let mut before = read(&paths, &modes).unwrap();
    let state = before.outputs[0].active.as_mut().unwrap();
    assert!(state.timing.is_some());
    if !with_capture {
        state.timing = None;
    }
    let snapshot = Snapshot::capture(&before).unwrap();
    paths[0].targetInfo.scaling = DISPLAYCONFIG_SCALING_STRETCHED;
    let now = read(&paths, &stretched).unwrap();
    prepare(&paths, &stretched, &snapshot.resolve(&now).unwrap(), &now).unwrap()
}

#[test]
fn stretched_signal_falls_back_to_identity_capture() {
    let (paths, modes, flags) = restore_identity_from_stretched(true);
    assert_eq!(flags, 0);
    assert_eq!(paths[0].targetInfo.scaling, DISPLAYCONFIG_SCALING_IDENTITY);
    let (_, v, _) = current(&paths[0], &modes).unwrap();
    assert_eq!((v.activeSize.cx, v.activeSize.cy), (1280, 720));
}

#[test]
fn stretched_signal_without_capture_requests_refresh_only() {
    let (paths, modes, flags) = restore_identity_from_stretched(false);
    assert_eq!(flags, SDC_ALLOW_CHANGES);
    assert_eq!(modes.len(), 3);
    let t = paths[0].targetInfo;
    assert_eq!(t.scaling, DISPLAYCONFIG_SCALING_IDENTITY);
    assert_eq!(
        (t.refreshRate.Numerator, t.refreshRate.Denominator),
        (60, 1)
    );
    // SAFETY: build initializes the full legacy target mode index on every path.
    assert_eq!(unsafe { t.Anonymous.modeInfoIdx }, u32::MAX);
}

#[test]
fn unknown_preferences_use_capture_then_defaults_even_when_active() {
    let (p, m) = fixture();
    let baseline = read(&p, &m).unwrap();
    let (mut saved, mut modes) = fixture();
    saved[0].targetInfo.rotation = DISPLAYCONFIG_ROTATION_ROTATE180;
    saved[0].targetInfo.scaling = DISPLAYCONFIG_SCALING_CENTERED;
    modes[0].Anonymous.sourceMode.pixelFormat = DISPLAYCONFIG_PIXELFORMAT_24BPP;
    let old = desired(&read(&saved, &modes).unwrap()).remove(0).state;
    assert!(old.timing.is_some());
    let mut wanted = desired(&baseline);
    wanted[0].state.preferences = None;
    for (timing, expected) in [
        (old.timing, old.preferences),
        (None, Some(Preferences::default())),
    ] {
        wanted[0].state.timing = timing;
        let plan = Plan::new(wanted.clone(), &baseline).unwrap();
        let (paths, modes, _) = prepare(&p, &m, &plan, &baseline).unwrap();
        assert_eq!(
            desired(&read(&paths, &modes).unwrap())[0].state.preferences,
            expected
        );
    }
}

#[test]
fn custom_scaling_survives_topology_and_capture() {
    let (mut paths, mut modes) = fixture();
    paths[0].targetInfo.scaling = DISPLAYCONFIG_SCALING_CUSTOM;
    let live = read(&paths, &modes).unwrap();
    let wanted = desired(&live);
    let state = &wanted[0].state;
    assert!(state.reports_custom());
    let profile = state.profile_timing().unwrap();
    let timing = profile.as_str();
    assert!(timing.starts_with("v2:custom:356400000,1920,1080,1,128,"));
    let legacy = state.timing.as_ref().unwrap();
    assert!(legacy.as_str().starts_with("v1:"));
    assert_eq!(
        timing::decode(legacy, state.mode)
            .unwrap()
            .preferences
            .scaling,
        Scaling::Preferred
    );
    for bad in [
        timing.replace(",128,", ",1,"),
        legacy.as_str().replace(",128,", ",5,"),
    ] {
        assert!(timing::decode(&Timing::try_from(bad).unwrap(), state.mode).is_err());
    }
    assert_eq!(
        wanted[1].state.timing.as_ref().unwrap().as_str(),
        "v1:210375000,1920,1080,1,1,4,95625,1,85,1,1920,1080,2200,1125,0,1"
    );
    change_signal(&mut modes, |v| v.pixelRate = 0);
    let without_signal = read(&paths, &modes).unwrap();
    assert_eq!(
        desired(&without_signal)[0].state.preferences,
        state.preferences
    );
    assert!(desired(&without_signal)[0].state.timing.is_none());
}

#[test]
fn custom_scaling_uses_preferred_for_every_submission() {
    let (mut paths, modes) = fixture();
    paths[0].targetInfo.scaling = DISPLAYCONFIG_SCALING_CUSTOM;
    let live = read(&paths, &modes).unwrap();
    let snapshot = Snapshot::capture(&live).unwrap();
    for off in [false, true] {
        if off {
            paths[0].flags = 0;
        }
        let current = read(&paths, &modes).unwrap();
        let restore = snapshot.resolve(&current).unwrap();
        assert_eq!(
            build(&paths, &modes, &restore).unwrap().0[0]
                .targetInfo
                .scaling,
            DISPLAYCONFIG_SCALING_PREFERRED
        );
        let mut profile = desired(&live);
        profile[0].state.timing = profile[0].state.profile_timing();
        profile[0].state.preferences = None;
        let plan = Plan::new(profile, &current).unwrap();
        assert_eq!(
            build(&paths, &modes, &plan).unwrap().0[0]
                .targetInfo
                .scaling,
            DISPLAYCONFIG_SCALING_PREFERRED
        );
    }
}

#[test]
fn snapshot_hints_cannot_change_windows_submission() {
    use std::fs;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../../target/issue-17-windows-{}",
        std::process::id()
    ));
    fs::create_dir(&root).unwrap();
    let file = root.join("known-good.json");
    let store = FileStorage::new(root.clone());
    let (mut paths, modes) = fixture();
    let before = read(&paths, &modes).unwrap();
    paths[0].flags = 0;
    let live = read(&paths, &modes).unwrap();
    for scaling in [Scaling::Identity, Scaling::Preferred] {
        for with_timing in [true, false] {
            let mut source = before.clone();
            let active = source.outputs[0].active.as_mut().unwrap();
            active.preferences.as_mut().unwrap().scaling = scaling;
            if !with_timing {
                active.timing = None;
            }
            let original = Snapshot::capture(&source).unwrap();
            store.write_known_good(&original).unwrap();
            let text = fs::read_to_string(&file).unwrap();
            let submit = |snapshot: &Snapshot| {
                let plan = snapshot.resolve(&live).unwrap();
                let (out, modes, flags) = build(&paths, &modes, &plan)?;
                Ok::<_, BackendErrorKind>((out[0].targetInfo.scaling, modes.len(), flags))
            };
            let baseline = submit(&original).unwrap();
            for hint in [
                r#""custom_timing":true"#,
                r#""custom_scaling":true"#,
                r#""custom_scaling":"bad""#,
            ] {
                let changed = text.replacen(r#""Active":{"#, &format!(r#""Active":{{{hint},"#), 1);
                assert_ne!(changed, text);
                fs::write(&file, changed).unwrap();
                let snapshot = store.known_good().unwrap().unwrap();
                let plan = snapshot.resolve(&live).unwrap();
                assert_eq!(
                    plan.outputs()[0].state.timing,
                    source.outputs[0].active.as_ref().unwrap().timing
                );
                assert_eq!(submit(&snapshot), Ok(baseline), "{hint}");
            }
        }
    }
    fs::remove_dir_all(root).unwrap();
}
