mod common;
use common::*;
use display2mqtt_core::*;

#[test]
fn same_serial_distinct_outputs() {
    let t = extended();
    // One monitor on two cables. Only output properties enter the model.
    assert_ne!(
        t.outputs[0].identity.device_path,
        t.outputs[1].identity.device_path
    );
    let c = config();
    let r = resolve(&c, &t).unwrap();
    assert_ne!(r["direct_dp"], r["kvm_hdmi"]);
}
#[test]
fn missing_on_and_absent_off() {
    let mut t = extended();
    t.outputs.pop();
    assert_eq!(plan(&config(), &gaming(), &t), Ok(PlanDecision::NoChange));
    assert!(matches!(
        plan(&config(), &ProfileName::new("kvm").unwrap(), &t),
        Err(PlanError::Missing(_))
    ));
}
#[test]
fn ambiguous() {
    let mut t = extended();
    t.outputs[1].identity = t.outputs[0].identity.clone();
    t.outputs[1].identity.connector_instance = Some(7);
    assert!(
        matches!(resolve(&config(),&t),Err(PlanError::Ambiguous{candidates,field:"connector_instance",..}) if candidates.len()==2)
    );
}
#[test]
fn double_match() {
    let mut c = config();
    c.displays["kvm_hdmi"] = c.displays["direct_dp"].clone();
    assert!(matches!(
        resolve(&c, &extended()),
        Err(PlanError::DoubleMatch(..))
    ));
}
#[test]
fn profile_matrix() {
    for start in [None, Some(0), Some(1)] {
        for (wanted, name) in ["gaming", "kvm"].into_iter().enumerate() {
            let mut t = extended();
            if let Some(i) = start {
                t.outputs[1 - i].active = None;
                let a = t.outputs[i].active.as_mut().unwrap();
                a.position = Position::default();
                a.primary = true;
            }
            let c = config();
            let name = ProfileName::new(name).unwrap();
            for generation in 1..=2 {
                for (j, o) in t.outputs.iter_mut().enumerate() {
                    o.key = OutputKey::new(generation, 10 * generation as u32 + j as u32);
                }
                match plan(&c, &name, &t).unwrap() {
                    PlanDecision::NoChange => {
                        assert_eq!(start, Some(wanted));
                        assert_eq!(active_profile(&c, &t, None), Some(name.clone()));
                    }
                    PlanDecision::Apply(p) => {
                        assert_ne!(start, Some(wanted));
                        assert_eq!(p.outputs().len(), 1);
                        let o = &p.outputs()[0];
                        assert_eq!(o.key, t.outputs[wanted].key);
                        assert!(o.state.primary);
                        assert_eq!(o.state.position, Position::default());
                        assert_eq!(
                            o.state.mode,
                            extended().outputs[wanted].active.as_ref().unwrap().mode
                        );
                    }
                }
            }
        }
    }
}
fn extra() -> Topology {
    let mut t = extended();
    let mut o = t.outputs[1].clone();
    o.key = OutputKey::new(2, 1);
    o.identity.device_path = Some("fixture-extra".into());
    o.identity.hardware_id = Some("XYZ0000".into());
    o.active.as_mut().unwrap().position.x = 6880;
    t.outputs.push(o);
    t
}
#[test]
fn extra_active_refuse() {
    let mut t = extra();
    assert!(matches!(
        plan(&config(), &gaming(), &t),
        Err(PlanError::Unexpected(_))
    ));
    t.outputs[2].active = None;
    assert_eq!(destination(&config(), &t).outputs().len(), 1);
}
#[test]
fn extra_active_off() {
    let mut c = config();
    c.profiles["gaming"].other_displays = OtherDisplays::Off;
    let mut t = extra();
    t.outputs[1].active = None;
    let p = destination(&c, &t);
    assert_eq!(p.outputs().len(), 1);
    assert!(compare(&p, &t).is_err());
}
#[test]
fn extra_active_keep() {
    let mut c = config();
    let profile = &mut c.profiles["gaming"];
    profile.other_displays = OtherDisplays::Keep;
    profile.on[0].position = Some(Position { x: 100, y: -50 });
    let t = extra();
    let p = destination(&c, &t);
    assert_eq!(p.outputs()[0].state.position, Position::default());
    assert_eq!(p.outputs()[1].state.position, Position { x: 6880, y: 0 });
}
#[test]
fn clones_refused() {
    let mut t = extended();
    t.outputs[1].active.as_mut().unwrap().position.x = 0;
    assert!(t.has_clone());
    assert_eq!(Snapshot::capture(&t), Err(PlanError::Clone));
    assert_eq!(plan(&config(), &gaming(), &t), Err(PlanError::Clone));
}
#[test]
fn plan_invariants() {
    let t = extended();
    let p = Snapshot::capture(&t).unwrap().resolve(&t).unwrap();
    let items = p.outputs().to_vec();
    assert!(Plan::new(vec![], &t).is_err());
    for i in 0..5 {
        let mut v = items.clone();
        match i {
            0 => v[0].state.primary = false,
            1 => v[1].state.primary = true,
            2 => v[1].key = v[0].key,
            3 => v[0].state.position.x = 1,
            _ => v[1].state.position.x = 100,
        }
        assert!(Plan::new(v, &t).is_err());
    }
}
#[test]
fn snapshot_rebinds() {
    let mut t = extended();
    let snap = Snapshot::capture(&t).unwrap();
    let old = snap.resolve(&t).unwrap();
    for o in &mut t.outputs {
        o.key = OutputKey::new(3, o.key.backend_parts().1 + 10);
    }
    assert_eq!(compare(&old, &t), Ok(()));
    assert_eq!(snap.resolve(&t).unwrap().outputs()[0].key, t.outputs[0].key);
    t.outputs.pop();
    assert!(snap.resolve(&t).is_err());
}
#[test]
fn timing_and_preferences() {
    let mut c = config();
    let mut t = extended();
    let entry = &mut c.profiles["gaming"].on[0];
    entry.timing = Some((
        entry.mode,
        Timing::try_from("v1:sample".to_owned()).unwrap(),
    ));
    t.outputs[0]
        .active
        .as_mut()
        .unwrap()
        .preferences
        .as_mut()
        .unwrap()
        .rotation = Rotation::Clockwise180;
    let p = destination(&c, &t);
    assert!(p.outputs()[0].state.timing.is_some());
    assert_eq!(
        p.outputs()[0].state.preferences.unwrap().rotation,
        Rotation::Clockwise180
    );
    c.profiles["gaming"].on[0].mode.refresh = "143.999".parse().unwrap();
    t.outputs[0].active = None;
    let p = destination(&c, &t);
    assert!(p.outputs()[0].state.timing.is_none());
    assert_eq!(p.outputs()[0].state.preferences, None);
}
#[test]
fn tie_break() {
    let mut c = config();
    let mut t = extended();
    t.outputs[1].active = None;
    let copy = c.profiles["gaming"].clone();
    let first = ProfileName::new("a").unwrap();
    c.profiles.insert(first.clone(), copy);
    assert_eq!(active_profile(&c, &t, None), Some(first));
    assert_eq!(active_profile(&c, &t, Some(&gaming())), Some(gaming()));
}

#[test]
fn keep_uses_current_primary_candidate_position_by_default() {
    let mut c = config();
    let profile = &mut c.profiles["kvm"];
    profile.off.clear();
    profile.other_displays = OtherDisplays::Keep;
    let t = extended();
    let PlanDecision::Apply(p) = plan(&c, &ProfileName::new("kvm").unwrap(), &t).unwrap() else {
        panic!()
    };
    assert_eq!(p.outputs()[0].state.position, Position::default());
    assert_eq!(p.outputs()[1].state.position.x, -3440);
    assert!(!p.outputs()[1].state.primary);
}
#[test]
fn duplicate_runtime_key_cannot_hide_extra_active_display() {
    let mut t = extended();
    let p = destination(&config(), &t);
    t.outputs[1].key = t.outputs[0].key;
    assert!(compare(&p, &t).is_err());
}
#[test]
fn restore_refuses_replacement_on_indistinguishable_ports() {
    let mut t = extended();
    t.outputs[1].active = None;
    let mut same = t.outputs[0].identity.clone();
    same.device_path = Some("fixture-other".into());
    t.outputs[1].identity = same;
    let snapshot = Snapshot::capture(&t).unwrap();
    t.outputs.remove(0);
    assert!(snapshot.resolve(&t).is_err());
}

#[test]
fn explicit_positions_and_captured_timing() {
    let mut c = config();
    let profile = &mut c.profiles["gaming"];
    profile.off.clear();
    let mut second = profile.on[0].clone();
    second.display = Alias::new("kvm_hdmi").unwrap();
    second.position = Some(Position { x: 3500, y: 100 });
    profile.on[0].primary = false;
    profile.on[0].position = Some(Position { x: 60, y: 200 });
    profile.on.push(second);
    let t = extended();
    let p = destination(&c, &t);
    assert_eq!(p.outputs()[0].state.position, Position { x: -3440, y: 100 });
    assert_eq!(p.outputs()[1].state.position, Position::default());
    let mut observed = t.clone();
    for (o, v) in observed.outputs.iter_mut().zip(p.outputs()) {
        o.active = Some(v.state.clone())
    }
    assert_eq!(compare(&p, &observed), Ok(()));
    let raw = include_str!("../../../config/example.toml").replace(
        "refresh = \"144\"",
        "refresh = \"144\"\ntiming = {resolution='3440x1440',refresh='144',value='v1:demo'}",
    );
    let c = Config::parse(&raw).unwrap();
    let p = destination(&c, &t);
    assert_eq!(
        p.outputs()[0].state.timing.as_ref().unwrap().as_str(),
        "v1:demo"
    );
    assert!(Config::parse(&raw.replace("v1:demo", "v+1:demo")).is_err());
}
#[test]
fn snapshot_refuses_new_ambiguity_and_unidentified_replacements() {
    let mut t = extended();
    let snap = Snapshot::capture(&t).unwrap();
    let mut twin = t.outputs[0].clone();
    twin.active = None;
    twin.key = OutputKey::new(1, 55);
    // Duplicate paths cannot be disambiguated by runtime keys.
    t.outputs.push(twin);
    assert_eq!(snap.resolve(&t), Err(PlanError::SnapshotAmbiguous));
    t.outputs.truncate(1);
    let id = &mut t.outputs[0].identity;
    id.hardware_id = None;
    id.device_path = None;
    id.connector_instance = None;
    id.adapter_path = None;
    assert!(Snapshot::capture(&t).is_err());
}

#[test]
fn snapshot_tracks_inactive_and_rejects_new_active() {
    let mut original = extended();
    original.outputs[1].active = None;
    let saved = Snapshot::capture(&original).unwrap();
    assert_eq!(saved.outputs.len(), 2);
    assert_eq!(saved.resolve(&extended()).unwrap().outputs().len(), 1);
    assert!(matches!(
        saved.resolve(&extra()),
        Err(PlanError::Unexpected(_))
    ));
    let mut now = extra();
    now.outputs[2].active = None;
    assert!(saved.resolve(&now).is_ok());
}
#[test]
fn restore_refuses_unseen_active() {
    let mut original = extended();
    original.outputs.pop();
    let snap = Snapshot::capture(&original).unwrap();
    assert!(matches!(
        snap.resolve(&extended()),
        Err(PlanError::Unexpected(_))
    ));
}
#[test]
fn snapshot_requires_saved_path() {
    let mut t = extended();
    let snap = Snapshot::capture(&t).unwrap();
    t.outputs[0].identity.device_path = Some("replacement".into());
    assert!(snap.resolve(&t).is_err());
    t.outputs[0].identity.device_path = None;
    assert!(snap.resolve(&t).is_err());
    let no_path = Snapshot::capture(&t).unwrap();
    assert!(no_path.resolve(&t).is_ok());
}
#[test]
fn readback_requires_saved_path_but_rules_do_not() {
    let mut t = extended();
    let c = config();
    let p = destination(&c, &t);
    t.outputs[1].active = None;
    t.outputs[0].identity.device_path = Some("replacement".into());
    assert!(compare(&p, &t).is_err());
    assert_eq!(plan(&c, &gaming(), &t), Ok(PlanDecision::NoChange));
}
#[test]
fn identity_has_no_serial_field() {
    assert!(!format!("{:?}", extended().outputs[0].identity).contains("serial"));
}
#[test]
fn keep_off_primary_and_overlap() {
    let mut t = extended();
    t.outputs[0].active = None;
    let mut c = config();
    let profile = &mut c.profiles["gaming"];
    profile.off.clear();
    profile.other_displays = OtherDisplays::Keep;
    profile.on[0].position = Some(Position { x: -200, y: 0 });
    let p = destination(&c, &t);
    assert_eq!(p.outputs()[1].state.position.x, 3440);
    t.outputs[1].active.as_mut().unwrap().position.x = 0;
    let message = plan(&c, &gaming(), &t).unwrap_err().to_string();
    assert!(message.contains("name") && message.contains("'on'"));
}

#[test]
fn live_plan_checks_all_connected_and_wanted_keys() {
    let mut t = extended();
    t.outputs[1].active = None;
    t.outputs[0].active.as_mut().unwrap().mode.refresh = "120".parse().unwrap();
    let p = destination(&config(), &t);
    assert_eq!(p.check_current(&extended()), Ok(()));
    let mut now = extra();
    assert_eq!(
        p.check_current(&now),
        Err(BackendErrorKind::TopologyChanged)
    );
    now.outputs[2].active = None;
    assert_eq!(p.check_current(&now), Ok(()));
    now.outputs[0].key = OutputKey::new(8, 9);
    assert_eq!(
        p.check_current(&now),
        Err(BackendErrorKind::TopologyChanged)
    );
    now.outputs.remove(0);
    assert_eq!(
        p.check_current(&now),
        Err(BackendErrorKind::TopologyChanged)
    );
}

#[test]
fn restore_keeps_snapshot_scope_until_apply() {
    let saved = Snapshot::capture(&extended()).unwrap();
    let mut live = extra();
    let active = live.outputs[2].active.take();
    let restore = saved.resolve(&live).unwrap();
    assert_eq!(restore.check_current(&live), Ok(()));
    live.outputs[2].active = active;
    assert_eq!(
        restore.check_current(&live),
        Err(BackendErrorKind::TopologyChanged)
    );
}

fn unidentified_secondary() -> Topology {
    let mut t = extended();
    let id = &mut t.outputs[1].identity;
    id.hardware_id = None;
    id.connector_instance = None;
    id.device_path = None;
    t
}

#[test]
fn unidentified_connected_output_cannot_be_authorized_by_absent_fields() {
    let mut t = unidentified_secondary();
    let active = t.outputs[1].active.take();
    t.outputs[0].active.as_mut().unwrap().mode.refresh = "120".parse().unwrap();
    let p = destination(&config(), &t);
    t.outputs[1].active = active;
    assert_eq!(p.check_current(&t), Err(BackendErrorKind::TopologyChanged));
    assert_eq!(Snapshot::capture(&t), Err(PlanError::SnapshotUnidentified));
}

#[test]
fn unidentified_inactive_target_cannot_rebind_even_to_itself() {
    let mut t = unidentified_secondary();
    t.outputs[1].active = None;
    let mut c = config();
    c.displays["kvm_hdmi"].hardware_id = None;
    assert!(plan(&c, &ProfileName::new("kvm").unwrap(), &t).is_err());
}

#[test]
fn activation_can_fill_identity_only_on_same_key_readback() {
    let mut t = extended();
    t.outputs[0].active = None;
    let id = &mut t.outputs[0].identity;
    id.device_path = None;
    id.connector_instance = None;
    id.friendly_name = None;
    id.adapter_path = None;
    let p = destination(&config(), &t);
    let mut observed = extended();
    observed.outputs[1].active = None;
    assert_eq!(compare(&p, &observed), Ok(()));
    assert_eq!(
        p.check_current(&observed),
        Err(BackendErrorKind::TopologyChanged)
    );
    observed.outputs[0].key = OutputKey::new(5, 6);
    assert!(compare(&p, &observed).is_err());
}

#[test]
fn same_key_readback_rejects_contradictions_even_with_matching_path() {
    let p = destination(&config(), &extended());
    let mut observed = extended();
    observed.outputs[1].active = None;
    let original = observed.outputs[0].identity.clone();
    for field in 0..6 {
        let mut id = original.clone();
        match field {
            0 => id.hardware_id = Some("different".into()),
            1 => id.connector_instance = Some(42),
            2 => id.technology = Technology::Hdmi,
            3 => id.adapter_path = Some("different".into()),
            4 => id.device_path = None,
            _ => id.device_path = Some("different".into()),
        }
        observed.outputs[0].identity = id;
        assert!(compare(&p, &observed).is_err(), "field {field}");
    }
}

#[test]
fn readback_accepts_new_friendly_name_on_same_key_and_path() {
    let mut observed = extended();
    let p = destination(&config(), &observed);
    observed.outputs[1].active = None;
    observed.outputs[0].identity.friendly_name = Some("Updated display label".into());
    assert_eq!(compare(&p, &observed), Ok(()));
}

#[test]
fn readback_follows_device_path_when_dp_and_hdmi_swap_keys() {
    let mut observed = extended();
    let p = destination(&config(), &observed);
    observed.outputs[1].active = None;
    let [dp, hdmi] = observed.outputs.as_mut_slice() else {
        panic!("expected two outputs")
    };
    std::mem::swap(&mut dp.key, &mut hdmi.key);
    assert_eq!(compare(&p, &observed), Ok(()));
}

#[test]
fn readback_rejects_changed_hardware_on_same_path_with_new_key() {
    let mut observed = extended();
    let p = destination(&config(), &observed);
    observed.outputs[1].active = None;
    observed.outputs[0].key = OutputKey::new(9, 42);
    observed.outputs[0].identity.hardware_id = Some("XYZ1234".into());
    assert!(compare(&p, &observed).is_err());
}

#[test]
fn pathless_readback_falls_back_to_saved_identity_when_key_is_reused() {
    let mut observed = extended();
    observed.outputs[0].identity.device_path = None;
    let p = destination(&config(), &observed);
    observed.outputs[1].active = None;
    let old_key = observed.outputs[0].key;
    observed.outputs[0].key = OutputKey::new(9, 42);
    observed.outputs[1].key = old_key;
    assert_eq!(compare(&p, &observed), Ok(()));
}

#[test]
fn known_rotation_is_checked_but_driver_scaling_and_format_are_not() {
    let mut t = extended();
    let plan = Snapshot::capture(&t).unwrap().resolve(&t).unwrap();
    let a = t.outputs[0].active.as_mut().unwrap();
    a.preferences.as_mut().unwrap().scaling = Scaling::Centered;
    a.preferences.as_mut().unwrap().pixel_format = PixelFormat::Rgb24;
    assert_eq!(compare(&plan, &t), Ok(()));
    t.outputs[0]
        .active
        .as_mut()
        .unwrap()
        .preferences
        .as_mut()
        .unwrap()
        .rotation = Rotation::Clockwise180;
    assert_eq!(
        compare(&plan, &t),
        Err(vec![Mismatch::Rotation(t.outputs[0].key)])
    );
}
#[test]
fn unknown_preferences_allow_captured_rotation() {
    let mut source = extended();
    source.outputs[0].active = None;
    let p = destination(&config(), &source);
    let mut actual = extended();
    actual.outputs[1].active = None;
    actual.outputs[0]
        .active
        .as_mut()
        .unwrap()
        .preferences
        .as_mut()
        .unwrap()
        .rotation = Rotation::Clockwise180;
    assert_eq!(p.outputs()[0].state.preferences, None);
    assert_eq!(compare(&p, &actual), Ok(()));
}
#[test]
fn observed_snapshots_require_preferences() {
    let mut t = extended();
    t.outputs[0].active.as_mut().unwrap().preferences = None;
    assert!(Snapshot::capture(&t).is_err());
}
