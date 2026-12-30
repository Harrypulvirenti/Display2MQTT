//! Exercise the real transition engine and WindowsBackend with in-memory services.
use super::{DESKTOP, Desktop};
use crate::{WindowsBackend, tests::fixture};
use display2mqtt_core::*;
use std::{
    cell::{Cell, RefCell},
    time::Duration,
};
use windows_sys::Win32::Devices::Display::*;

#[derive(Default)]
struct Services {
    journal: RefCell<Option<Journal>>,
    good: RefCell<Option<Snapshot>>,
    time: Cell<Duration>,
}
impl Storage for Services {
    fn journal(&self) -> Result<Option<Journal>, StorageError> {
        Ok(self.journal.borrow().clone())
    }
    fn remove_journal(&self) -> Result<(), StorageError> {
        self.journal.take();
        Ok(())
    }
    fn write_journal(&self, j: &Journal) -> Result<(), StorageError> {
        self.journal.replace(Some(j.clone()));
        Ok(())
    }
    fn known_good(&self) -> Result<Option<Snapshot>, StorageError> {
        Ok(self.good.borrow().clone())
    }
    fn write_known_good(&self, s: &Snapshot) -> Result<(), StorageError> {
        self.good.replace(Some(s.clone()));
        Ok(())
    }
}
impl TransitionLock for Services {
    type Guard<'a> = ();
    fn acquire(&self) -> Result<(), TransitionError> {
        Ok(())
    }
}
impl Clock for Services {
    fn now(&self) -> Duration {
        self.time.get()
    }
    fn sleep(&self, d: Duration) {
        self.time.update(|t| t + d)
    }
}
impl Watchdog for Services {
    fn start_ready(&self, _: TransitionId) -> bool {
        unreachable!()
    }
    fn ensure_idle(&self) -> Result<(), TransitionError> {
        Ok(())
    }
    fn retire(&self) {}
}

#[test]
fn engine_round_trip_saves_rotated_activation_and_rolls_back() {
    let (mut paths, modes) = fixture();
    paths[0].targetInfo.outputTechnology = DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL;
    paths[1].targetInfo.outputTechnology = DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI;
    paths[1].targetInfo.rotation = DISPLAYCONFIG_ROTATION_ROTATE180;
    DESKTOP.set(Some(Desktop {
        paths,
        modes,
        calls: vec![],
        fail_after_apply: false,
    }));
    let services = Services::default();
    let backend = WindowsBackend;
    let engine = TransitionEngine {
        backend: &backend,
        storage: &services,
        watchdog: &services,
        clock: &services,
        lock: &services,
    };
    let extended = backend.topology().unwrap();
    let mut config = Config::parse(
        r#"
        [displays.dp]
        technology = "displayport"
        [displays.hdmi]
        technology = "hdmi"

        [profiles.dp]
        off = ["hdmi"]
        on = [{ display = "dp", primary = true, resolution = "1920x1080", refresh = "144" }]
        [profiles.hdmi]
        off = ["dp"]
        on = [{ display = "hdmi", primary = true, resolution = "1920x1080", refresh = "85" }]
        [profiles.both]
        on = [
            { display = "dp", primary = true, resolution = "1920x1080", refresh = "144" },
            { display = "hdmi", primary = false, resolution = "1920x1080", refresh = "85" }
        ]
        "#,
    )
    .unwrap();
    for profile in config.profiles.values_mut() {
        for o in &mut profile.on {
            let (_, state) = extended.active().find(|(_, a)| a.mode == o.mode).unwrap();
            o.timing = Some((state.mode, state.timing.clone().unwrap()));
        }
    }
    let apply = |name: &str| {
        engine.apply(
            &config,
            &ProfileName::new(name).unwrap(),
            ApplyMode::Permanent,
        )
    };
    let saved = |name: &str| {
        let result = apply(name);
        assert!(
            matches!(
                result,
                Outcome::Applied {
                    persisted: true,
                    storage_error: None,
                    ..
                }
            ),
            "{result:?}"
        );
        let actual = backend.topology().unwrap();
        assert_eq!(
            services.known_good().unwrap(),
            Some(Snapshot::capture(&actual).unwrap())
        );
        actual
    };
    let dp = saved("dp");
    assert_eq!(dp.active().count(), 1);
    assert_eq!(
        dp.active().next().unwrap().0.identity.technology,
        Technology::DisplayPort
    );
    let hdmi = saved("hdmi");
    assert_eq!(hdmi.active().count(), 1);
    let (o, a) = hdmi.active().next().unwrap();
    assert_eq!(o.identity.technology, Technology::Hdmi);
    assert_eq!(a.preferences.unwrap().rotation, Rotation::Clockwise180);
    DESKTOP.with_borrow_mut(|d| d.as_mut().unwrap().fail_after_apply = true);
    let failed = apply("dp");
    assert!(
        matches!(
            failed,
            Outcome::RolledBack {
                cause: TransitionError::Backend(BackendError {
                    operation: Operation::Apply,
                    code: Some(31),
                    ..
                }),
                ..
            }
        ),
        "{failed:?}"
    );
    assert_eq!(backend.topology().unwrap(), hdmi);
    assert_eq!(saved("both"), extended);
    let calls = DESKTOP.take().unwrap().calls;
    let validate = crate::flags(None, 0);
    let temporary = crate::flags(Some(Persistence::Temporary), 0);
    let save = crate::flags(Some(Persistence::Save), 0);
    assert_eq!(calls.len(), 16);
    for transition in calls.as_chunks::<4>().0 {
        assert_eq!(
            transition.iter().map(|c| c.0).collect::<Vec<_>>(),
            [validate, temporary, validate, save]
        );
        assert_eq!(transition[0].1, transition[1].1);
        assert_eq!(transition[2].1, transition[3].1);
    }
    // Every successful switch saves the preferences it applied. The failed
    // switch saves the last verified HDMI layout during rollback instead.
    for start in [0, 4, 12] {
        assert_eq!(calls[start + 1].1, calls[start + 3].1);
    }
    assert_eq!(calls[7].1, calls[11].1);
}

#[test]
fn dead_child_at_submission_skips_native_call() {
    let (mut paths, modes) = fixture();
    paths[0].targetInfo.outputTechnology = DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL;
    paths[1].targetInfo.outputTechnology = DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI;
    DESKTOP.set(Some(Desktop {
        paths,
        modes,
        calls: vec![],
        fail_after_apply: false,
    }));
    let t = WindowsBackend.topology().unwrap();
    let plan = Snapshot::capture(&t).unwrap().resolve(&t).unwrap();
    let checked = Cell::new(false);
    let result = WindowsBackend.checked_submit(&plan, Some(Persistence::Temporary), || {
        checked.set(true);
        false
    });
    assert!(checked.get());
    assert!(result.is_err());
    assert!(DESKTOP.take().unwrap().calls.is_empty());
}
