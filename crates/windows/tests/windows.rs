#![cfg(windows)]
use display2mqtt_core::*;
use display2mqtt_windows::WindowsBackend;
use std::collections::HashSet;

#[test]
fn session_and_enumeration() {
    let backend = WindowsBackend;
    let session = backend.session().unwrap();
    let t = match backend.topology() {
        Ok(t) => t,
        Err(e)
            if matches!(
                e.kind,
                BackendErrorKind::AccessDenied | BackendErrorKind::Unsupported
            ) =>
        {
            assert!(e.code.is_some());
            return;
        }
        Err(e) => panic!("{e}"),
    };
    let mut seen = HashSet::new();
    for o in &t.outputs {
        assert!(seen.insert(o.key));
        if session.can_change() {
            let modes = backend.modes(&o.key).unwrap();
            if let Some(a) = &o.active {
                if let Some(list) = modes {
                    assert!(list.contains(&a.mode))
                }
            } else {
                assert!(modes.is_none())
            }
        }
    }
}

#[test]
fn validate_unchanged_console() {
    let backend = WindowsBackend;
    if !backend.session().unwrap().can_change() {
        return;
    }
    let t = match backend.topology() {
        Ok(t) => t,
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
    if t.has_clone() || t.active().next().is_none() {
        return;
    }
    let wanted = t
        .active()
        .map(|(o, a)| PlannedOutput {
            key: o.key,
            identity: o.identity.clone(),
            state: a.clone(),
        })
        .collect();
    let plan = Plan::new(wanted, &t).unwrap();
    if let Err(e) = backend.validate(&plan) {
        assert!(
            e.kind == BackendErrorKind::AccessDenied && e.code == Some(5),
            "{e}"
        );
    }
}
