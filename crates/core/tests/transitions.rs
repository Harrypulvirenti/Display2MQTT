#![cfg(feature = "sim")]
mod common;
use common::*;
use display2mqtt_core::{sim::*, *};
use std::{
    cell::{Cell, RefCell},
    time::Duration,
};

const SECOND: Duration = Duration::from_secs(1);

#[derive(Default, Clone)]
struct Disk {
    journal: Option<Journal>,
    good: Option<Snapshot>,
}
struct Rig {
    directory: Option<&'static str>,
    sim: SimBackend,
    disk: RefCell<Disk>,
    time: Cell<Duration>,
    ready: Cell<bool>,
    alive: Cell<bool>,
    busy: Cell<bool>,
    lock: RefCell<()>,
    fail_at: Cell<usize>,
    reads: Cell<usize>,
    blink: Cell<Option<(usize, Duration)>>,
    absent_until: Cell<Duration>,
    read_fault: Cell<Option<(usize, bool)>>,
    fail_from: Cell<Option<usize>>,
    cannot_remove: Cell<bool>,
    retired: Cell<bool>,
    fail_good: Cell<bool>,
    journal_error_after: Cell<Option<usize>>,
    read_error: Cell<Option<StorageError>>,
    writes: Cell<usize>,
    identity_writes: RefCell<Option<Vec<Journal>>>,
    trace: RefCell<Option<Vec<(Topology, Disk)>>>,
}
impl Rig {
    fn new() -> Self {
        Self {
            directory: None,
            sim: SimBackend::new(extended()),
            disk: Default::default(),
            time: Default::default(),
            ready: Cell::new(true),
            alive: Default::default(),
            busy: Default::default(),
            lock: Default::default(),
            fail_at: Default::default(),
            reads: Default::default(),
            blink: Default::default(),
            absent_until: Default::default(),
            read_fault: Default::default(),
            fail_from: Default::default(),
            cannot_remove: Default::default(),
            retired: Default::default(),
            fail_good: Default::default(),
            journal_error_after: Default::default(),
            read_error: Default::default(),
            writes: Default::default(),
            identity_writes: Default::default(),
            trace: Default::default(),
        }
    }
    fn engine(&self) -> TransitionEngine<'_, Self> {
        TransitionEngine {
            backend: self,
            lock: self,
            storage: self,
            clock: self,
            watchdog: self,
        }
    }
    fn switch(&self) -> Outcome {
        self.engine()
            .apply(&config(), &gaming(), ApplyMode::Permanent)
    }
    fn journal_entry(&self) -> Journal {
        self.disk.borrow().journal.clone().unwrap()
    }
    fn applies(&self) -> Vec<Persistence> {
        self.sim
            .calls()
            .into_iter()
            .filter_map(|c| match c {
                SimCall::Apply(_, p) => Some(p),
                _ => None,
            })
            .collect()
    }
    fn record<T>(&self, result: T) -> T {
        if let Some(trace) = self.trace.borrow_mut().as_mut() {
            trace.push((self.sim.current_topology(), self.disk.borrow().clone()));
        }
        result
    }
    fn try_write(&self) -> Result<(), StorageError> {
        self.writes.update(|n| n + 1);
        if self.fail_at.get() == self.writes.get()
            || self
                .fail_from
                .get()
                .is_some_and(|at| self.writes.get() >= at)
        {
            return self.record(Err(StorageError::Io(std::io::ErrorKind::StorageFull)));
        }
        Ok(())
    }
    fn guard(&self, id: TransitionId) -> GuardState {
        GuardState::new(id, self.journal_entry()).unwrap()
    }
    fn step(&self, id: TransitionId, input: GuardInput) -> GuardDecision {
        self.engine().guard_step(&mut self.guard(id), input)
    }
    fn pending(&self, mode: ApplyMode) -> TransitionId {
        let Outcome::Applied {
            pending: Some(id),
            persisted: false,
            ..
        } = self.engine().apply(&config(), &gaming(), mode)
        else {
            panic!("expected pending")
        };
        id
    }
}
impl DisplayBackend for Rig {
    fn topology(&self) -> Result<Topology, BackendError> {
        self.reads.update(|n| n + 1);
        if let Some((at, duration)) = self.blink.get()
            && self.reads.get() == at
        {
            self.absent_until.set(self.time.get() + duration);
        }
        if self.time.get() < self.absent_until.get() {
            return self.record(Ok(disconnected()));
        }
        if let Some((at, permanent)) = self.read_fault.get()
            && (self.reads.get() == at || permanent && self.reads.get() > at)
        {
            return self.record(Err(BackendError {
                operation: Operation::Topology,
                kind: BackendErrorKind::Failure,
                code: None,
            }));
        }
        self.record(self.sim.topology())
    }
    fn validate(&self, p: &Plan) -> Result<(), BackendError> {
        self.record(self.sim.validate(p))
    }
    fn modes(&self, k: &OutputKey) -> Result<Option<Vec<DisplayMode>>, BackendError> {
        self.record(self.sim.modes(k))
    }
    fn apply(&self, p: &Plan, v: Persistence) -> Result<(), BackendError> {
        self.record(self.sim.apply(p, v))
    }
    fn extend_all(&self) -> Result<(), BackendError> {
        self.record(self.sim.extend_all())
    }
    fn session(&self) -> Result<SessionState, BackendError> {
        self.record(self.sim.session())
    }
}
impl Storage for Rig {
    fn journal_directory(&self) -> Option<&std::path::Path> {
        self.directory.map(std::path::Path::new)
    }
    fn remove_journal(&self) -> Result<(), StorageError> {
        if self.cannot_remove.get() {
            return self.record(Err(StorageError::Io(std::io::ErrorKind::PermissionDenied)));
        }
        self.disk.borrow_mut().journal = None;
        self.record(Ok(()))
    }
    fn journal(&self) -> Result<Option<Journal>, StorageError> {
        if let Some(e) = self.read_error.get() {
            return Err(e);
        }
        if let Some(n) = self.journal_error_after.get() {
            if n == 0 {
                return Err(StorageError::Io(std::io::ErrorKind::PermissionDenied));
            }
            self.journal_error_after.set(Some(n - 1));
        }
        self.record(Ok(self.disk.borrow().journal.clone()))
    }
    fn known_good(&self) -> Result<Option<Snapshot>, StorageError> {
        self.record(Ok(self.disk.borrow().good.clone()))
    }
    fn write_journal(&self, j: &Journal) -> Result<(), StorageError> {
        if matches!(j.state, JournalState::Pending { .. }) && self.trace.borrow().is_some() {
            assert!(self.lock.try_borrow_mut().is_err());
        }
        self.try_write()?;
        if let Some(entries) = self.identity_writes.borrow_mut().as_mut() {
            entries.push(j.clone());
        }
        self.disk.borrow_mut().journal = Some(j.clone());
        self.record(Ok(()))
    }
    fn write_known_good(&self, s: &Snapshot) -> Result<(), StorageError> {
        self.try_write()?;
        if self.fail_good.get() {
            return Err(StorageError::TooLarge);
        }
        self.disk.borrow_mut().good = Some(s.clone());
        self.record(Ok(()))
    }
}
impl Clock for Rig {
    fn now(&self) -> Duration {
        self.record(self.time.get())
    }
    fn sleep(&self, d: Duration) {
        self.time.update(|t| t + d);
        self.record(())
    }
}
impl Watchdog for Rig {
    fn retired(&self) -> bool {
        self.retired.get()
    }
    fn retire(&self) {
        self.retired.set(true);
        self.record(())
    }
    fn ensure_idle(&self) -> Result<(), TransitionError> {
        self.record(if self.alive.get() {
            Err(TransitionError::Busy)
        } else {
            Ok(())
        })
    }
    fn start_ready(&self, _: TransitionId) -> bool {
        self.retired.set(false);
        self.record(self.ready.get())
    }
}
impl TransitionLock for Rig {
    type Guard<'a> = std::cell::RefMut<'a, ()>;
    fn acquire(&self) -> Result<Self::Guard<'_>, TransitionError> {
        self.record(if self.busy.get() {
            Err(TransitionError::Busy)
        } else {
            Ok(self.lock.borrow_mut())
        })
    }
}
fn fail(operation: Operation) -> SimStep {
    SimStep::Fail(BackendError {
        operation,
        kind: BackendErrorKind::Failure,
        code: None,
    })
}
fn wrong() -> SimStep {
    let t = extended();
    SimStep::Adjust(t.outputs[0].key, t.outputs[1].active.as_ref().unwrap().mode)
}
fn previous(r: &Rig) {
    assert_eq!(r.topology().unwrap(), extended());
    assert_eq!(r.journal_entry().state, JournalState::RolledBack)
}
#[test]
fn refused_validation() {
    let r = Rig::new();
    r.sim.push(fail(Operation::Validate));
    assert!(matches!(
        r.switch(),
        Outcome::Failed {
            cause: TransitionError::Backend(_),
            ..
        }
    ));
    assert!(r.applies().is_empty());
    assert_eq!(r.writes.get(), 0)
}
#[test]
fn apply_error() {
    let r = Rig::new();
    r.sim.push(fail(Operation::Apply));
    assert!(matches!(r.switch(), Outcome::RolledBack { .. }));
    previous(&r)
}
#[test]
fn wrong_mode() {
    let r = Rig::new();
    r.sim.push(wrong());
    assert!(matches!(r.switch(), Outcome::RolledBack { .. }));
    assert_eq!(r.now(), 5 * SECOND);
    previous(&r)
}
#[test]
fn partial() {
    let r = Rig::new();
    let mut t = extended();
    t.outputs[0].active = None;
    r.sim.push(SimStep::Partial(t));
    assert!(matches!(r.switch(), Outcome::RolledBack { .. }));
    previous(&r)
}
#[test]
fn target_gone() {
    let r = Rig::new();
    let mut t = extended();
    t.outputs.remove(0);
    r.sim.push(SimStep::Pass(Operation::Topology));
    r.sim.push(SimStep::Topology(t));
    assert!(matches!(r.switch(), Outcome::Failed { .. }));
    assert!(r.applies().is_empty())
}
#[test]
fn verify_panic() {
    let r = Rig::new();
    r.sim.push(SimStep::Pass(Operation::Apply));
    r.sim.push(SimStep::Panic(Operation::Topology));
    assert!(matches!(
        r.switch(),
        Outcome::RolledBack {
            cause: TransitionError::Panicked,
            ..
        }
    ));
    previous(&r)
}
#[test]
fn retry_twice() {
    let r = Rig::new();
    r.sim.push(wrong());
    for _ in 0..2 {
        r.sim.push(fail(Operation::Apply))
    }
    assert!(matches!(r.switch(), Outcome::RolledBack { .. }));
    assert_eq!(r.applies().len(), 4);
    assert!(r.now() <= 15 * SECOND);
    previous(&r)
}
#[test]
fn rollback_failure() {
    let r = Rig::new();
    r.sim.push(wrong());
    for _ in 0..100 {
        r.sim.push(fail(Operation::Apply))
    }
    let Outcome::RecoveryFailed { observed, .. } = r.switch() else {
        panic!()
    };
    assert_eq!(observed.topology.unwrap().active().count(), 2);
    assert!(observed.duration <= 15 * SECOND);
    assert!(r.engine().recover().is_none());
    assert_eq!(
        r.sim
            .calls()
            .iter()
            .filter(|c| **c == SimCall::ExtendAll)
            .count(),
        1
    )
}
#[test]
fn save_error() {
    let r = Rig::new();
    r.sim.push(SimStep::Pass(Operation::Apply));
    r.sim.push(fail(Operation::Apply));
    assert!(matches!(
        r.switch(),
        Outcome::Applied {
            persisted: false,
            ..
        }
    ));
    assert_eq!(r.applies(), [Persistence::Temporary, Persistence::Save]);
    assert!(r.known_good().unwrap().is_some())
}
#[test]
fn wrong_after_save() {
    let r = Rig::new();
    r.sim.push(SimStep::Pass(Operation::Apply));
    r.sim.push(wrong());
    assert!(matches!(r.switch(), Outcome::RolledBack { .. }));
    previous(&r)
}
#[test]
fn unchanged() {
    let r = Rig::new();
    assert!(matches!(
        r.switch(),
        Outcome::Applied {
            persisted: true,
            ..
        }
    ));
    let writes = r.writes.get();
    assert!(matches!(r.switch(), Outcome::NoChange(_)));
    assert_eq!(r.writes.get(), writes);
    assert_eq!(r.applies(), [Persistence::Temporary, Persistence::Save])
}
#[test]
fn pending_owner() {
    let r = Rig::new();
    r.pending(ApplyMode::Confirm(SECOND));
    r.alive.set(true);
    let n = r.writes.get();
    assert!(matches!(
        r.engine().recover(),
        Some(Outcome::Failed {
            cause: TransitionError::Busy,
            ..
        })
    ));
    assert_eq!(r.writes.get(), n);
    r.alive.set(false);
    assert!(matches!(
        r.engine().recover(),
        Some(Outcome::RolledBack { .. })
    ));
    previous(&r)
}
#[test]
fn confirm_or_expire() {
    let r = Rig::new();
    let id = r.pending(ApplyMode::Confirm(SECOND));
    let mut peer = r.guard(id);
    assert!(matches!(
        r.step(id, GuardInput::Keep(r.now())),
        GuardDecision::Done(Outcome::Applied {
            persisted: true,
            ..
        })
    ));
    let calls = r.applies();
    assert!(matches!(
        r.engine().guard_step(&mut peer, GuardInput::Lost),
        GuardDecision::Done(Outcome::Applied { .. })
    ));
    assert_eq!(r.applies(), calls);
    let r = Rig::new();
    let id = r.pending(ApplyMode::Temporary(SECOND));
    let mut guard = r.guard(id);
    assert!(matches!(
        r.engine()
            .guard_step(&mut guard, GuardInput::Watch(r.now())),
        GuardDecision::Wait(_)
    ));
    r.sleep(SECOND);
    assert!(matches!(
        r.engine()
            .guard_step(&mut guard, GuardInput::Watch(r.now())),
        GuardDecision::Wait(_)
    ));
    r.sleep(Duration::from_millis(100));
    assert!(matches!(
        r.engine()
            .guard_step(&mut guard, GuardInput::Watch(r.now())),
        GuardDecision::Done(Outcome::RolledBack { .. })
    ));
    // A temporary test cannot be accepted even by an on-time keep.
    let r2 = Rig::new();
    let id = r2.pending(ApplyMode::Temporary(SECOND));
    assert!(matches!(
        r2.step(id, GuardInput::Keep(r2.now())),
        GuardDecision::Done(Outcome::RolledBack { .. })
    ));
    previous(&r2);
    previous(&r)
}
#[test]
fn gates() {
    let r = Rig::new();
    r.busy.set(true);
    assert!(matches!(
        r.switch(),
        Outcome::Failed {
            cause: TransitionError::Busy,
            ..
        }
    ));
    r.busy.set(false);
    r.sim.push(SimStep::Session(SessionState::Remote));
    assert!(matches!(
        r.switch(),
        Outcome::Failed {
            cause: TransitionError::Session(_),
            ..
        }
    ));
    r.ready.set(false);
    assert!(matches!(
        r.engine()
            .apply(&config(), &gaming(), ApplyMode::Confirm(SECOND)),
        Outcome::Failed {
            cause: TransitionError::WatchdogUnavailable,
            ..
        }
    ));
    assert!(r.applies().is_empty())
}
#[test]
fn restores() {
    let r = Rig::new();
    r.switch();
    assert!(matches!(
        r.engine().restore(Restore::Previous),
        Outcome::Applied { .. }
    ));
    assert_eq!(r.topology().unwrap(), extended());
    let r = Rig::new();
    r.switch();
    r.sim.push(SimStep::Topology(extended()));
    assert!(matches!(
        r.engine().restore(Restore::KnownGood),
        Outcome::Applied { .. }
    ));
    r.disk.replace(Disk::default());
    assert!(matches!(
        r.engine().restore(Restore::Extend),
        Outcome::Applied { .. }
    ));
    assert_eq!(r.topology().unwrap().active().count(), 2)
}
#[test]
fn explicit_extend_disarms_watchdog() {
    let r = Rig::new();
    let id = r.pending(ApplyMode::Temporary(SECOND));
    let mut guard = r.guard(id);
    assert!(matches!(
        r.engine().restore(Restore::Extend),
        Outcome::Applied { .. }
    ));
    let calls = r.applies();
    assert!(!matches!(
        r.engine().guard_step(&mut guard, GuardInput::Lost),
        GuardDecision::Wait(_)
    ));
    assert_eq!(r.applies(), calls);
}
#[test]
fn save_validation_only_fails() {
    let r = Rig::new();
    r.sim.push(SimStep::Pass(Operation::Validate));
    r.sim.push(fail(Operation::Validate));
    assert!(matches!(
        r.switch(),
        Outcome::Applied {
            persisted: false,
            ..
        }
    ));
    assert_eq!(r.applies(), [Persistence::Temporary]);
}
#[test]
fn replaced_hardware_is_not_restored() {
    let r = Rig::new();
    r.switch();
    let mut t = r.topology().unwrap();
    t.outputs[1].identity.hardware_id = Some("XYZ9999".into());
    r.sim.push(SimStep::Topology(t));
    assert!(matches!(
        r.engine().restore(Restore::Previous),
        Outcome::Failed { .. }
    ));
    assert_eq!(r.applies().len(), 2)
}
#[test]
fn repair_publication_without_claiming_an_obsolete_layout() {
    let r = Rig::new();
    r.fail_good.set(true);
    assert!(matches!(
        r.switch(),
        Outcome::Applied {
            storage_error: Some(_),
            ..
        }
    ));
    let verified = r.topology().unwrap();
    r.fail_good.set(false);
    r.sim.push(SimStep::Topology(extended()));
    let Some(Outcome::NoChange(observed)) = r.engine().recover() else {
        panic!("publication alone cannot claim the changed desktop")
    };
    assert_eq!(observed.topology.unwrap(), extended());
    assert_eq!(
        r.known_good().unwrap(),
        Some(Snapshot::capture(&verified).unwrap())
    );
    assert_eq!(r.applies().len(), 2);
    assert!(r.engine().recover().is_none());
}
#[test]
fn duplicate_path_with_conflicting_fields_is_still_ambiguous() {
    let r = Rig::new();
    r.switch();
    let mut t = r.topology().unwrap();
    let mut twin = t.outputs[1].clone();
    twin.identity.hardware_id = Some("XYZ9999".into());
    twin.key = OutputKey::new(9, 99);
    t.outputs.push(twin);
    r.sim.push(SimStep::Topology(t));
    assert!(matches!(
        r.engine().restore(Restore::Previous),
        Outcome::Failed { .. }
    ));
    assert_eq!(r.applies().len(), 2)
}

fn blank() -> Topology {
    let mut t = extended();
    for o in &mut t.outputs {
        o.active = None
    }
    t
}
fn fresh(t: Topology, disk: Disk) -> Rig {
    Rig {
        sim: SimBackend::new(t),
        disk: RefCell::new(disk),
        ..Rig::new()
    }
}
fn kvm() -> ProfileName {
    ProfileName::new("kvm").unwrap()
}
fn exhaust(r: &Rig) {
    for _ in 0..30 {
        r.sim.push(fail(Operation::Apply))
    }
}
#[test]
fn fallback_gap() {
    let r = Rig::new();
    r.trace.replace(Some(vec![]));
    r.sim.push(SimStep::Partial(blank()));
    exhaust(&r);
    assert!(matches!(r.switch(), Outcome::RecoveryFailed { .. }));
    for (t, d) in r.trace.take().unwrap() {
        let a = fresh(t, d);
        a.engine().recover();
        assert!(a.topology().unwrap().active().count() > 0);
        assert!(a.engine().recover().is_none());
    }
}
#[test]
fn emergency_extend_gap() {
    let r = Rig::new();
    r.pending(ApplyMode::Temporary(SECOND));
    let a = fresh(blank(), r.disk.take());
    a.trace.replace(Some(vec![]));
    a.engine().restore(Restore::Extend);
    for (t, d) in a.trace.take().unwrap() {
        let b = fresh(t, d);
        b.engine().recover();
        assert!(b.topology().unwrap().active().count() > 0)
    }
}
#[test]
fn dark_start_without_state() {
    let r = fresh(blank(), Disk::default());
    r.sim.push(SimStep::Session(SessionState::Remote));
    r.engine().recover();
    assert!(!r.sim.calls().contains(&SimCall::ExtendAll));
    r.engine().recover();
    assert_eq!(r.topology().unwrap().active().count(), 2);
    let owner = Rig::new();
    owner.pending(ApplyMode::Temporary(SECOND));
    for state in [
        owner.journal_entry().state,
        JournalState::Committed { persisted: true },
        JournalState::RolledBack,
        JournalState::RecoveryFailed,
        JournalState::Superseded,
        JournalState::Extending,
    ] {
        let r = fresh(blank(), owner.disk.borrow().clone());
        r.disk.borrow_mut().journal.as_mut().unwrap().state = state;
        assert!(matches!(
            r.engine().recover(),
            Some(Outcome::Applied { .. })
        ));
        assert_eq!(r.journal_entry().state, JournalState::Superseded);
        assert_eq!(r.topology().unwrap().active().count(), 2);
        assert!(r.engine().recover().is_none());
    }
    let empty = fresh(Topology { outputs: vec![] }, Disk::default());
    empty.engine().recover();
    assert!(!empty.sim.calls().contains(&SimCall::ExtendAll));
}
#[test]
fn failed_marker_does_not_leave_expired_owner() {
    let r = Rig::new();
    let id = r.pending(ApplyMode::Temporary(SECOND));
    r.alive.set(true);
    r.fail_at.set(r.writes.get() + 1);
    assert!(matches!(
        r.step(id, GuardInput::Lost),
        GuardDecision::Done(Outcome::RolledBack { .. })
    ));
    assert_eq!(r.topology().unwrap(), extended());
    let mut newer = extended();
    newer.outputs[1].active = None;
    r.sim.push(SimStep::Topology(newer.clone()));
    r.alive.set(false);
    r.engine().recover();
    assert_eq!(r.topology().unwrap(), newer);
}
#[test]
fn failed_extension_close_disarms_old_watchdog() {
    let r = Rig::new();
    r.switch();
    let Outcome::Applied {
        pending: Some(id), ..
    } = r
        .engine()
        .apply(&config(), &kvm(), ApplyMode::Temporary(SECOND))
    else {
        panic!()
    };
    r.fail_at.set(r.writes.get() + 1);
    let mut guard = r.guard(id);
    assert!(matches!(
        r.engine().restore(Restore::Extend),
        Outcome::Applied {
            storage_error: Some(_),
            ..
        }
    ));
    assert!(r.retired.get());
    let calls = r.applies();
    assert!(!matches!(
        r.engine().guard_step(&mut guard, GuardInput::Lost),
        GuardDecision::Wait(_)
    ));
    assert_eq!(r.applies(), calls);
    assert_eq!(r.topology().unwrap().active().count(), 2);
}
#[test]
fn rollback_returns_verified_read() {
    let r = Rig::new();
    let id = r.pending(ApplyMode::Temporary(SECOND));
    r.fail_at.set(r.writes.get() + 1);
    r.sim.push(SimStep::Pass(Operation::Apply));
    r.sim.push(SimStep::Pass(Operation::Topology));
    r.sim.push(SimStep::Topology(blank()));
    let GuardDecision::Done(Outcome::RolledBack { observed, .. }) = r.step(id, GuardInput::Lost)
    else {
        panic!()
    };
    assert_eq!(observed.topology.unwrap(), extended());
}
#[test]
fn failed_marker_still_retries() {
    let r = Rig::new();
    let id = r.pending(ApplyMode::Confirm(SECOND));
    r.fail_at.set(r.writes.get() + 1);
    r.sim.push(fail(Operation::Apply));
    r.sim.push(fail(Operation::Apply));
    assert!(matches!(
        r.step(id, GuardInput::Lost),
        GuardDecision::Done(Outcome::RolledBack { .. })
    ));
    previous(&r)
}
#[test]
fn disk_full_removes_and_retires() {
    let r = Rig::new();
    let id = r.pending(ApplyMode::Temporary(SECOND));
    r.fail_from.set(Some(1));
    exhaust(&r);
    r.step(id, GuardInput::Lost);
    assert!(r.retired.get());
    assert!(r.journal().unwrap().is_none());
    assert!(r.engine().recover().is_none());
    assert_eq!(
        r.sim
            .calls()
            .iter()
            .filter(|x| **x == SimCall::ExtendAll)
            .count(),
        1
    )
}
#[test]
fn delayed_extension() {
    let r = Rig::new();
    r.switch();
    r.sim.push(SimStep::Pass(Operation::ExtendAll));
    r.sim.push(SimStep::Topology(blank()));
    r.sim.push(SimStep::Topology(extended()));
    let Outcome::Applied { observed, .. } = r.engine().restore(Restore::Extend) else {
        panic!()
    };
    assert_eq!(observed.topology.unwrap(), extended());
    assert_eq!(observed.duration, Duration::from_millis(50))
}
#[test]
fn nested_debug_redacts_paths() {
    let r = Rig::new();
    let t = extended();
    let p = destination(&config(), &t);
    let snapshot = Snapshot::capture(&t).unwrap();
    let out = r.switch();
    let j = r.journal_entry();
    let mut c = config();
    c.displays["direct_dp"].device_path = Some("fixture-private".into());
    for v in [&t as &dyn std::fmt::Debug, &p, &snapshot, &j, &out, &c] {
        for text in [format!("{v:?}"), format!("{v:#?}")] {
            assert!(!text.contains("fixture-"));
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Scenario {
    Apply,
    Confirm,
    Temporary,
    Partial,
    Dark,
    Exhausted,
    Emergency,
    SaveDark,
    NoHistory,
}
impl Scenario {
    fn trace(
        self,
        fail_at: usize,
        fault: Option<(usize, bool)>,
    ) -> (usize, usize, Vec<(Topology, Disk)>) {
        let r = Rig::new();
        if matches!(self, Self::Emergency) {
            r.pending(ApplyMode::Temporary(SECOND));
            r.alive.set(true);
        }
        if matches!(self, Self::Emergency | Self::NoHistory) {
            r.sim.push(SimStep::Topology(blank()));
            r.topology().unwrap();
        }
        let prior_applies = r.applies().len();
        r.reads.set(0);
        r.read_fault.set(fault);
        r.writes.set(0);
        r.fail_at.set(fail_at);
        r.trace.replace(Some(vec![]));
        match self {
            Self::Confirm | Self::Temporary => {
                let mode = if matches!(self, Self::Confirm) {
                    ApplyMode::Confirm(SECOND)
                } else {
                    ApplyMode::Temporary(SECOND)
                };
                if let Outcome::Applied {
                    pending: Some(id), ..
                } = r.engine().apply(&config(), &gaming(), mode)
                {
                    if matches!(self, Self::Confirm) {
                        r.step(id, GuardInput::Keep(r.now()));
                    } else {
                        r.step(id, GuardInput::Lost);
                    }
                }
            }
            Self::Emergency | Self::NoHistory => {
                r.engine().restore(Restore::Extend);
            }
            _ => {
                match self {
                    Self::Partial => {
                        let mut t = extended();
                        t.outputs[1].active.as_mut().unwrap().position.x += 1;
                        r.sim.push(SimStep::Partial(t));
                        r.sim.push(fail(Operation::Apply));
                    }
                    Self::Dark | Self::Exhausted | Self::SaveDark => {
                        if matches!(self, Self::SaveDark) {
                            r.sim.push(SimStep::Pass(Operation::Apply))
                        }
                        r.sim.push(SimStep::Partial(blank()));
                        if matches!(self, Self::Exhausted) {
                            exhaust(&r)
                        }
                    }
                    _ => {}
                }
                r.switch();
            }
        }
        if let Some((at, permanent)) = fault {
            assert!(r.reads.get() >= at);
            if permanent && r.applies().len() > prior_applies {
                assert!(
                    r.sim.calls().contains(&SimCall::ExtendAll),
                    "{self:?} read {at}"
                );
            }
        }
        (r.writes.get(), r.reads.get(), r.trace.take().unwrap())
    }
}
fn assert_restarted(r: &Rig, disk: &Disk, target: &Plan) {
    let observed = r.sim.current_topology();
    // Extension preserves modes on already lit outputs.
    let extension = SimBackend::new(observed.clone());
    extension.extend_all().unwrap();
    let full = observed.outputs.len() == 2 && observed == extension.current_topology();
    let accepted = observed == extended();
    let committed_target = compare(target, &observed).is_ok()
        && r.journal()
            .unwrap()
            .is_some_and(|j| matches!(j.state, JournalState::Committed { .. }));
    assert!(observed.active().count() > 0);
    if disk
        .journal
        .as_ref()
        .is_some_and(|j| j.state == JournalState::Extending)
    {
        // A completed extension can retain the original spacing.
        assert_eq!(observed.active().count(), observed.outputs.len());
        assert!(Snapshot::capture(&observed).is_ok());
    } else {
        assert!(accepted || full || committed_target);
    }
    if let Some(j) = &disk.journal {
        if j.state == JournalState::Recovering {
            assert!(r.applies().is_empty())
        }
        if matches!(j.state, JournalState::Pending { .. }) {
            assert!(full || accepted)
        }
        // A late guard remembers the original pending handshake.
        let mut pending = j.clone();
        pending.state = JournalState::Pending { deadline: SECOND };
        let mut guard = GuardState::new(j.id, pending).unwrap();
        let calls = r.applies();
        let writes = r.writes.get();
        assert!(!matches!(
            r.engine().guard_step(&mut guard, GuardInput::Lost),
            GuardDecision::Wait(_)
        ));
        assert_eq!(r.applies(), calls);
        assert_eq!(r.writes.get(), writes);
    }
    let writes = r.writes.get();
    assert!(r.engine().recover().is_none());
    assert_eq!(writes, r.writes.get());
}
#[test]
fn restart_after_each_operation() {
    use Scenario::*;
    let mut count = 0;
    for case in [
        Apply, Confirm, Temporary, Partial, Dark, Exhausted, Emergency, SaveDark, NoHistory,
    ] {
        let name = gaming();
        let PlanDecision::Apply(target) = plan(&config(), &name, &extended()).unwrap() else {
            panic!()
        };
        // Exercise every original read, then every restart read, without
        // baking the number or order of operations into the test.
        let (writes, reads, normal) = case.trace(0, None);
        assert!(writes > 0 && reads > 0);
        for at in 1..=reads {
            for permanent in [false, true] {
                let (_, _, steps) = case.trace(0, Some((at, permanent)));
                for (t, disk) in steps {
                    let r = fresh(t, disk.clone());
                    r.engine().recover();
                    count += 1;
                    assert_restarted(&r, &disk, &target);
                }
            }
        }
        let runs = std::iter::once(normal).chain((1..=writes).map(|w| case.trace(w, None).2));
        for (fail_at, steps) in runs.enumerate() {
            assert!(!steps.is_empty());
            for (i, (t, disk)) in steps.into_iter().enumerate() {
                // Discover reads during each restart before injecting a single
                // error and a lasting outage at each of those same reads.
                let baseline = fresh(t.clone(), disk.clone());
                baseline.engine().recover();
                let reads = baseline.reads.get();
                assert!(reads > 0);
                assert_restarted(&baseline, &disk, &target);
                count += 1;
                for read in 1..=reads {
                    for permanent in [false, true] {
                        let r = fresh(t.clone(), disk.clone());
                        r.read_fault.set(Some((read, permanent)));
                        let result = r.engine().recover();
                        assert!(r.reads.get() >= read);
                        count += 1;
                        let unfinished = disk.journal.as_ref().is_some_and(|j| {
                            matches!(
                                j.state,
                                JournalState::Applying
                                    | JournalState::Pending { .. }
                                    | JournalState::Recovering
                                    | JournalState::Extending
                            )
                        });
                        if permanent && (unfinished || read > 1) {
                            assert!(
                                r.sim.calls().contains(&SimCall::ExtendAll),
                                "{case:?} write {fail_at} step {i} read {read}"
                            );
                        } else if permanent {
                            assert!(matches!(
                                result,
                                Some(Outcome::Failed {
                                    cause: TransitionError::Backend(_),
                                    ..
                                })
                            ));
                            assert_eq!(r.writes.get(), 0);
                            assert_eq!(r.sim.current_topology(), t);
                            assert!(!r.sim.calls().contains(&SimCall::ExtendAll));
                            continue;
                        }
                        r.read_fault.set(None);
                        assert_restarted(&r, &disk, &target);
                    }
                }
            }
        }
    }
    eprintln!("checked {count} restart points");
}
#[test]
fn emergency_without_history_marks_extension() {
    let r = fresh(blank(), Disk::default());
    r.trace.replace(Some(vec![]));
    r.engine().restore(Restore::Extend);
    let steps = r.trace.take().unwrap();
    assert!(steps.iter().any(|(t, d)| {
        t.active().count() == 0
            && d.journal
                .as_ref()
                .is_some_and(|j| j.state == JournalState::Extending)
    }));
    assert!(r.journal().unwrap().is_none());
}
#[test]
fn overlapping_outputs_do_not_pass_extension() {
    let r = Rig::new();
    let mut t = extended();
    t.outputs[1].active.as_mut().unwrap().position.x = 5;
    r.sim.push(SimStep::Pass(Operation::ExtendAll));
    r.sim.push(SimStep::Topology(t));
    let Outcome::RecoveryFailed { observed, .. } = r.engine().restore(Restore::Extend) else {
        panic!("overlap accepted")
    };
    assert_eq!(observed.duration, 5 * SECOND)
}

#[test]
fn undeletable_entry_reports_replay_risk() {
    let r = Rig::new();
    let id = r.pending(ApplyMode::Temporary(SECOND));
    r.fail_from.set(Some(1));
    r.cannot_remove.set(true);
    let GuardDecision::Done(Outcome::RolledBack { cause, .. }) = r.step(id, GuardInput::Lost)
    else {
        panic!()
    };
    assert!(r.retired.get());
    assert_eq!(
        cause,
        TransitionError::Storage(StorageError::JournalMayReplay)
    );
}

#[test]
fn startup_retries_a_transient_read_before_dark_check() {
    let owner = Rig::new();
    owner.pending(ApplyMode::Temporary(SECOND));
    let r = fresh(blank(), owner.disk.take());
    r.sim.push(fail(Operation::Topology));
    assert!(matches!(
        r.engine().recover(),
        Some(Outcome::Applied { .. })
    ));
    assert_eq!(r.now(), Duration::from_millis(50));
    assert_eq!(r.sim.current_topology().active().count(), 2);
}
#[test]
fn unreadable_start_requires_unfinished_work_and_console() {
    let owner = Rig::new();
    owner.pending(ApplyMode::Confirm(SECOND));
    let pending = owner.journal_entry().state;
    for state in [
        JournalState::Applying,
        JournalState::Recovering,
        JournalState::Extending,
        pending,
        JournalState::Committed { persisted: true },
        JournalState::Committing { persisted: true },
        JournalState::RolledBack,
        JournalState::RecoveryFailed,
        JournalState::Superseded,
    ] {
        for live in [false, true] {
            for console in [false, true] {
                let mut entry = owner.journal_entry();
                entry.state = state;
                if state != pending {
                    entry.kind = TransitionKind::Apply;
                }
                let r = fresh(
                    blank(),
                    Disk {
                        journal: Some(entry),
                        good: None,
                    },
                );
                r.read_fault.set(Some((1, true)));
                r.alive.set(live);
                if !console {
                    r.sim.push(SimStep::Session(SessionState::Remote))
                }
                let result = r.engine().recover();
                let unfinished = matches!(
                    state,
                    JournalState::Applying | JournalState::Recovering | JournalState::Extending
                ) || state == pending && !live;
                if live {
                    assert!(matches!(
                        result,
                        Some(Outcome::Failed {
                            cause: TransitionError::Busy,
                            ..
                        })
                    ));
                    assert_eq!(r.reads.get(), 0);
                    assert_eq!(r.writes.get(), 0);
                } else if console && unfinished {
                    assert!(
                        matches!(result, Some(Outcome::RecoveryFailed { .. })),
                        "{state:?}"
                    );
                    assert_eq!(
                        r.sim
                            .calls()
                            .iter()
                            .filter(|c| **c == SimCall::ExtendAll)
                            .count(),
                        1
                    );
                    assert_eq!(r.sim.current_topology().active().count(), 2);
                } else {
                    assert!(matches!(result, Some(Outcome::Failed { .. })));
                    assert_eq!(r.now(), 5 * SECOND);
                    assert_eq!(r.writes.get(), 0);
                    assert!(!r.sim.calls().contains(&SimCall::ExtendAll));
                }
            }
        }
    }
}
#[test]
fn save_polls_until_the_layout_settles() {
    let k = Rig::new();
    k.switch();
    let goal = k.sim.current_topology();
    let r = Rig::new();
    for _ in 0..2 {
        r.sim.push(SimStep::Pass(Operation::Apply))
    }
    r.sim.push(SimStep::Topology(blank()));
    r.sim.push(SimStep::Topology(goal.clone()));
    let Outcome::Applied {
        observed,
        persisted: true,
        ..
    } = r.switch()
    else {
        panic!("premature rollback")
    };
    assert_eq!(observed.topology.unwrap(), goal);
    assert_eq!(observed.duration, Duration::from_millis(50));
    assert_eq!(r.applies(), [Persistence::Temporary, Persistence::Save]);
}
#[test]
fn rollback_polls_before_reapplying() {
    let r = Rig::new();
    let id = r.pending(ApplyMode::Temporary(SECOND));
    r.sim.push(SimStep::Pass(Operation::Apply));
    r.sim.push(SimStep::Topology(blank()));
    r.sim.push(fail(Operation::Topology));
    r.sim.push(SimStep::Topology(extended()));
    assert!(matches!(
        r.step(id, GuardInput::Lost),
        GuardDecision::Done(Outcome::RolledBack { .. })
    ));
    assert_eq!(r.now(), Duration::from_millis(150));
    assert_eq!(r.applies(), [Persistence::Temporary, Persistence::Save]);
}

#[test]
fn transient_errors_before_save_do_not_undo_verified_changes() {
    for confirm in [false, true] {
        let r = Rig::new();
        let out = if confirm {
            let id = r.pending(ApplyMode::Confirm(SECOND));
            r.sim.push(fail(Operation::Topology));
            match r.step(id, GuardInput::Keep(r.now())) {
                GuardDecision::Done(outcome) => outcome,
                _ => panic!("expected confirmation result"),
            }
        } else {
            r.sim.push(SimStep::Pass(Operation::Apply));
            r.sim.push(SimStep::Pass(Operation::Topology));
            r.sim.push(fail(Operation::Topology));
            r.switch()
        };
        assert!(matches!(
            out,
            Outcome::Applied {
                persisted: true,
                ..
            }
        ));
        assert_eq!(r.now(), Duration::from_millis(50));
    }
}

#[test]
fn upside_down_rollback_never_reports_success() {
    let r = Rig::new();
    let id = r.pending(ApplyMode::Temporary(SECOND));
    let mut inverted = extended();
    inverted.outputs[0]
        .active
        .as_mut()
        .unwrap()
        .preferences
        .as_mut()
        .unwrap()
        .rotation = Rotation::Clockwise180;
    for _ in 0..10 {
        r.sim.push(SimStep::Partial(inverted.clone()))
    }
    assert!(matches!(
        r.step(id, GuardInput::Lost),
        GuardDecision::Done(Outcome::RecoveryFailed { .. })
    ));
    assert!(r.sim.calls().contains(&SimCall::ExtendAll));
}
fn rotated_activation(confirm: bool) {
    let mut t = extended();
    let captured = Preferences {
        rotation: Rotation::Clockwise180,
        scaling: Scaling::Centered,
        pixel_format: PixelFormat::Rgb24,
    };
    t.outputs[0].active.as_mut().unwrap().preferences = Some(captured);
    let r = fresh(t.clone(), Disk::default());
    assert!(matches!(
        r.engine().apply(&config(), &kvm(), ApplyMode::Permanent),
        Outcome::Applied { .. }
    ));
    t.outputs[1].active = None;
    t.outputs[0].active.as_mut().unwrap().timing =
        Some(Timing::try_from("v1:verified".to_owned()).unwrap());
    r.sim.push(SimStep::Partial(t.clone()));
    let result = if confirm {
        let id = r.pending(ApplyMode::Confirm(SECOND));
        match r.step(id, GuardInput::Keep(r.now())) {
            GuardDecision::Done(outcome) => outcome,
            _ => panic!("expected confirmation result"),
        }
    } else {
        r.switch()
    };
    let Outcome::Applied {
        persisted: true,
        observed,
        ..
    } = result
    else {
        panic!("activation failed")
    };
    let calls = r.sim.calls();
    let saved = calls
        .iter()
        .rev()
        .find_map(|call| match call {
            SimCall::Apply(p, Persistence::Save) => Some(&p.outputs()[0].state),
            _ => None,
        })
        .unwrap();
    assert_eq!(saved.preferences, Some(captured));
    assert_eq!(Some(saved), t.outputs[0].active.as_ref());
    assert_eq!(observed.topology.unwrap(), t);
    let snapshot = Snapshot::capture(&t).unwrap();
    assert_eq!(r.journal_entry().target, snapshot);
    assert_eq!(r.known_good().unwrap(), Some(snapshot));
}
#[test]
fn permanent_save_preserves_captured_rotation() {
    rotated_activation(false)
}
#[test]
fn confirm_preserves_captured_rotation() {
    rotated_activation(true)
}

#[test]
fn restart_after_each_operation_during_read_and_write_outages() {
    let owner = Rig::new();
    owner.pending(ApplyMode::Temporary(SECOND));
    let mut count = 0;
    for state in [
        owner.journal_entry().state,
        JournalState::Applying,
        JournalState::Recovering,
        JournalState::Extending,
    ] {
        let mut disk = owner.disk.borrow().clone();
        let entry = disk.journal.as_mut().unwrap();
        entry.state = state;
        if !matches!(state, JournalState::Pending { .. }) {
            entry.kind = TransitionKind::Apply;
        }
        let baseline = fresh(blank(), disk.clone());
        baseline.read_fault.set(Some((1, true)));
        baseline.engine().recover();
        let writes = baseline.writes.get();
        assert!(writes > 0);
        for lasting in [false, true] {
            for at in 1..=writes {
                let r = fresh(blank(), disk.clone());
                r.read_fault.set(Some((1, true)));
                if lasting {
                    r.fail_from.set(Some(at))
                } else {
                    r.fail_at.set(at)
                }
                r.trace.replace(Some(vec![]));
                assert!(matches!(
                    r.engine().recover(),
                    Some(Outcome::RecoveryFailed { .. })
                ));
                assert!(r.writes.get() >= at);
                for (i, (t, d)) in r.trace.take().unwrap().into_iter().enumerate() {
                    let restart = fresh(t, d);
                    restart.read_fault.set(Some((1, true)));
                    if lasting {
                        // Carry the failed disk across the crash, including a
                        // failure scheduled after the interrupted operation.
                        restart.fail_from.set(Some(1));
                    }
                    restart.engine().recover();
                    count += 1;
                    assert!(
                        restart.sim.calls().contains(&SimCall::ExtendAll)
                            || restart.sim.current_topology().active().next().is_some(),
                        "{state:?} write {at}, lasting {lasting}, boundary {i}"
                    );
                }
            }
        }
    }
    eprintln!("checked {count} combined outage restart points");
}

#[test]
fn keep_received_before_deadline_survives_lock_contention() {
    let r = Rig::new();
    let id = r.pending(ApplyMode::Confirm(SECOND));
    let mut guard = GuardState::new(id, r.journal_entry()).unwrap();
    let input = GuardInput::Keep(SECOND / 2);
    r.busy.set(true);
    assert!(matches!(
        r.engine().guard_step(&mut guard, input),
        GuardDecision::Wait(_)
    ));
    r.busy.set(false);
    r.time.set(2 * SECOND);
    assert!(matches!(
        r.engine().guard_step(&mut guard, input),
        GuardDecision::Done(Outcome::Applied { .. })
    ));
}

#[test]
fn acceptance_survives_failed_close_and_read_back() {
    let r = Rig::new();
    let id = r.pending(ApplyMode::Confirm(SECOND));
    let mut state = GuardState::new(id, r.journal_entry()).unwrap();
    // Commit marker and known-good succeed, final close and next read fail.
    r.fail_at.set(r.writes.get() + 3);
    r.journal_error_after.set(Some(1));
    assert!(matches!(
        r.engine()
            .guard_step(&mut state, GuardInput::Keep(Duration::ZERO)),
        GuardDecision::Done(Outcome::Applied {
            storage_error: Some(_),
            ..
        })
    ));
    assert!(r.retired.get());
    assert!(matches!(
        r.engine().guard_step(&mut state, GuardInput::Lost),
        GuardDecision::Leave
    ));
    assert!(matches!(
        r.journal_entry().state,
        JournalState::Committing { .. }
    ));
    r.journal_error_after.set(None);
    assert!(matches!(
        r.engine().recover(),
        Some(Outcome::Applied { .. })
    ));
    assert!(matches!(
        r.journal_entry().state,
        JournalState::Committed { .. }
    ));
}

#[test]
fn foreground_reports_its_watchdogs_failed_recovery() {
    let r = Rig::new();
    let id = r.pending(ApplyMode::Confirm(SECOND));
    let mut state = GuardState::new(id, r.journal_entry()).unwrap();
    let mut j = r.journal_entry();
    j.state = JournalState::RecoveryFailed;
    r.write_journal(&j).unwrap();
    assert!(matches!(
        r.engine().guard_step(&mut state, GuardInput::Lost),
        GuardDecision::Done(Outcome::RecoveryFailed { .. })
    ));
}

#[test]
fn retirement_prevents_replay_for_every_state() {
    for state in [
        None,
        Some(JournalState::Pending { deadline: SECOND }),
        Some(JournalState::Applying),
        Some(JournalState::Recovering),
        Some(JournalState::Extending),
        Some(JournalState::Committing { persisted: true }),
        Some(JournalState::Committed { persisted: true }),
        Some(JournalState::RecoveryFailed),
        Some(JournalState::RolledBack),
        Some(JournalState::Superseded),
    ] {
        let r = Rig::new();
        let id = r.pending(ApplyMode::Confirm(SECOND));
        let mut j = r.journal_entry();
        let mut g = GuardState::new(id, j.clone()).unwrap();
        if let Some(state) = state {
            j.state = state;
            r.write_journal(&j).unwrap()
        } else {
            r.remove_journal().unwrap()
        }
        r.retire();
        let writes = r.writes.get();
        let calls = r.applies();
        assert!(!matches!(
            r.engine().guard_step(&mut g, GuardInput::Lost),
            GuardDecision::Wait(_)
        ));
        assert_eq!(r.writes.get(), writes, "{state:?}");
        assert_eq!(r.applies(), calls);
        r.journal_error_after.set(Some(0));
        assert!(matches!(
            r.engine().guard_step(&mut g, GuardInput::Lost),
            GuardDecision::Leave
        ));
    }
}

#[test]
fn stale_empty_observation_cannot_expire_a_queued_keep() {
    for empty in [GuardInput::Wait, GuardInput::Watch] {
        let r = Rig::new();
        let id = r.pending(ApplyMode::Confirm(SECOND));
        let mut g = r.guard(id);
        let target = r.sim.current_topology();
        r.time.set(SECOND + Duration::from_millis(34));
        let sampled = empty(r.now());
        // A timely keep reaches the channel while the guard is descheduled.
        r.sleep(Duration::from_millis(1));
        let queued = GuardInput::Keep(SECOND - Duration::from_millis(1));
        r.time.set(SECOND + Duration::from_millis(120));
        let GuardDecision::Wait(delay) = r.engine().guard_step(&mut g, sampled) else {
            panic!("expired an observation made before the keep arrived");
        };
        r.sleep(delay);
        assert!(matches!(
            r.engine().guard_step(&mut g, queued),
            GuardDecision::Done(Outcome::Applied {
                persisted: true,
                ..
            })
        ));
        assert_eq!(
            r.journal_entry().state,
            JournalState::Committed { persisted: true }
        );
        assert_eq!(r.sim.current_topology(), target);
    }
}

#[test]
fn deadline_allows_delivery_only() {
    for empty in [GuardInput::Wait, GuardInput::Watch] {
        for elapsed in [100, 101] {
            let r = Rig::new();
            let id = r.pending(ApplyMode::Confirm(SECOND));
            let mut g = r.guard(id);
            for ms in [0, 99] {
                r.time.set(SECOND + Duration::from_millis(ms));
                assert!(matches!(
                    r.engine().guard_step(&mut g, empty(r.now())),
                    GuardDecision::Wait(_)
                ));
            }
            r.time.set(SECOND + Duration::from_millis(elapsed));
            assert!(matches!(
                r.engine().guard_step(&mut g, empty(r.now())),
                GuardDecision::Done(Outcome::RolledBack { .. })
            ));
        }
    }
}

#[test]
fn stale_empty_check_costs_only_one_extra_poll() {
    for empty in [GuardInput::Wait, GuardInput::Watch] {
        for lag in [1, 25, 500] {
            let r = Rig::new();
            let id = r.pending(ApplyMode::Confirm(SECOND));
            let mut g = r.guard(id);
            r.time.set(SECOND + Duration::from_millis(99));
            let stale = empty(r.now());
            r.sleep(Duration::from_millis(lag));
            let GuardDecision::Wait(delay) = r.engine().guard_step(&mut g, stale) else {
                panic!("stale observation expired the guard");
            };
            assert_eq!(delay, Duration::from_millis(25));
            r.sleep(delay);
            assert!(matches!(
                r.engine().guard_step(&mut g, empty(r.now())),
                GuardDecision::Done(Outcome::RolledBack { .. })
            ));
            previous(&r);
        }
    }
}

#[test]
fn delivery_allowance_never_extends_the_keep_deadline() {
    for at in [SECOND, SECOND + Duration::from_millis(1)] {
        let r = Rig::new();
        let id = r.pending(ApplyMode::Confirm(SECOND));
        r.time.set(at);
        assert!(matches!(
            r.step(id, GuardInput::Keep(at)),
            GuardDecision::Done(Outcome::RolledBack { .. })
        ));
        previous(&r);
    }
}

#[test]
fn committing_is_settled_even_if_topology_is_unreadable() {
    let r = Rig::new();
    let id = r.pending(ApplyMode::Confirm(SECOND));
    let mut j = r.journal_entry();
    let mut state = GuardState::new(id, j.clone()).unwrap();
    j.state = JournalState::Committing { persisted: true };
    r.write_journal(&j).unwrap();
    r.read_fault.set(Some((r.reads.get() + 1, true)));
    let before = r.applies();
    assert!(matches!(
        r.engine().guard_step(&mut state, GuardInput::Lost),
        GuardDecision::Done(Outcome::Applied { .. })
    ));
    assert_eq!(r.applies(), before);
    assert!(r.retired.get());
}

#[test]
fn active_guard_state_table() {
    use JournalState::*;
    for (state, expected) in [
        (Applying, Committed { persisted: false }),
        (Recovering, RecoveryFailed),
        (Extending, Superseded),
        (
            Committing { persisted: true },
            Committed { persisted: true },
        ),
        (Committed { persisted: true }, Committed { persisted: true }),
        (RolledBack, RolledBack),
        (RecoveryFailed, RecoveryFailed),
        (Superseded, Superseded),
        (Pending { deadline: SECOND }, RolledBack),
    ] {
        let r = Rig::new();
        let id = r.pending(ApplyMode::Confirm(SECOND));
        let mut j = r.journal_entry();
        let mut guard = GuardState::new(id, j.clone()).unwrap();
        if state == Applying {
            j.kind = TransitionKind::Apply;
        }
        j.state = state;
        r.write_journal(&j).unwrap();
        let writes = r.writes.get();
        let calls = r.applies();
        if matches!(state, Pending { .. }) {
            r.alive.set(true);
            assert!(matches!(
                r.engine()
                    .guard_step(&mut guard, GuardInput::Watch(r.now())),
                GuardDecision::Wait(_)
            ));
            r.alive.set(false);
        }
        let result = r.engine().guard_step(&mut guard, GuardInput::Lost);
        assert!(!matches!(result, GuardDecision::Wait(_)), "{state:?}");
        assert_eq!(r.journal_entry().state, expected);
        if state == expected {
            assert_eq!(r.applies(), calls);
            assert_eq!(r.writes.get(), writes);
        }
    }
}

#[test]
fn missing_unreadable_or_corrupt_guard_table() {
    for retired in [false, true] {
        for error in [
            None,
            Some(StorageError::Corrupt),
            Some(StorageError::Io(std::io::ErrorKind::PermissionDenied)),
        ] {
            let r = Rig::new();
            let id = r.pending(ApplyMode::Confirm(SECOND));
            let mut g = GuardState::new(id, r.journal_entry()).unwrap();
            r.alive.set(true);
            assert!(matches!(
                r.engine().guard_step(&mut g, GuardInput::Watch(r.now())),
                GuardDecision::Wait(_)
            ));
            r.alive.set(false);
            r.remove_journal().unwrap();
            r.read_error.set(error);
            if retired {
                r.retire()
            }
            let calls = r.applies();
            let first = r.engine().guard_step(&mut g, GuardInput::Lost);
            if retired {
                assert!(matches!(first, GuardDecision::Leave))
            } else {
                assert!(matches!(first, GuardDecision::Wait(_)))
            }
            r.sleep(5 * SECOND);
            let later = r.engine().guard_step(&mut g, GuardInput::Lost);
            assert!(!matches!(later, GuardDecision::Wait(_)));
            if retired {
                assert_eq!(r.applies(), calls)
            } else {
                previous(&r)
            }
        }
    }
}

#[test]
fn live_slot_precedes_reads_and_any_transition() {
    let r = Rig::new();
    r.alive.set(true);
    r.read_error.set(Some(StorageError::Corrupt));
    for result in [
        r.engine().recover().unwrap(),
        r.switch(),
        r.engine().restore(Restore::Previous),
        r.engine().restore(Restore::KnownGood),
    ] {
        assert!(
            matches!(
                result,
                Outcome::Failed {
                    cause: TransitionError::Busy,
                    ..
                }
            ),
            "{result:?}"
        );
    }
    assert_eq!(r.writes.get(), 0);
    assert!(r.applies().is_empty());
}

#[test]
fn partial_emergency_keeps_the_output_it_lit() {
    let r = fresh(blank(), Disk::default());
    let mut partial = extended();
    partial.outputs[1].active = None;
    r.sim.push(SimStep::Pass(Operation::ExtendAll));
    r.sim.push(SimStep::Topology(partial.clone()));
    assert!(matches!(
        r.engine().restore(Restore::Extend),
        Outcome::RecoveryFailed { .. }
    ));
    assert!(r.engine().recover().is_none());
    assert_eq!(r.sim.current_topology(), partial);
    assert!(r.applies().is_empty());
}

fn disconnected() -> Topology {
    Topology { outputs: vec![] }
}

fn missing(result: Outcome) {
    assert!(
        matches!(
            result,
            Outcome::Failed {
                cause: TransitionError::Plan(PlanError::SnapshotMissing),
                ..
            }
        ),
        "{result:?}"
    );
}

#[test]
fn late_start_and_guards() {
    for input in [
        None,
        Some(GuardInput::Watch(2 * SECOND)),
        Some(GuardInput::Wait(2 * SECOND)),
    ] {
        for phase in [
            JournalState::Pending { deadline: SECOND },
            JournalState::Applying,
            JournalState::Recovering,
            JournalState::Extending,
        ] {
            let r = Rig::new();
            let id = r.pending(ApplyMode::Temporary(SECOND));
            let mut g = GuardState::new(id, r.journal_entry()).unwrap();
            let mut j = r.journal_entry();
            j.state = phase;
            if phase == JournalState::Applying {
                j.kind = TransitionKind::Apply;
            }
            r.write_journal(&j).unwrap();
            let writes = r.writes.get();
            let calls = r.applies();
            let unconfirmed = r.sim.current_topology();
            let mut one = unconfirmed.clone();
            one.outputs.truncate(1);
            r.sim.push(SimStep::Topology(disconnected()));
            r.time.set(2 * SECOND);
            for tick in 0..16 {
                let before = r.now();
                if let Some(i) = input {
                    assert!(matches!(
                        r.engine().guard_step(&mut g, i),
                        GuardDecision::Wait(SECOND)
                    ));
                } else {
                    missing(r.engine().recover().unwrap());
                }
                let grace =
                    tick == 0 && input.is_some() && matches!(phase, JournalState::Pending { .. });
                assert_eq!(
                    r.now() - before,
                    if grace { 5 * SECOND } else { Duration::ZERO }
                );
                r.sleep(SECOND);
                assert_eq!(r.writes.get(), writes);
                assert_eq!(r.journal_entry(), j);
                assert_eq!(r.applies(), calls);
                assert!(!r.sim.calls().contains(&SimCall::ExtendAll));
            }
            if matches!(phase, JournalState::Pending { .. }) {
                r.sim.push(SimStep::Topology(one.clone()));
                r.sim.push(SimStep::Topology(one));
                r.sim.push(SimStep::Topology(unconfirmed));
                if let Some(i) = input {
                    assert!(matches!(
                        r.engine().guard_step(&mut g, i),
                        GuardDecision::Done(Outcome::RolledBack { .. })
                    ));
                } else {
                    assert!(matches!(
                        r.engine().recover(),
                        Some(Outcome::RolledBack { .. })
                    ));
                }
                previous(&r);
                assert_eq!(r.applies(), [Persistence::Temporary, Persistence::Save]);
                assert!(r.now() > 17 * SECOND);
            } else {
                if let Some(i) = input {
                    let retired = fresh(disconnected(), r.disk.borrow().clone());
                    retired.retire();
                    assert!(matches!(
                        retired.engine().guard_step(&mut g, i),
                        GuardDecision::Leave
                    ));
                }
                // A single, different output arrives before the full desktop.
                let mut first = extended();
                first.outputs.remove(0);
                let active = first.outputs[0].active.as_mut().unwrap();
                active.primary = true;
                active.position = Position::default();
                r.sim.push(SimStep::Topology(first));
                r.sim.push(SimStep::Topology(extended()));
                if let Some(i) = input {
                    assert!(matches!(
                        r.engine().guard_step(&mut g, i),
                        GuardDecision::Done(_)
                    ));
                } else {
                    r.engine().recover();
                }
                assert_eq!(r.topology().unwrap().active().count(), 2);
                assert!(!r.journal_entry().state.unfinished());
            }
        }
    }
}

#[test]
fn late_keep_survives_deadline() {
    let r = Rig::new();
    let id = r.pending(ApplyMode::Confirm(SECOND));
    let target = r.sim.current_topology();
    let mut g = GuardState::new(id, r.journal_entry()).unwrap();
    r.sim.push(SimStep::Topology(extended()));
    r.sim.push(SimStep::Topology(disconnected()));
    assert!(matches!(
        r.engine()
            .guard_step(&mut g, GuardInput::Keep(Duration::ZERO)),
        GuardDecision::Wait(SECOND)
    ));
    r.time.set(20 * SECOND);
    assert!(matches!(
        r.engine().guard_step(&mut g, GuardInput::Lost),
        GuardDecision::Wait(SECOND)
    ));
    r.sim.push(SimStep::Topology(target));
    assert!(matches!(
        r.engine().guard_step(&mut g, GuardInput::Lost),
        GuardDecision::Done(Outcome::Applied { .. })
    ));
}

#[test]
fn late_command_after_apply() {
    let r = Rig::new();
    r.sim.push(SimStep::Partial(disconnected()));
    missing(r.switch());
    assert_eq!(r.journal_entry().state, JournalState::Applying);
    assert!(!r.sim.calls().contains(&SimCall::ExtendAll));
}

#[test]
fn late_during_rollback() {
    for guard in [false, true] {
        let r = Rig::new();
        let id = r.pending(ApplyMode::Temporary(SECOND));
        let target = r.sim.current_topology();
        let mut g = GuardState::new(id, r.journal_entry()).unwrap();
        if !guard {
            // A permanent switch interrupted in a third layout. Returning
            // to its target after rollback began cannot accept it.
            let mut j = r.journal_entry();
            j.kind = TransitionKind::Apply;
            j.state = JournalState::Applying;
            r.write_journal(&j).unwrap();
            let mut third = extended();
            third.outputs[0].active = None;
            r.sim.push(SimStep::Topology(third));
        }
        r.sim.push(SimStep::Partial(disconnected()));
        if guard {
            assert!(matches!(
                r.engine().guard_step(&mut g, GuardInput::Lost),
                GuardDecision::Wait(SECOND)
            ));
        } else {
            missing(r.engine().recover().unwrap());
        }
        assert_eq!(r.journal_entry().state, JournalState::Recovering);
        assert!(!r.sim.calls().contains(&SimCall::ExtendAll));
        let calls = r.applies();
        r.sim.push(SimStep::Topology(target));
        if guard {
            assert!(matches!(
                r.engine().guard_step(&mut g, GuardInput::Lost),
                GuardDecision::Done(Outcome::RecoveryFailed { .. })
            ));
        } else {
            assert!(matches!(
                r.engine().recover(),
                Some(Outcome::RecoveryFailed { .. })
            ));
        }
        assert_eq!(r.sim.current_topology().active().count(), 2);
        assert_eq!(r.applies(), calls);
        assert!(r.sim.calls().contains(&SimCall::ExtendAll));
    }
}

#[test]
fn late_unclosable_never_replays() {
    for input in [
        None,
        Some(GuardInput::Wait(2 * SECOND)),
        Some(GuardInput::Watch(2 * SECOND)),
    ] {
        let r = Rig::new();
        let id = r.pending(ApplyMode::Temporary(SECOND));
        let mut g = GuardState::new(id, r.journal_entry()).unwrap();
        if input.is_none() {
            let mut j = r.journal_entry();
            j.kind = TransitionKind::Apply;
            j.state = JournalState::Applying;
            r.write_journal(&j).unwrap();
            r.sim.push(SimStep::Topology(extended()));
        }
        r.time.set(2 * SECOND);
        r.fail_from.set(Some(1));
        r.cannot_remove.set(true);
        if let Some(i) = input {
            assert!(matches!(
                r.engine().guard_step(&mut g, i),
                GuardDecision::Done(Outcome::RolledBack { .. })
            ));
        } else {
            assert!(matches!(
                r.engine().recover(),
                Some(Outcome::RolledBack { .. })
            ));
        }
        let mut manual = extended();
        manual.outputs[0].active = None;
        let stale = r.disk.borrow().clone();
        let r = fresh(manual.clone(), stale.clone());
        r.fail_from.set(Some(1));
        r.cannot_remove.set(true);
        for blocked in [true, false] {
            if !blocked {
                r.fail_from.set(None);
            }
            r.engine().recover();
            assert!(r.applies().is_empty());
            assert!(!r.sim.calls().contains(&SimCall::ExtendAll));
            assert_eq!(r.sim.current_topology(), manual);
            assert_eq!(r.journal_entry().state.unfinished(), blocked);
        }
        assert_eq!(r.journal_entry().state, JournalState::RolledBack);
        // Reinstalling the old bytes after a successful close proves eviction.
        let restored = fresh(manual, stale);
        restored.engine().recover();
        previous(&restored);
    }
}

#[test]
fn late_replacement_evicts_only_its_directory() {
    let source = Rig::new();
    source.pending(ApplyMode::Temporary(SECOND));
    let stale = source.disk.borrow().clone();
    let target = source.sim.current_topology();
    let open = |directory, disk| Rig {
        directory: Some(directory),
        ..fresh(target.clone(), disk)
    };
    for dir in ["first", "second"] {
        let r = open(dir, stale.clone());
        r.fail_from.set(Some(1));
        r.cannot_remove.set(true);
        assert!(matches!(
            r.engine().recover(),
            Some(Outcome::RolledBack { .. })
        ));
    }
    let replacement = Rig::new();
    replacement.pending(ApplyMode::Temporary(SECOND));
    let first = open("first", replacement.disk.borrow().clone());
    first.engine().recover();
    previous(&first);
    let first = open("first", stale.clone());
    first.engine().recover();
    previous(&first);
    let second = open("second", stale);
    second.engine().recover();
    assert!(second.applies().is_empty());
    assert_eq!(second.sim.current_topology(), target);
    assert_eq!(second.journal_entry().state, JournalState::RolledBack);
}

#[test]
fn disconnected_extend_does_nothing() {
    let r = fresh(disconnected(), Disk::default());
    missing(r.engine().restore(Restore::Extend));
    assert_eq!(r.writes.get(), 0);
    assert!(!r.sim.calls().contains(&SimCall::ExtendAll));
    assert_eq!(r.now(), Duration::ZERO);
}

#[test]
fn newer_phase_under_same_id_wins() {
    let r = Rig {
        directory: Some("new-phase"),
        ..Rig::new()
    };
    r.pending(ApplyMode::Temporary(SECOND));
    let target = r.sim.current_topology();
    r.fail_from.set(Some(1));
    r.cannot_remove.set(true);
    r.engine().recover();
    let stale = r.journal_entry();
    r.fail_from.set(None);
    r.cannot_remove.set(false);
    let mut newer = stale;
    newer.state = JournalState::Extending;
    r.write_journal(&newer).unwrap();
    r.sim.push(SimStep::Topology(target));
    r.engine().recover();
    assert_eq!(r.sim.current_topology().active().count(), 2);
    assert_eq!(r.journal_entry().state, JournalState::Superseded);
}

#[test]
fn failed_marker_does_not_repeat_rollback() {
    for input in [
        None,
        Some(GuardInput::Watch(2 * SECOND)),
        Some(GuardInput::Wait(2 * SECOND)),
    ] {
        let r = Rig::new();
        let id = r.pending(ApplyMode::Temporary(SECOND));
        let target = r.sim.current_topology();
        let mut g = GuardState::new(id, r.journal_entry()).unwrap();
        r.time.set(2 * SECOND);
        r.fail_at.set(r.writes.get() + 1);
        r.sim.push(SimStep::Partial(disconnected()));
        if let Some(i) = input {
            assert!(matches!(
                r.engine().guard_step(&mut g, i),
                GuardDecision::Wait(SECOND)
            ));
        } else {
            missing(r.engine().recover().unwrap());
        }
        let fresh = fresh(target, r.disk.borrow().clone());
        if let Some(i) = input {
            fresh.time.set(3 * SECOND);
            fresh.engine().guard_step(&mut g, i);
        } else {
            fresh.engine().recover();
        }
        assert!(fresh.applies().is_empty());
        assert_eq!(fresh.sim.current_topology().active().count(), 2);
    }
}

#[test]
fn interrupted_extension_waits_for_a_connected_verdict() {
    for input in [
        None,
        Some(GuardInput::Watch(2 * SECOND)),
        Some(GuardInput::Wait(2 * SECOND)),
        Some(GuardInput::Keep(Duration::ZERO)),
    ] {
        let r = Rig::new();
        let id = r.pending(ApplyMode::Confirm(SECOND));
        let mut g = GuardState::new(id, r.journal_entry()).unwrap();
        r.time.set(2 * SECOND);
        let mut j = r.journal_entry();
        j.state = JournalState::Recovering;
        r.write_journal(&j).unwrap();
        r.sim.push(SimStep::Topology(blank()));
        r.sim.push(SimStep::Pass(Operation::ExtendAll));
        r.sim.push(SimStep::Topology(disconnected()));
        if let Some(i) = input {
            assert!(matches!(
                r.engine().guard_step(&mut g, i),
                GuardDecision::Wait(SECOND)
            ));
        } else {
            missing(r.engine().recover().unwrap());
        }
        assert_eq!(r.journal_entry().state, JournalState::Extending);
        assert!(!r.retired.get());
        r.sim.push(SimStep::Topology(blank()));
        if let Some(i) = input {
            let result = r.engine().guard_step(&mut g, i);
            if matches!(i, GuardInput::Keep(_)) {
                assert!(matches!(
                    result,
                    GuardDecision::Done(Outcome::RecoveryFailed { .. })
                ));
            } else {
                assert!(matches!(result, GuardDecision::Done(_)));
            }
        } else {
            r.engine().recover();
        }
        assert_eq!(r.sim.current_topology().active().count(), 2);
    }
}

#[test]
fn keep_cannot_accept_an_extension() {
    for phase in [
        JournalState::Recovering,
        JournalState::Extending,
        JournalState::Superseded,
    ] {
        let r = Rig::new();
        let id = r.pending(ApplyMode::Confirm(SECOND));
        let mut g = GuardState::new(id, r.journal_entry()).unwrap();
        let mut j = r.journal_entry();
        j.state = phase;
        r.write_journal(&j).unwrap();
        r.sim
            .push(SimStep::Topology(if phase == JournalState::Superseded {
                extended()
            } else {
                blank()
            }));
        assert!(
            matches!(
                r.engine()
                    .guard_step(&mut g, GuardInput::Keep(Duration::ZERO)),
                GuardDecision::Done(Outcome::RecoveryFailed { .. })
            ),
            "{phase:?}"
        );
        assert_eq!(r.sim.current_topology().active().count(), 2);
    }
}

#[test]
fn keep_retries_each_save_read() {
    for at in 1..=3 {
        let r = Rig::new();
        let id = r.pending(ApplyMode::Confirm(SECOND));
        let mut g = GuardState::new(id, r.journal_entry()).unwrap();
        let target = r.sim.current_topology();
        for _ in 1..at {
            r.sim.push(SimStep::Pass(Operation::Topology));
        }
        r.sim.push(SimStep::Topology(disconnected()));
        assert!(
            matches!(
                r.engine()
                    .guard_step(&mut g, GuardInput::Keep(Duration::ZERO)),
                GuardDecision::Wait(SECOND)
            ),
            "read {at}"
        );
        assert!(matches!(
            r.journal_entry().state,
            JournalState::Pending { .. }
        ));
        r.time.set(9 * SECOND);
        r.sim.push(SimStep::Topology(target.clone()));
        assert!(matches!(
            r.engine().guard_step(&mut g, GuardInput::Lost),
            GuardDecision::Done(Outcome::Applied { .. })
        ));
        assert_eq!(r.sim.current_topology(), target);
        assert_eq!(r.applies(), [Persistence::Temporary, Persistence::Save]);
    }
}

#[test]
fn empty_at_each_read_boundary() {
    #[derive(Debug, Clone, Copy)]
    enum Phase {
        Applying,
        Pending,
        Keep,
        Saving,
        Recovering,
        Extending,
        Committing,
    }
    use Phase::*;
    let mut cases = 0;
    // Independent counts include the pre-save check and both apply read-backs.
    for (phase, expected_reads) in [
        (Applying, 1),
        (Pending, 3),
        (Keep, 3),
        (Saving, 5),
        (Recovering, 2),
        (Extending, 2),
        (Committing, 1),
    ] {
        let run = |inject: usize, reconnect: usize| {
            let r = Rig::new();
            let id = r.pending(ApplyMode::Confirm(SECOND));
            let mut g = GuardState::new(id, r.journal_entry()).unwrap();
            let target = r.sim.current_topology();
            let mut j = r.journal_entry();
            j.state = match phase {
                Applying => {
                    j.kind = TransitionKind::Apply;
                    JournalState::Applying
                }
                Recovering => JournalState::Recovering,
                Extending => JournalState::Extending,
                Committing => JournalState::Committing { persisted: true },
                Pending | Keep | Saving => j.state,
            };
            if matches!(phase, Saving) {
                r.remove_journal().unwrap();
                r.sim.push(SimStep::Topology(extended()));
                r.topology().unwrap();
            } else {
                r.write_journal(&j).unwrap();
            }
            r.reads.set(0);
            r.writes.set(0);
            let initial_calls = r.sim.calls().len();
            if inject != 0 {
                for _ in 1..inject {
                    r.sim.push(SimStep::Pass(Operation::Topology));
                }
                r.sim.push(SimStep::Topology(disconnected()));
            }
            let step = |g: &mut GuardState, first: bool| match phase {
                Saving if first => Some(r.switch()),
                Applying | Saving => r.engine().recover(),
                _ => {
                    let input = if matches!(phase, Keep) {
                        GuardInput::Keep(Duration::ZERO)
                    } else {
                        GuardInput::Lost
                    };
                    match r.engine().guard_step(g, input) {
                        GuardDecision::Done(out) => Some(out),
                        GuardDecision::Wait(SECOND) if first => None,
                        GuardDecision::Leave if !first => None,
                        _ => panic!("unexpected poll"),
                    }
                }
            };
            let first = step(&mut g, true);
            let reads = r.reads.get();
            if inject == 0 {
                return reads;
            }
            let context = format!("{phase:?} read {inject} return {reconnect}");
            assert!(reads >= inject, "{context}");
            if matches!(phase, Committing) {
                assert!(matches!(first, Some(Outcome::Applied { .. })));
                assert!(r.retired.get());
            } else {
                if let Some(result) = first {
                    missing(result);
                }
                assert_eq!(
                    r.retired.get(),
                    matches!(phase, Saving) && inject == 2,
                    "{context}"
                );
            }
            assert!(r.sim.current_topology().outputs.is_empty(), "{context}");
            let back = match reconnect {
                0 => extended(),
                1 => blank(),
                _ => {
                    let mut one = extended();
                    one.outputs.remove(0);
                    let active = one.outputs[0].active.as_mut().unwrap();
                    active.position = Position::default();
                    active.primary = true;
                    one
                }
            };
            r.sim.push(SimStep::Topology(back));
            if reconnect == 2 {
                r.sim.push(SimStep::Topology(extended()));
            }
            r.sleep(2 * SECOND);
            let result = if matches!(phase, Committing) {
                r.engine().recover()
            } else {
                step(&mut g, false)
            };
            let t = r.sim.current_topology();
            let full = t.active().count() == t.outputs.len();
            assert!(
                t.active().next().is_some() && (full || t == target),
                "{context}"
            );
            if let Some(Outcome::Applied { observed, .. }) = result {
                assert_eq!(observed.topology.unwrap(), t, "{context}");
                if matches!(phase, Applying | Saving | Committing) && full {
                    assert!(r.sim.calls().contains(&SimCall::ExtendAll), "{context}");
                    assert!(
                        r.journal()
                            .unwrap()
                            .is_none_or(|j| j.state == JournalState::Superseded),
                        "{context}"
                    );
                } else {
                    assert_eq!(t, target, "{context}");
                    assert!(
                        matches!(r.journal_entry().state, JournalState::Committed { .. }),
                        "{context}"
                    );
                }
            }
            let final_layout = r.topology().unwrap();
            assert_eq!(final_layout.outputs.len(), 2, "{context}");
            assert!(
                final_layout == target || final_layout.active().count() == 2,
                "{context}"
            );
            assert!(
                !r.journal().unwrap().is_some_and(|j| j.state.unfinished()),
                "{context}"
            );
            let mut rollback = 0;
            let mut save = 0;
            let mut temporary = 0;
            let mut extensions = 0;
            for call in &r.sim.calls()[initial_calls..] {
                match call {
                    SimCall::Apply(plan, Persistence::Save)
                        if compare(plan, &extended()).is_ok() =>
                    {
                        rollback += 1
                    }
                    SimCall::Apply(plan, Persistence::Save) => {
                        assert!(compare(plan, &target).is_ok(), "{context}");
                        save += 1;
                    }
                    SimCall::Apply(_, Persistence::Temporary) => temporary += 1,
                    SimCall::ExtendAll => extensions += 1,
                    _ => {}
                }
            }
            assert!(rollback <= 1 && save <= 1 && temporary <= 1, "{context}");
            // An unverified extension interrupted by a long absence may resume once.
            assert!(extensions <= 2, "{context}");
            reads
        };
        assert_eq!(run(0, 0), expected_reads, "{phase:?}");
        for at in 1..=expected_reads {
            for back in 0..3 {
                run(at, back);
                cases += 1;
            }
        }
    }
    eprintln!("checked {cases} disconnect and return boundaries");
}

#[test]
fn empty_start_without_journal_is_idle() {
    let r = fresh(disconnected(), Disk::default());
    assert!(r.engine().recover().is_none());
    assert_eq!(r.writes.get(), 0);
}

#[test]
fn empty_start_with_finished_journal_is_idle() {
    let owner = Rig::new();
    owner.switch();
    let r = fresh(disconnected(), owner.disk.borrow().clone());
    assert!(r.engine().recover().is_none());
    assert_eq!(r.writes.get(), 0);
}

#[test]
fn empty_start_with_unfinished_journal_defers() {
    let owner = Rig::new();
    owner.pending(ApplyMode::Temporary(SECOND));
    let r = fresh(disconnected(), owner.disk.borrow().clone());
    missing(r.engine().recover().unwrap());
    assert_eq!(r.journal_entry(), owner.journal_entry());
    assert_eq!(r.writes.get(), 0);
}

#[test]
fn empty_start_preserves_journal_error() {
    let r = fresh(disconnected(), Disk::default());
    let error = StorageError::Io(std::io::ErrorKind::PermissionDenied);
    r.read_error.set(Some(error));
    assert!(matches!(r.engine().recover(), Some(Outcome::Failed {
        cause: TransitionError::Storage(e), ..
    }) if e == error));
}

#[test]
fn empty_start_defers_a_close_remembered_over_a_finished_entry() {
    let r = Rig::new();
    r.switch();
    let original = r.journal_entry();
    r.fail_from.set(Some(1));
    r.cannot_remove.set(true);
    r.sim.push(SimStep::Topology(blank()));
    assert!(matches!(
        r.engine().recover(),
        Some(Outcome::Applied {
            storage_error: Some(StorageError::JournalMayReplay),
            ..
        })
    ));
    assert_eq!(r.journal_entry(), original);
    let next = fresh(disconnected(), r.disk.borrow().clone());
    missing(next.engine().recover().unwrap());
    assert_eq!(next.writes.get(), 0);
    next.sim.push(SimStep::Topology(extended()));
    assert!(next.engine().recover().is_none());
    assert_eq!(next.journal_entry().state, JournalState::Superseded);
}

#[test]
fn each_guard_saves_the_confirmed_target_at_most_once() {
    for peer_first in [false, true] {
        let r = Rig::new();
        let id = r.pending(ApplyMode::Confirm(10 * SECOND));
        let mut guards = [
            GuardState::new(id, r.journal_entry()).unwrap(),
            GuardState::new(id, r.journal_entry()).unwrap(),
        ];
        let target = r.sim.current_topology();
        let keep = GuardInput::Keep(Duration::ZERO);
        let mut saves = [0; 2];
        // Disconnect after each process submits. Either process may be
        // first to get the lock when the confirmed target returns.
        for index in [0, usize::from(peer_first), 0] {
            let before = r.applies().len();
            if saves[index] == 0 {
                r.blink.set(Some((r.reads.get() + 3, 6 * SECOND)));
            }
            let result = r.engine().guard_step(&mut guards[index], keep);
            saves[index] += r.applies().len() - before;
            assert!(saves[index] <= 1, "{saves:?}");
            match result {
                GuardDecision::Done(Outcome::Applied {
                    persisted: true, ..
                }) => break,
                GuardDecision::Wait(SECOND) => r.sleep(SECOND),
                _ => panic!("keep did not resume"),
            }
        }
        assert!(matches!(
            r.journal_entry().state,
            JournalState::Committed { persisted: true }
        ));
        assert_eq!(r.sim.current_topology(), target);
        assert_eq!(saves, [1, usize::from(peer_first)]);
        for call in r.sim.calls() {
            if let SimCall::Apply(plan, Persistence::Save) = call {
                assert!(compare(&plan, &target).is_ok());
            }
        }
    }
}

#[test]
fn live_extension_outage_does_not_replay() {
    let r = Rig {
        directory: Some("live-outage"),
        ..Rig::new()
    };
    r.pending(ApplyMode::Temporary(SECOND));
    r.alive.set(true);
    let mut manual = r.sim.current_topology();
    manual.outputs[0].active.as_mut().unwrap().mode.refresh = RefreshRate::new(100, 1).unwrap();
    let original = r.journal_entry();
    r.journal_error_after.set(Some(1));
    r.cannot_remove.set(true);
    r.fail_from.set(Some(1));
    assert!(matches!(
        r.engine().restore(Restore::Extend),
        Outcome::Applied {
            storage_error: Some(StorageError::JournalMayReplay),
            ..
        }
    ));
    assert!(r.retired.get());
    assert_eq!(original, r.journal_entry());
    let next = Rig {
        directory: r.directory,
        ..fresh(manual.clone(), r.disk.take())
    };
    assert!(next.engine().recover().is_none());
    assert!(next.applies().is_empty());
    assert_eq!(next.sim.current_topology(), manual);
    assert_eq!(next.journal_entry().state, JournalState::Superseded);
}

#[test]
fn finished_guard_reports_journal_even_when_disconnected() {
    use JournalState::*;
    for phase in [
        RolledBack,
        RecoveryFailed,
        Superseded,
        Committed { persisted: true },
        Committing { persisted: true },
    ] {
        for layout in [disconnected(), blank(), extended()] {
            let r = Rig::new();
            let id = r.pending(ApplyMode::Confirm(SECOND));
            let mut g = GuardState::new(id, r.journal_entry()).unwrap();
            let mut j = r.journal_entry();
            j.state = phase;
            r.write_journal(&j).unwrap();
            r.fail_good.set(true);
            r.sim.push(SimStep::Topology(layout));
            let GuardDecision::Done(result) = r.engine().guard_step(&mut g, GuardInput::Lost)
            else {
                panic!("guard held or abandoned {phase:?}")
            };
            assert!(matches!(
                (phase, result),
                (RolledBack, Outcome::RolledBack { .. })
                    | (RecoveryFailed | Superseded, Outcome::RecoveryFailed { .. })
                    | (
                        Committed { .. } | Committing { .. },
                        Outcome::Applied { .. }
                    )
            ));
            assert_eq!(r.now(), Duration::ZERO);
            assert!(!r.sim.calls().contains(&SimCall::ExtendAll));
            assert_eq!(r.applies(), [Persistence::Temporary]);
        }
    }
}

#[test]
fn one_second_blink_does_not_resubmit() {
    for (mode, positions) in [
        (ApplyMode::Permanent, 3..=5),
        (ApplyMode::Temporary(SECOND), 3..=3),
    ] {
        for at in positions {
            let r = Rig::new();
            r.blink.set(Some((at, SECOND)));
            let result = r.engine().apply(&config(), &gaming(), mode);
            assert!(
                matches!(result, Outcome::Applied { .. }),
                "{mode:?} read {at}"
            );
            assert_eq!(r.now(), SECOND);
            if matches!(mode, ApplyMode::Permanent) {
                assert_eq!(r.applies(), [Persistence::Temporary, Persistence::Save]);
            } else {
                assert_eq!(r.applies(), [Persistence::Temporary]);
            }
        }
    }
    for keep in [false, true] {
        for at in 1..=3 {
            let r = Rig::new();
            let id = r.pending(ApplyMode::Confirm(10 * SECOND));
            let mut g = GuardState::new(id, r.journal_entry()).unwrap();
            r.blink.set(Some((r.reads.get() + at, SECOND)));
            let input = if keep {
                GuardInput::Keep(Duration::ZERO)
            } else {
                GuardInput::Lost
            };
            let result = r.engine().guard_step(&mut g, input);
            assert!(
                matches!(
                    (keep, result),
                    (true, GuardDecision::Done(Outcome::Applied { .. }))
                        | (false, GuardDecision::Done(Outcome::RolledBack { .. }))
                ),
                "keep {keep}, read {at}"
            );
            assert_eq!(r.now(), SECOND);
            assert_eq!(r.applies(), [Persistence::Temporary, Persistence::Save]);
        }
    }
    let r = Rig::new();
    r.blink.set(Some((2, SECOND)));
    assert!(matches!(
        r.engine().restore(Restore::Extend),
        Outcome::Applied { .. }
    ));
    assert_eq!(r.now(), SECOND);
    assert_eq!(
        r.sim
            .calls()
            .iter()
            .filter(|c| **c == SimCall::ExtendAll)
            .count(),
        1
    );
}

#[test]
fn blink_time_is_outside_the_verification_budget() {
    let r = Rig::new();
    r.sim.push(wrong());
    r.blink.set(Some((3, 4 * SECOND)));
    assert!(matches!(r.switch(), Outcome::RolledBack { .. }));
    assert_eq!(r.now(), 9 * SECOND);
}

#[test]
fn flapping_has_a_wall_clock_limit() {
    let r = Rig::new();
    r.sim.push(SimStep::Pass(Operation::ExtendAll));
    for _ in 0..15 {
        // Four seconds of disconnection at each verification probe.
        for _ in 0..40 {
            r.sim.push(SimStep::Topology(disconnected()));
        }
        r.sim.push(SimStep::Topology(blank()));
    }
    missing(r.engine().restore(Restore::Extend));
    assert_eq!(r.now(), 30 * SECOND);
    assert_eq!(r.journal_entry().state, JournalState::Extending);
}

#[test]
fn empty_before_submission_preserves_restore_history() {
    for mode in [
        ApplyMode::Permanent,
        ApplyMode::Confirm(8 * SECOND),
        ApplyMode::Temporary(8 * SECOND),
    ] {
        let r = Rig::new();
        assert!(matches!(
            r.engine().apply(&config(), &kvm(), ApplyMode::Permanent),
            Outcome::Applied { .. }
        ));
        let previous = r.sim.current_topology();
        assert!(matches!(r.switch(), Outcome::Applied { .. }));
        let history = r.journal_entry();
        let calls = r.applies();
        r.retired.set(false);
        r.blink.set(Some((r.reads.get() + 2, 180 * SECOND)));
        missing(r.engine().apply(&config(), &kvm(), mode));
        assert_eq!(r.now(), Duration::ZERO);
        assert_eq!(r.applies(), calls);
        assert!(r.retired.get());
        assert_eq!(r.journal_entry(), history);
        r.sleep(180 * SECOND);
        assert!(r.engine().recover().is_none());
        assert!(matches!(
            r.engine().restore(Restore::Previous),
            Outcome::Applied { .. }
        ));
        assert_eq!(r.sim.current_topology(), previous);
    }
}

#[test]
fn interrupted_save_checks_submitted_rotation() {
    for seconds in [4, 6] {
        let r = Rig::new();
        assert!(matches!(r.switch(), Outcome::Applied { .. }));
        let previous = r.sim.current_topology();
        let Outcome::Applied {
            pending: Some(id), ..
        } = r
            .engine()
            .apply(&config(), &kvm(), ApplyMode::Confirm(30 * SECOND))
        else {
            panic!()
        };
        let mut g = GuardState::new(id, r.journal_entry()).unwrap();
        let mut back = r.sim.current_topology();
        let prefs = back.outputs[1]
            .active
            .as_mut()
            .unwrap()
            .preferences
            .as_mut()
            .unwrap();
        assert_eq!(prefs.rotation, Rotation::Identity);
        prefs.rotation = Rotation::Clockwise180;
        r.sim.push(SimStep::Pass(Operation::Apply));
        r.blink.set(Some((r.reads.get() + 3, seconds * SECOND)));
        r.sim.push(SimStep::Topology(back));
        let mut result = r.engine().guard_step(&mut g, GuardInput::Keep(r.now()));
        if let GuardDecision::Wait(delay) = result {
            r.sleep(delay);
            result = r.engine().guard_step(&mut g, GuardInput::Wait(r.now()));
        }
        assert!(
            matches!(result, GuardDecision::Done(Outcome::RolledBack { .. })),
            "{seconds}s"
        );
        assert_eq!(r.sim.current_topology(), previous);
        assert_eq!(
            r.known_good().unwrap(),
            Some(Snapshot::capture(&previous).unwrap())
        );
    }
}

#[test]
fn keep_shares_five_connected_seconds_across_checks() {
    for (fail_at, paused) in [(2, false), (3, false), (3, true)] {
        let r = Rig::new();
        let id = r.pending(ApplyMode::Confirm(SECOND));
        let mut g = GuardState::new(id, r.journal_entry()).unwrap();
        // Nine retries use the full five seconds before the first matching read.
        for _ in 0..9 {
            r.sim.push(fail(Operation::Topology));
        }
        for _ in 1..fail_at {
            r.sim.push(SimStep::Pass(Operation::Topology));
        }
        if paused {
            r.blink.set(Some((r.reads.get() + 9 + fail_at, 6 * SECOND)));
            // The first read after a long pause checks for reconnection.
            r.sim.push(SimStep::Pass(Operation::Topology));
        }
        r.sim.push(fail(Operation::Topology));
        let mut result = r
            .engine()
            .guard_step(&mut g, GuardInput::Keep(Duration::ZERO));
        if paused {
            assert!(matches!(result, GuardDecision::Wait(SECOND)));
            r.sleep(SECOND);
            result = r.engine().guard_step(&mut g, GuardInput::Wait(r.now()));
        }
        assert_eq!(r.now(), if paused { 11 * SECOND } else { 5 * SECOND });
        assert!(matches!(
            result,
            GuardDecision::Done(Outcome::RolledBack { .. })
        ));
    }
}

fn pending_kvm() -> (Rig, Journal) {
    let r = Rig::new();
    assert!(matches!(r.switch(), Outcome::Applied { .. }));
    r.trace.replace(Some(vec![]));
    assert!(matches!(
        r.engine()
            .apply(&config(), &kvm(), ApplyMode::Confirm(30 * SECOND)),
        Outcome::Applied {
            pending: Some(_),
            ..
        }
    ));
    let handshake = r
        .trace
        .take()
        .unwrap()
        .into_iter()
        .filter_map(|(_, d)| d.journal)
        .find(|j| j.state.unfinished())
        .unwrap();
    (r, handshake)
}

#[test]
fn pending_replacement_survives_interruption() {
    let (r, handshake) = pending_kvm();
    let live = r.sim.current_topology();
    let mut expected = handshake.clone();
    expected.target = Snapshot::capture(&live).unwrap();
    assert_ne!(expected, handshake);
    assert_eq!(r.journal_entry(), expected);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../../target/issue-22-crash-{}",
        std::process::id()
    ));
    let store = FileStorage::new(dir.clone());
    std::fs::create_dir(&dir).unwrap();
    // Generated by baa2014's engine and FileStorage using the same two
    // switches as pending_kvm. Only the random transition id differs.
    let bytes = include_bytes!("fixtures/baa2014-pending.json");
    std::fs::write(dir.join("journal.json"), bytes).unwrap();
    let legacy = store.journal().unwrap().unwrap();
    let mut original = handshake;
    original.id = legacy.id;
    assert_eq!(legacy, original);
    expected.id = legacy.id;
    for moment in ["before", "during", "after"] {
        for guard in [false, true] {
            std::fs::write(dir.join("journal.json"), bytes).unwrap();
            // The replacement is written to a sibling before the rename.
            match moment {
                "during" => std::fs::write(dir.join("journal.json.1.tmp"), b"{").unwrap(),
                "after" => store.write_journal(&expected).unwrap(),
                _ => {}
            }
            let entry = store.journal().unwrap().unwrap();
            assert_eq!(
                &entry,
                if moment == "after" {
                    &expected
                } else {
                    &legacy
                }
            );
            let restart = fresh(live.clone(), Disk::default());
            let mut engine = restart.engine();
            engine.storage = &store;
            if guard {
                let mut g = GuardState::new(legacy.id, legacy.clone()).unwrap();
                assert!(
                    matches!(
                        engine.guard_step(&mut g, GuardInput::Lost),
                        GuardDecision::Done(Outcome::RolledBack { .. })
                    ),
                    "{moment}"
                );
            } else {
                assert!(
                    matches!(engine.recover(), Some(Outcome::RolledBack { .. })),
                    "{moment}"
                );
            }
            assert_eq!(
                Snapshot::capture(&restart.sim.current_topology()).unwrap(),
                legacy.previous
            );
            assert_eq!(
                store.journal().unwrap().unwrap().state,
                JournalState::RolledBack
            );
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn failed_verified_target_write_reports_storage_and_restores() {
    for mode in [ApplyMode::Temporary(SECOND), ApplyMode::Confirm(SECOND)] {
        let r = Rig::new();
        r.fail_at.set(2);
        assert!(matches!(
            r.engine().apply(&config(), &gaming(), mode),
            Outcome::RolledBack {
                cause: TransitionError::Storage(StorageError::Io(std::io::ErrorKind::StorageFull)),
                ..
            }
        ));
        previous(&r);
        assert!(r.retired.get());
        assert_eq!(r.now(), Duration::ZERO);
    }
}

#[test]
fn peer_rejects_rotated_return_after_interrupted_save() {
    let (r, handshake) = pending_kvm();
    let mut first = GuardState::new(handshake.id, handshake.clone()).unwrap();
    let mut peer = GuardState::new(handshake.id, handshake.clone()).unwrap();
    let mut back = r.sim.current_topology();
    back.outputs[1]
        .active
        .as_mut()
        .unwrap()
        .preferences
        .as_mut()
        .unwrap()
        .rotation = Rotation::Clockwise180;
    let keep = GuardInput::Keep(r.now());
    r.blink.set(Some((r.reads.get() + 3, 6 * SECOND)));
    assert!(matches!(
        r.engine().guard_step(&mut first, keep),
        GuardDecision::Wait(SECOND)
    ));
    r.sleep(SECOND);
    r.sim.push(SimStep::Topology(back));
    assert!(matches!(
        r.engine().guard_step(&mut peer, keep),
        GuardDecision::Done(Outcome::RolledBack { .. })
    ));
    assert_eq!(
        Snapshot::capture(&r.sim.current_topology()).unwrap(),
        handshake.previous
    );
}

#[test]
fn completed_extension_closes_without_another_driver_call() {
    for guarding in [false, true] {
        let r = Rig::new();
        let id = r.pending(ApplyMode::Confirm(SECOND));
        let mut guard = r.guard(id);
        let mut j = r.journal_entry();
        j.state = JournalState::Extending;
        r.write_journal(&j).unwrap();
        r.sim.push(SimStep::Topology(extended()));
        if guarding {
            assert!(matches!(
                r.engine().guard_step(&mut guard, GuardInput::Lost),
                GuardDecision::Done(Outcome::RecoveryFailed {
                    cause: TransitionError::Interrupted,
                    ..
                })
            ));
        } else {
            assert!(r.engine().recover().is_none());
        }
        assert!(!r.sim.calls().contains(&SimCall::ExtendAll));
        assert_eq!(r.journal_entry().state, JournalState::Superseded);
    }
}

#[test]
fn dark_desktop_takes_priority_over_interrupted_rollback() {
    for guarding in [false, true] {
        let r = Rig::new();
        let id = r.pending(ApplyMode::Confirm(SECOND));
        let mut guard = r.guard(id);
        let mut j = r.journal_entry();
        j.state = JournalState::Recovering;
        r.write_journal(&j).unwrap();
        r.sim.push(SimStep::Topology(blank()));
        r.trace.replace(Some(vec![]));
        if guarding {
            assert!(matches!(
                r.engine().guard_step(&mut guard, GuardInput::Lost),
                GuardDecision::Done(Outcome::RecoveryFailed { .. })
            ));
        } else {
            assert!(matches!(
                r.engine().recover(),
                Some(Outcome::Applied { .. })
            ));
        }
        let trace = r.trace.take().unwrap();
        let before_extension = trace
            .windows(2)
            .position(|pair| {
                pair[0].0.active().next().is_none() && pair[1].0.active().next().is_some()
            })
            .unwrap();
        assert_eq!(
            trace[before_extension].1.journal.as_ref().unwrap().state,
            JournalState::Extending
        );
        assert_eq!(r.journal_entry().state, JournalState::Superseded);
    }
}

#[derive(Clone, Copy, Debug)]
enum ReturnAt {
    Keep,
    Preflight,
    ReadBack,
    Resumed,
    Peer,
}

fn return_during_keep(r: &Rig, id: TransitionId, at: ReturnAt, back: Topology) -> GuardDecision {
    let mut guard = r.guard(id);
    let keep = GuardInput::Keep(r.now());
    match at {
        ReturnAt::Keep => {}
        ReturnAt::Preflight => r.sim.push(SimStep::Pass(Operation::Topology)),
        ReturnAt::ReadBack => r.sim.push(SimStep::Pass(Operation::Apply)),
        ReturnAt::Resumed | ReturnAt::Peer => {
            r.blink.set(Some((r.reads.get() + 3, 6 * SECOND)));
            assert!(matches!(
                r.engine().guard_step(&mut guard, keep),
                GuardDecision::Wait(SECOND)
            ));
            if matches!(at, ReturnAt::Peer) {
                guard = r.guard(id);
            }
            r.sleep(SECOND);
        }
    }
    r.sim.push(SimStep::Topology(back));
    r.engine().guard_step(&mut guard, keep)
}

fn check_return(at: ReturnAt, rate: &str, late_path: bool, accepted: bool) {
    let mut initial = extended();
    if late_path {
        initial.outputs[0].identity.device_path = None;
        initial.outputs[0].active = None;
        let hdmi = initial.outputs[1].active.as_mut().unwrap();
        hdmi.primary = true;
        hdmi.position = Position::default();
    }
    let r = fresh(initial.clone(), Disk::default());
    let mut verified = extended();
    verified.outputs[1].active = None;
    let state = verified.outputs[0].active.as_mut().unwrap();
    state.mode.refresh = "144.009".parse().unwrap();
    state.timing = Some(Timing::try_from("v1:verified".to_owned()).unwrap());
    state.preferences.as_mut().unwrap().scaling = Scaling::Centered;
    r.sim.push(SimStep::Partial(verified.clone()));
    let id = r.pending(ApplyMode::Confirm(30 * SECOND));
    let pending = r.journal_entry().target;
    let mut back = verified;
    back.outputs[0].active.as_mut().unwrap().mode.refresh = rate.parse().unwrap();
    if late_path {
        back.outputs[0].identity.device_path = None;
    }
    let result = return_during_keep(&r, id, at, back);
    if accepted {
        assert!(
            matches!(
                result,
                GuardDecision::Done(Outcome::Applied {
                    persisted: true,
                    ..
                })
            ),
            "{at:?} {rate}"
        );
        assert_eq!(
            r.known_good().unwrap(),
            Some(Snapshot::capture(&r.sim.current_topology()).unwrap())
        );
    } else {
        assert!(
            matches!(result, GuardDecision::Done(Outcome::RolledBack { .. })),
            "{at:?} {rate}"
        );
        assert_eq!(r.sim.current_topology(), initial);
    }
    let mut expected = extended();
    expected.outputs[1].active = None;
    if late_path {
        expected.outputs[0].identity.device_path = None;
        expected.outputs[0]
            .active
            .as_mut()
            .unwrap()
            .preferences
            .as_mut()
            .unwrap()
            .scaling = Scaling::Centered;
    }
    assert_eq!(pending, Snapshot::capture(&expected).unwrap());
}

const RETURNS: [ReturnAt; 5] = [
    ReturnAt::Keep,
    ReturnAt::Preflight,
    ReturnAt::ReadBack,
    ReturnAt::Resumed,
    ReturnAt::Peer,
];

#[test]
fn keep_accepts_opposite_edges_of_requested_refresh_tolerance() {
    for at in RETURNS {
        check_return(at, "143.991", false, true);
    }
}

#[test]
fn keep_rejects_refresh_drift_beyond_request() {
    for at in RETURNS {
        check_return(at, "144.018", false, false);
    }
}

#[test]
fn keep_does_not_require_a_path_first_seen_on_activation() {
    for at in RETURNS {
        check_return(at, "144.009", true, true);
    }
}

fn traced_identity_rig(t: Topology, disk: Disk) -> Rig {
    let r = fresh(t, disk);
    r.identity_writes.replace(Some(vec![]));
    r
}

// Check outside the engine's panic handler, including intermediate recovery entries.
fn check_identity_journals(r: &Rig) {
    let entries = r.identity_writes.take().unwrap();
    assert!(!entries.is_empty());
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../../target/issue-32-{:?}-{}",
        std::thread::current().id(),
        std::process::id()
    ));
    std::fs::create_dir(&dir).unwrap();
    let store = FileStorage::new(dir.clone());
    let results: Vec<_> = entries
        .iter()
        .map(|j| {
            store.write_journal(j).unwrap();
            store.inspect_journal()
        })
        .collect();
    std::fs::remove_dir_all(dir).unwrap();
    for (j, result) in entries.into_iter().zip(results) {
        assert_eq!(result, Ok(Some(j)));
    }
}

fn inactive_dp(reveal_id: bool) -> (Config, Topology) {
    let mut c = config();
    c.displays.get_mut("direct_dp").unwrap().hardware_id = None;
    let mut initial = extended();
    let dp = &mut initial.outputs[0];
    dp.active = None;
    dp.identity.device_path = None;
    if reveal_id {
        dp.identity.hardware_id = None;
    }
    let hdmi = initial.outputs[1].active.as_mut().unwrap();
    hdmi.primary = true;
    hdmi.position = Position::default();
    (c, initial)
}

fn activate_dp(
    mode: ApplyMode,
    reveal_id: bool,
    preferences: Option<Preferences>,
) -> (Rig, TransitionId) {
    let (c, initial) = inactive_dp(reveal_id);
    let mut live = extended();
    live.outputs[0].identity.device_path = None;
    live.outputs[0].active.as_mut().unwrap().preferences = preferences;
    live.outputs[1].active = None;
    live.outputs.reverse();
    let r = traced_identity_rig(initial.clone(), Disk::default());
    r.sim.push(SimStep::Partial(live));
    let out = r.engine().apply(&c, &gaming(), mode);
    let Outcome::Applied {
        pending: Some(id), ..
    } = out
    else {
        panic!("activation did not stay pending: {out:?}");
    };
    let j = r.journal_entry();
    if !matches!(mode, ApplyMode::Confirm(_)) || !reveal_id {
        assert_eq!(j.target.outputs[0].identity, initial.outputs[0].identity);
    }
    assert_eq!(j.previous, Snapshot::capture(&initial).unwrap());
    assert_eq!(r.applies(), [Persistence::Temporary]);
    (r, id)
}

#[test]
fn temporary_allows_hardware_id_revealed_on_activation() {
    let prefs = Preferences {
        rotation: Rotation::Clockwise180,
        ..Preferences::default()
    };
    let (r, _) = activate_dp(ApplyMode::Temporary(30 * SECOND), true, Some(prefs));
    let SnapshotState::Active(dp) = &r.journal_entry().target.outputs[0].state else {
        panic!()
    };
    assert_eq!(dp.preferences, Some(prefs));
    check_identity_journals(&r);
}

fn late_identity() -> (Rig, TransitionId) {
    activate_dp(
        ApplyMode::Confirm(30 * SECOND),
        true,
        Some(Preferences::default()),
    )
}

#[test]
fn late_identity_keep() {
    for at in RETURNS {
        let (r, id) = late_identity();
        let live = r.sim.current_topology();
        let result = return_during_keep(&r, id, at, live.clone());
        check_identity_journals(&r);
        assert!(
            matches!(
                result,
                GuardDecision::Done(Outcome::Applied {
                    persisted: true,
                    ..
                })
            ),
            "{at:?}"
        );
        // ADR 0002 rule 27 allows a peer to save again after prolonged absence.
        let mut expected = vec![Persistence::Temporary, Persistence::Save];
        if matches!(at, ReturnAt::Peer) {
            expected.push(Persistence::Save);
        }
        assert_eq!(r.applies(), expected, "{at:?}");
        assert_eq!(
            r.known_good().unwrap(),
            Some(Snapshot::capture(&live).unwrap())
        );
    }
}

#[test]
fn late_identity_rejects_replacement() {
    for at in RETURNS {
        let (r, id) = late_identity();
        let mut back = r.sim.current_topology();
        back.outputs[1].identity.hardware_id = Some("XYZ9999".into());
        let result = return_during_keep(&r, id, at, back);
        check_identity_journals(&r);
        assert!(
            matches!(result, GuardDecision::Done(Outcome::RecoveryFailed { .. })),
            "{at:?}"
        );
        assert!(r.sim.calls().contains(&SimCall::ExtendAll));
        assert_eq!(r.known_good().unwrap(), None);
    }
}

#[test]
fn late_identity_legacy_journal_and_restart() {
    let (r, id) = late_identity();
    check_identity_journals(&r);
    assert_eq!(r.writes.get(), 2);
    let current = r.journal_entry();
    let live = r.sim.current_topology();
    assert_eq!(current.target.outputs[0].identity, live.outputs[1].identity);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../target/issue-32-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    // Written by 11bc376 using late_identity(), before learning the hardware ID.
    std::fs::write(
        dir.join("journal.json"),
        include_bytes!("fixtures/11bc376-pending.json"),
    )
    .unwrap();
    let mut old = FileStorage::new(dir.clone()).journal().unwrap().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    old.id = id;
    let mut expected = current.clone();
    expected.target.outputs[0].identity.hardware_id = None;
    assert_eq!(old, expected);
    assert_eq!(old.target.resolve(&live), Err(PlanError::SnapshotMissing));
    for entry in [old, current] {
        let restart = traced_identity_rig(
            live.clone(),
            Disk {
                journal: Some(entry),
                good: None,
            },
        );
        assert!(matches!(
            restart.engine().recover(),
            Some(Outcome::RecoveryFailed { .. })
        ));
        check_identity_journals(&restart);
        assert!(restart.sim.calls().contains(&SimCall::ExtendAll));
        assert_eq!(restart.known_good().unwrap(), None);
    }
}

fn check_twin_takeover(peer: bool) {
    let (c, initial) = inactive_dp(true);
    let r = traced_identity_rig(initial.clone(), Disk::default());
    let mut verified = extended();
    verified.outputs[0].identity.device_path = None;
    verified.outputs[1].active = None;
    let mut twin = verified.outputs[0].clone();
    twin.key = OutputKey::new(2, 0);
    twin.active = None;
    verified.outputs.push(twin);
    r.sim.push(SimStep::Partial(verified.clone()));
    r.sim.push(SimStep::Pass(Operation::Topology));
    // The next read is either rollback or, on the buggy engine, Keep.
    let mut swapped = verified;
    swapped.outputs[2].active = swapped.outputs[0].active.take();
    swapped.outputs[2].identity.hardware_id = None;
    r.sim.push(SimStep::Topology(swapped));

    let out = r
        .engine()
        .apply(&c, &gaming(), ApplyMode::Confirm(30 * SECOND));
    let handshake = r.identity_writes.borrow().as_ref().unwrap()[0].clone();
    // Exercise a stale Keep even though a failed apply must never offer it.
    let mut foreground = GuardState::new(handshake.id, handshake.clone()).unwrap();
    let mut watchdog = GuardState::new(handshake.id, handshake.clone()).unwrap();
    let keep = GuardInput::Keep(r.now());
    let decision = if peer {
        r.busy.set(true);
        assert!(matches!(
            r.engine().guard_step(&mut foreground, keep),
            GuardDecision::Wait(_)
        ));
        r.busy.set(false);
        r.engine().guard_step(&mut watchdog, keep)
    } else {
        r.engine().guard_step(&mut foreground, keep)
    };
    check_identity_journals(&r);
    let saved: Vec<_> = r
        .sim
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            SimCall::Apply(p, Persistence::Save) => Some(p),
            _ => None,
        })
        .collect();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].outputs().len(), 1);
    assert_eq!(saved[0].outputs()[0].key, initial.outputs[1].key);
    assert_eq!(r.now(), Duration::ZERO);
    assert!(
        matches!(
            out,
            Outcome::RolledBack {
                cause: TransitionError::Plan(PlanError::SnapshotAmbiguous),
                ..
            }
        ),
        "{out:?}"
    );
    assert!(matches!(
        decision,
        GuardDecision::Done(Outcome::RolledBack { .. })
    ));
    assert_eq!(r.journal_entry().target, handshake.target);
    assert_eq!(r.journal_entry().state, JournalState::RolledBack);
    assert_eq!(r.known_good().unwrap(), None);
    let restored = r.sim.current_topology();
    assert!(compare(&handshake.previous.resolve(&restored).unwrap(), &restored).is_ok());
    assert_eq!(restored.outputs[1], initial.outputs[1]);
    assert!(!r.sim.calls().contains(&SimCall::ExtendAll));
}

#[test]
fn late_identity_twin_cannot_take_over_foreground_keep() {
    check_twin_takeover(false);
}

#[test]
fn late_identity_twin_cannot_take_over_peer_keep() {
    check_twin_takeover(true);
}

fn check_identity_collision(still_connected: bool) {
    let (mut c, mut initial) = inactive_dp(true);
    c.displays.get_mut("direct_dp").unwrap().technology = Some(Technology::Unknown);
    initial.outputs[0].identity.technology = Technology::Unknown;
    let mut live = extended();
    live.outputs[0].identity.device_path = None;
    live.outputs[1].active = None;
    let mut twin = live.outputs[0].clone();
    twin.identity.device_path = Some("fixture-twin".into());
    twin.key = OutputKey::new(1, 2);
    twin.active = None;
    initial.outputs.push(twin.clone());
    if still_connected {
        live.outputs.push(twin);
    }
    let r = traced_identity_rig(initial.clone(), Disk::default());
    r.sim.push(SimStep::Partial(live));
    let out = r
        .engine()
        .apply(&c, &gaming(), ApplyMode::Confirm(30 * SECOND));
    let handshake = r.identity_writes.borrow().as_ref().unwrap()[0].clone();
    check_identity_journals(&r);
    // The active output still reports the new model, so the strict previous
    // snapshot cannot authorize switching it off. Recovery must extend.
    let Outcome::RecoveryFailed {
        cause: TransitionError::Plan(error),
        ..
    } = out
    else {
        panic!("{out:?}");
    };
    assert_eq!(error, PlanError::SnapshotAmbiguous);
    assert!(error.to_string().contains("cannot be told apart"));
    assert_eq!(r.journal_entry().target, handshake.target);
    assert_eq!(
        r.journal_entry().previous,
        Snapshot::capture(&initial).unwrap()
    );
    assert_eq!(r.journal_entry().state, JournalState::RecoveryFailed);
    assert!(r.sim.calls().contains(&SimCall::ExtendAll));
    assert_eq!(r.known_good().unwrap(), None);
}

#[test]
fn late_identity_collision_with_vanished_output() {
    check_identity_collision(false);
}

#[test]
fn late_identity_collision_with_connected_output() {
    check_identity_collision(true);
}

#[test]
fn late_identity_requires_unique_same_key_at_verification() {
    for case in ["adapter", "target", "conflict", "ambiguous", "late_path"] {
        let (c, mut initial) = inactive_dp(true);
        let mut live = extended();
        live.outputs[1].active = None;
        match case {
            "adapter" => live.outputs[0].key = OutputKey::new(2, 0),
            "target" => live.outputs[0].key = OutputKey::new(1, 2),
            "conflict" => live.outputs[0].identity.connector_instance = Some(2),
            "ambiguous" => {
                let mut twin = live.outputs[0].clone();
                twin.active = None;
                twin.key = OutputKey::new(2, 0);
                twin.identity.device_path = None;
                live.outputs.push(twin);
            }
            "late_path" => initial.outputs[0].identity.adapter_path = None,
            _ => unreachable!(),
        }
        let r = traced_identity_rig(initial, Disk::default());
        r.sim.push(SimStep::Partial(live.clone()));
        let result = r
            .engine()
            .apply(&c, &gaming(), ApplyMode::Confirm(30 * SECOND));
        if case == "late_path" {
            let Outcome::Applied {
                pending: Some(id), ..
            } = result
            else {
                panic!("{result:?}")
            };
            live.outputs[0].identity.device_path = None;
            live.outputs[0].key = OutputKey::new(2, 2);
            assert!(matches!(
                return_during_keep(&r, id, ReturnAt::Keep, live),
                GuardDecision::Done(Outcome::Applied {
                    persisted: true,
                    ..
                })
            ));
        } else {
            assert!(
                matches!(
                    result,
                    Outcome::RecoveryFailed { .. } | Outcome::RolledBack { .. }
                ),
                "{case} {result:?}"
            );
            assert_eq!(r.known_good().unwrap(), None);
        }
        check_identity_journals(&r);
    }
}

#[test]
fn late_identity_never_learned_for_previously_active_output() {
    let mut initial = extended();
    initial.outputs[0].identity.hardware_id = None;
    initial.outputs[0].identity.device_path = None;
    let mut c = config();
    c.displays.get_mut("direct_dp").unwrap().hardware_id = None;
    let mut live = extended();
    live.outputs[1].active = None;
    let r = traced_identity_rig(initial.clone(), Disk::default());
    r.sim.push(SimStep::Partial(live));
    assert!(matches!(
        r.engine()
            .apply(&c, &gaming(), ApplyMode::Confirm(30 * SECOND)),
        Outcome::Applied {
            pending: Some(_),
            ..
        }
    ));
    check_identity_journals(&r);
    assert_eq!(
        r.journal_entry().target.outputs[0].identity,
        initial.outputs[0].identity
    );
}

#[test]
fn unreported_preferences_remain_unknown_after_verification() {
    for mode in [
        ApplyMode::Temporary(30 * SECOND),
        ApplyMode::Confirm(30 * SECOND),
    ] {
        let (r, id) = activate_dp(mode, false, None);
        let SnapshotState::Active(dp) = &r.journal_entry().target.outputs[0].state else {
            panic!()
        };
        assert_eq!(dp.preferences, None);
        if matches!(mode, ApplyMode::Confirm(_)) {
            // As before, a keep still requires a complete reading before saving.
            assert!(matches!(
                r.step(id, GuardInput::Keep(r.now())),
                GuardDecision::Done(Outcome::RolledBack {
                    cause: TransitionError::Plan(PlanError::Invalid(_)),
                    ..
                })
            ));
            assert_eq!(r.applies(), [Persistence::Temporary, Persistence::Save]);
        }
        check_identity_journals(&r);
    }
}

fn custom_desktop() -> Topology {
    let mut t = extended();
    t.outputs[0]
        .active
        .as_mut()
        .unwrap()
        .preferences
        .as_mut()
        .unwrap()
        .scaling = Scaling::Custom;
    t
}

#[test]
fn custom_switch_and_confirmation_warn_without_rollback() {
    for confirm in [false, true] {
        let r = fresh(custom_desktop(), Disk::default());
        let mut adjusted = extended();
        adjusted.outputs[1].active = None;
        r.sim.push(SimStep::Partial(adjusted));
        let result = if confirm {
            let id = r.pending(ApplyMode::Confirm(SECOND));
            let mut peer = r.guard(id);
            let GuardDecision::Done(outcome) = r.step(id, GuardInput::Keep(r.now())) else {
                panic!()
            };
            let GuardDecision::Done(other) = r.engine().guard_step(&mut peer, GuardInput::Lost)
            else {
                panic!()
            };
            assert_eq!(other.scaling_warning(), Some(ScalingWarning::Lost));
            outcome
        } else {
            r.switch()
        };
        assert!(matches!(
            result,
            Outcome::Applied {
                persisted: true,
                ..
            }
        ));
        assert_eq!(result.scaling_warning(), Some(ScalingWarning::Lost));
        assert_eq!(r.applies(), [Persistence::Temporary, Persistence::Save]);
        assert_eq!(
            r.disk.borrow().good,
            Some(Snapshot::capture(&r.sim.current_topology()).unwrap())
        );
    }
}

#[test]
fn custom_rollback_and_restore_warn_without_extending() {
    for rollback in [false, true] {
        let r = fresh(custom_desktop(), Disk::default());
        let result = if rollback {
            let id = r.pending(ApplyMode::Temporary(SECOND));
            r.sim.push(SimStep::Partial(extended()));
            let GuardDecision::Done(outcome) = r.step(id, GuardInput::Cancel) else {
                panic!()
            };
            assert!(matches!(outcome, Outcome::RolledBack { .. }));
            outcome
        } else {
            assert_eq!(r.switch().scaling_warning(), None);
            r.sim.push(SimStep::Partial(extended()));
            let outcome = r.engine().restore(Restore::Previous);
            assert!(matches!(outcome, Outcome::Applied { .. }));
            outcome
        };
        assert_eq!(result.scaling_warning(), Some(ScalingWarning::Lost));
        assert!(
            !r.sim
                .calls()
                .iter()
                .any(|c| matches!(c, SimCall::ExtendAll))
        );
    }
}

#[test]
fn custom_observed_only_during_activation_warns_if_save_changes_it() {
    let r = Rig::new();
    let mut trial = custom_desktop();
    trial.outputs[1].active = None;
    r.sim.push(SimStep::Partial(trial));
    let mut saved = extended();
    saved.outputs[1].active = None;
    r.sim.push(SimStep::Partial(saved));
    assert_eq!(r.switch().scaling_warning(), Some(ScalingWarning::Lost));
}

#[test]
fn older_ordinary_capture_warns_when_reactivating_a_recently_custom_output() {
    let r = fresh(custom_desktop(), Disk::default());
    let off = r.engine().apply(&config(), &kvm(), ApplyMode::Permanent);
    assert_eq!(off.scaling_warning(), None);
    let mut c = config();
    let entry = &mut c.profiles.get_mut(&gaming()).unwrap().on[0];
    entry.timing = Some((
        entry.mode,
        Timing::try_from("v1:ordinary".to_owned()).unwrap(),
    ));
    let mut adjusted = extended();
    adjusted.outputs[1].active = None;
    r.sim.push(SimStep::Partial(adjusted));
    let outcome = r.engine().apply(&c, &gaming(), ApplyMode::Permanent);
    assert!(matches!(outcome, Outcome::Applied { .. }));
    assert_eq!(outcome.scaling_warning(), Some(ScalingWarning::Lost));
}
