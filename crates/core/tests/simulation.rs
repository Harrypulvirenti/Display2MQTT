#![cfg(feature = "sim")]
mod common;
use common::*;
use display2mqtt_core::{sim::*, *};

#[test]
fn failures_at_each_call() {
    let t = extended();
    let p = destination(&config(), &t);
    let b = SimBackend::new(t.clone());
    for operation in [
        Operation::Topology,
        Operation::Modes,
        Operation::Validate,
        Operation::Apply,
        Operation::ExtendAll,
        Operation::Session,
    ] {
        let e = BackendError {
            operation,
            kind: BackendErrorKind::AccessDenied,
            code: Some(5),
        };
        b.push(SimStep::Fail(e.clone()));
        let actual = match operation {
            Operation::Topology => b.topology().unwrap_err(),
            Operation::Modes => b.modes(&t.outputs[0].key).unwrap_err(),
            Operation::Validate => b.validate(&p).unwrap_err(),
            Operation::Apply => b.apply(&p, Persistence::Temporary).unwrap_err(),
            Operation::ExtendAll => b.extend_all().unwrap_err(),
            Operation::Session => b.session().unwrap_err(),
        };
        assert_eq!(actual, e);
        assert!(!actual.to_string().contains("mock-shared"));
    }
    assert_eq!(b.calls().len(), 6);
    assert_eq!(b.topology().unwrap(), t);
}
#[test]
fn driver_changes() {
    let t = extended();
    let p = destination(&config(), &t);
    let b = SimBackend::new(t.clone());
    b.push(SimStep::Partial(t.clone()));
    b.apply(&p, Persistence::Temporary).unwrap();
    assert!(compare(&p, &b.topology().unwrap()).is_err());
    b.push(SimStep::Adjust(
        t.outputs[0].key,
        t.outputs[1].active.as_ref().unwrap().mode,
    ));
    b.apply(&p, Persistence::Save).unwrap();
    assert!(matches!(
        compare(&p, &b.topology().unwrap()).unwrap_err()[..],
        [Mismatch::Refresh(_)]
    ));
    b.apply(&p, Persistence::Save).unwrap();
    assert!(compare(&p, &b.topology().unwrap()).is_ok());
    b.extend_all().unwrap();
    assert_eq!(b.topology().unwrap().active().count(), 2);
}
#[test]
fn disappearing_and_rotating_keys() {
    let t = extended();
    let p = destination(&config(), &t);
    let b = SimBackend::new(t.clone());
    b.validate(&p).unwrap();
    b.push(SimStep::Disappear(t.outputs[0].key));
    assert_eq!(
        b.apply(&p, Persistence::Temporary).unwrap_err().kind,
        BackendErrorKind::TopologyChanged
    );
    assert_eq!(b.topology().unwrap().outputs.len(), 1);
    b.push(SimStep::Topology(t.clone()));
    assert_eq!(b.topology().unwrap(), t);
    b.push(SimStep::Rekey);
    let fresh = b.topology().unwrap();
    assert_ne!(fresh.outputs[0].key, t.outputs[0].key);
    assert!(b.validate(&p).is_err());
}
#[test]
fn kept_layout_is_idempotent() {
    let mut c = config();
    let profile = &mut c.profiles["gaming"];
    profile.off.clear();
    profile.other_displays = OtherDisplays::Keep;
    profile.on[0].position = Some(Position { x: -100, y: 0 });
    let mut t = extended();
    t.outputs[0].active.as_mut().unwrap().mode.refresh = "120".parse().unwrap();
    let p = destination(&c, &t);
    let b = SimBackend::new(t);
    b.apply(&p, Persistence::Temporary).unwrap();
    let observed = b.topology().unwrap();
    assert_eq!(
        observed.outputs[1].active.as_ref().unwrap().position.x,
        3440
    );
    assert!(compare(&p, &observed).is_ok());
    assert_eq!(plan(&c, &gaming(), &observed), Ok(PlanDecision::NoChange));
}

#[test]
fn apply_refuses_hotplug_after_validation() {
    let mut start = extended();
    start.outputs.pop();
    start.outputs[0].active.as_mut().unwrap().mode.refresh = "120".parse().unwrap();
    let p = destination(&config(), &start);
    let b = SimBackend::new(start);
    b.validate(&p).unwrap();
    b.push(SimStep::Topology(extended()));
    let live = b.topology().unwrap();
    assert_eq!(
        b.apply(&p, Persistence::Temporary).unwrap_err().kind,
        BackendErrorKind::TopologyChanged
    );
    assert_eq!(b.topology().unwrap(), live);
}
#[test]
fn scripted_modes_refuse_stale_key() {
    let t = extended();
    let key = t.outputs[0].key;
    let b = SimBackend::new(t);
    b.push(SimStep::Rekey);
    let fresh = b.topology().unwrap();
    b.push(SimStep::Modes(None));
    assert_eq!(
        b.modes(&key).unwrap_err().kind,
        BackendErrorKind::TopologyChanged
    );
    b.push(SimStep::Modes(None));
    assert_eq!(b.modes(&fresh.outputs[0].key).unwrap(), None);
}

#[test]
fn simulator_remembers_rotation_across_deactivation_and_rekey() {
    let mut t = extended();
    let prefs = Preferences {
        rotation: Rotation::Clockwise180,
        scaling: Scaling::AspectRatio,
        pixel_format: PixelFormat::Rgb24,
    };
    t.outputs[1].active.as_mut().unwrap().preferences = Some(prefs);
    let b = SimBackend::new(t.clone());
    b.apply(&destination(&config(), &t), Persistence::Temporary)
        .unwrap();
    b.push(SimStep::Rekey);
    let off = b.topology().unwrap();
    let PlanDecision::Apply(p) = plan(&config(), &ProfileName::new("kvm").unwrap(), &off).unwrap()
    else {
        panic!()
    };
    b.apply(&p, Persistence::Temporary).unwrap();
    assert_eq!(
        b.topology().unwrap().outputs[1]
            .active
            .as_ref()
            .unwrap()
            .preferences,
        Some(prefs)
    );
}
