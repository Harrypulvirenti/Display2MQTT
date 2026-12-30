use crate::*;
use TransitionError as Error;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

/// Monotonic time on a common origin shared with the watchdog.
pub trait Clock {
    fn now(&self) -> Duration;
    fn sleep(&self, d: Duration);
}
pub trait TransitionLock {
    type Guard<'a>
    where
        Self: 'a;
    fn acquire(&self) -> Result<Self::Guard<'_>, TransitionError>;
}
pub trait Watchdog {
    /// Disarm this guard independently of journal readability, under the transition lock.
    fn retire(&self);
    /// A retired slot is still occupied until both guards release it.
    fn ensure_idle(&self) -> Result<(), TransitionError>;
    /// Explicit retirement is distinct from death or a failed liveness probe.
    fn retired(&self) -> bool {
        false
    }
    /// Wait for the child to read its pending entry and signal readiness.
    /// The caller still holds the display lock during this handshake.
    fn start_ready(&self, id: TransitionId) -> bool;
}
#[derive(Debug, Clone, Copy)]
pub enum ApplyMode {
    Permanent,
    Temporary(Duration),
    Confirm(Duration),
}
#[derive(Debug, Clone, Copy)]
pub enum Restore {
    Previous,
    KnownGood,
    Extend,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransitionError {
    Busy,
    LockUnavailable,
    Session(SessionState),
    Backend(BackendError),
    Plan(PlanError),
    Storage(StorageError),
    MissingSnapshot,
    Changed,
    Mismatch,
    Panicked,
    WatchdogUnavailable,
    Expired,
    Interrupted,
    Unfinished,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalingWarning {
    Lost,
    EditedMode,
}

#[derive(Debug)]
pub struct Observation {
    pub scaling_warning: Option<ScalingWarning>,
    pub topology: Result<Topology, BackendError>,
    pub duration: Duration,
}
#[derive(Debug)]
pub enum Outcome {
    NoChange(Observation),
    Applied {
        observed: Observation,
        persisted: bool,
        pending: Option<TransitionId>,
        storage_error: Option<StorageError>,
    },
    RolledBack {
        observed: Observation,
        cause: TransitionError,
    },
    Failed {
        duration: Duration,
        cause: TransitionError,
    },
    RecoveryFailed {
        observed: Observation,
        cause: TransitionError,
    },
}
impl Observation {
    fn check_scaling(mut self, before: &Snapshot) -> Self {
        if self.topology.as_ref().is_ok_and(|t| before.lost_custom(t)) {
            self.scaling_warning = Some(ScalingWarning::Lost);
        }
        self
    }
}
impl Outcome {
    pub fn scaling_warning(&self) -> Option<ScalingWarning> {
        match self {
            Self::NoChange(o)
            | Self::Applied { observed: o, .. }
            | Self::RolledBack { observed: o, .. }
            | Self::RecoveryFailed { observed: o, .. } => o.scaling_warning,
            Self::Failed { .. } => None,
        }
    }
}

#[derive(Default)]
struct KeepState {
    saved: Option<bool>,
    spent: Duration,
}

/// Both processes start with the pending entry read during the handshake.
/// Only locked reads replace this fallback.
pub struct GuardState {
    last: Journal,
    due: Duration,
    lost: Option<Duration>,
    timely_keep: bool,
    keep: KeepState,
    waiting_for_display: bool,
    unreadable_since: Option<Duration>,
}
impl GuardState {
    pub fn new(owner: TransitionId, last: Journal) -> Option<Self> {
        let JournalState::Pending { deadline } = last.state else {
            return None;
        };
        (last.id == owner).then_some(Self {
            last,
            due: deadline,
            lost: None,
            timely_keep: false,
            keep: KeepState::default(),
            waiting_for_display: false,
            unreadable_since: None,
        })
    }
    pub fn deadline(&self) -> Duration {
        self.due
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GuardInput {
    /// Watchdog with a living foreground process. Engine time before checking for input.
    Watch(Duration),
    /// Foreground with no input yet. Engine time before checking for input.
    Wait(Duration),
    /// The peer has exited.
    Lost,
    Cancel,
    /// Time of receiving the complete line, on the engine clock.
    Keep(Duration),
}
impl JournalState {
    pub fn unfinished(self) -> bool {
        matches!(
            self,
            Self::Applying | Self::Pending { .. } | Self::Recovering | Self::Extending
        )
    }
}
pub enum GuardDecision {
    Wait(Duration),
    Leave,
    Done(Outcome),
}

pub struct TransitionEngine<'a, L> {
    pub backend: &'a dyn DisplayBackend,
    pub clock: &'a dyn Clock,
    pub lock: &'a L,
    pub storage: &'a dyn Storage,
    pub watchdog: &'a dyn Watchdog,
}
impl From<BackendError> for Error {
    fn from(e: BackendError) -> Self {
        Self::Backend(e)
    }
}
impl From<PlanError> for Error {
    fn from(e: PlanError) -> Self {
        Self::Plan(e)
    }
}
impl From<StorageError> for Error {
    fn from(e: StorageError) -> Self {
        Self::Storage(e)
    }
}

type ResultOf<T> = Result<T, Error>;

// Verification and retry deadlines use connected time. The absolute stop
// bounds the whole step even if the driver repeatedly loses all outputs.
const STEP_LIMIT: Duration = Duration::from_secs(30);

#[derive(Default)]
struct ReadBudget {
    stop: Option<Duration>,
    absent: Duration,
}
impl ReadBudget {
    fn submitted(start: Duration) -> Self {
        Self {
            stop: Some(start.saturating_add(STEP_LIMIT)),
            absent: Duration::ZERO,
        }
    }
    fn active(&self, now: Duration) -> Duration {
        now.saturating_sub(self.absent)
    }
    fn remaining(&self, now: Duration, until: Duration) -> Duration {
        let left = until.saturating_sub(self.active(now));
        self.stop
            .map_or(left, |stop| left.min(stop.saturating_sub(now)))
    }
}

// Absence must not enter the ordinary failure path and start another rollback.
enum Interrupt<E> {
    Empty,
    Fault(E),
}
use Interrupt::{Empty, Fault};
type Reading = Result<Topology, Interrupt<BackendError>>;
type Step<T> = Result<T, Interrupt<Error>>;
impl<T: Into<Error>> From<T> for Interrupt<Error> {
    fn from(error: T) -> Self {
        Fault(error.into())
    }
}
impl From<Interrupt<BackendError>> for Interrupt<Error> {
    fn from(error: Interrupt<BackendError>) -> Self {
        match error {
            Empty => Empty,
            Fault(e) => Fault(e.into()),
        }
    }
}

enum ExtensionJournal<'a> {
    Mark(&'a mut Journal),
    Preserve(Option<&'a mut Journal>),
    Unavailable(StorageError),
}

impl<L: TransitionLock> TransitionEngine<'_, L> {
    fn locked<T>(&self, action: impl FnOnce(Duration) -> ResultOf<T>) -> Result<T, Outcome> {
        let start = self.clock.now();
        let _guard = self.lock.acquire().map_err(|cause| Outcome::Failed {
            duration: self.clock.now().saturating_sub(start),
            cause,
        })?;
        action(start).map_err(|cause| Outcome::Failed {
            duration: self.clock.now().saturating_sub(start),
            cause,
        })
    }
    fn console(&self) -> ResultOf<()> {
        let state = self.backend.session()?;
        if !state.can_change() {
            return Err(Error::Session(state));
        }
        Ok(())
    }
    fn observe(&self, start: Duration, topology: Result<Topology, BackendError>) -> Observation {
        Observation {
            scaling_warning: None,
            topology,
            duration: self.clock.now().saturating_sub(start),
        }
    }
    pub fn apply(&self, c: &Config, n: &ProfileName, m: ApplyMode) -> Outcome {
        self.locked(|start| {
            self.console()?;
            let t = self.initial()?;
            let p = planner::profile_plan(c, n, &t)?;
            let edited = c.profiles[n].on.iter().any(|e| {
                e.timing
                    .as_ref()
                    .is_some_and(|(m, t)| *m != e.mode && t.custom_scaling())
            });
            let (kind, state) = match m {
                ApplyMode::Permanent => (TransitionKind::Apply, JournalState::Applying),
                ApplyMode::Temporary(d) => (
                    TransitionKind::Temporary,
                    JournalState::Pending {
                        deadline: self.clock.now().saturating_add(d),
                    },
                ),
                ApplyMode::Confirm(d) => (
                    TransitionKind::Confirm,
                    JournalState::Pending {
                        deadline: self.clock.now().saturating_add(d),
                    },
                ),
            };
            let mut outcome = self.begin(start, t, p, kind, state)?;
            if let Outcome::Applied { observed, .. } | Outcome::NoChange(observed) = &mut outcome {
                observed.scaling_warning = observed
                    .scaling_warning
                    .or(edited.then_some(ScalingWarning::EditedMode));
            }
            Ok(outcome)
        })
        .unwrap_or_else(|e| e)
    }
    pub fn restore(&self, r: Restore) -> Outcome {
        self.locked(|start| {
            self.console()?;
            if !matches!(r, Restore::Extend) {
                self.watchdog.ensure_idle()?;
            }
            let (snapshot, kind) = match r {
                Restore::Extend => {
                    // Preserve emergency access on a read error (rule 8).
                    if matches!(self.read(&mut ReadBudget::default()), Err(Empty)) {
                        return Ok(self.disconnected(start));
                    }
                    return Ok(self.emergency(start, true));
                }
                Restore::Previous => (
                    self.storage
                        .journal()?
                        .ok_or(Error::MissingSnapshot)?
                        .previous,
                    TransitionKind::RestorePrevious,
                ),
                Restore::KnownGood => (
                    match self.storage.journal()?.and_then(|j| match j.state {
                        JournalState::Committed { .. } | JournalState::Committing { .. } => {
                            Some(j.target)
                        }
                        _ => j.unpublished,
                    }) {
                        Some(s) => s,
                        None => self.storage.known_good()?.ok_or(Error::MissingSnapshot)?,
                    },
                    TransitionKind::RestoreKnownGood,
                ),
            };
            let t = self.initial()?;
            let p = snapshot.resolve(&t)?;
            self.begin(start, t, p, kind, JournalState::Applying)
        })
        .unwrap_or_else(|e| e)
    }
    fn begin(
        &self,
        start: Duration,
        t: Topology,
        p: Plan,
        kind: TransitionKind,
        state: JournalState,
    ) -> ResultOf<Outcome> {
        self.watchdog.ensure_idle()?;
        let old_entry = self.storage.journal()?;
        if old_entry.as_ref().is_some_and(|j| j.state.unfinished()) {
            return Err(Error::Unfinished);
        }
        if compare(&p, &t).is_ok() {
            let lost = p.lost_custom(&t);
            let mut observed = self.observe(start, Ok(t));
            observed.scaling_warning = lost.then_some(ScalingWarning::Lost);
            return Ok(Outcome::NoChange(observed));
        }
        let current = Snapshot::capture(&t)?;
        self.backend.validate(&p)?;
        let mut j = Journal {
            id: TransitionId::random()?,
            kind,
            state,
            unpublished: old_entry
                .as_ref()
                .and_then(Journal::accepted)
                .filter(|s| self.storage.write_known_good(s).is_err())
                .cloned(),
            previous: current,
            target: Snapshot::from_plan(&p, &t)?,
        };
        self.storage.write_journal(&j)?;
        // The new durable id replaces any failed close for this directory.
        record_write(self.storage, &j, None);
        let ready: ResultOf<()> = (|| {
            if let JournalState::Pending { deadline } = state {
                if !self.watchdog.start_ready(j.id) {
                    return Err(Error::WatchdogUnavailable);
                }
                if self.clock.now() >= deadline {
                    return Err(Error::Expired);
                }
            }
            let live = self.initial()?;
            p.check_current(&live).map_err(|_| Error::Changed)?;
            if !matches_snapshot(&j.previous, &live) {
                return Err(Error::Changed);
            }
            Ok(())
        })();
        if let Err(cause) = ready {
            j.state = JournalState::RolledBack;
            // Nothing was applied. Restore the prior finished record.
            if self
                .storage
                .write_journal(old_entry.as_ref().unwrap_or(&j))
                .is_err()
            {
                j.state = state;
                return Ok(self.rollback(start, &mut j, cause));
            }
            self.watchdog.retire();
            return Err(cause);
        }
        let mut result = self.protected(start, &mut j, |j| {
            self.backend.apply(&p, Persistence::Temporary)?;
            let mut budget = ReadBudget::submitted(start);
            let verified = self.verify(&mut budget, Duration::MAX, |t| compare(&p, t).is_ok())?;
            if let JournalState::Pending { deadline } = state {
                // Only verification gets the allowance. The input deadline stays fixed.
                if budget.active(self.clock.now()) >= deadline {
                    return Err(Error::Expired.into());
                }
                // Both guards must check the same learned rotation and identity.
                j.target.learn_pending(
                    &p,
                    &verified,
                    (kind == TransitionKind::Confirm).then_some(&t),
                )?;
                self.storage.write_journal(j)?;
                return Ok(Outcome::Applied {
                    observed: self
                        .observe(start, Ok(verified))
                        .check_scaling(&j.target)
                        .check_scaling(&j.previous),
                    pending: Some(j.id),
                    persisted: false,
                    storage_error: None,
                });
            }
            self.save(start, j, verified, &mut budget, Duration::MAX, &mut None)
        });
        if let Outcome::Applied { observed, .. } = &mut result
            && let Some(old) = old_entry
            && let Ok(after) = &observed.topology
            && old.previous.lost_on_reactivation(&t, after)
        {
            observed.scaling_warning = Some(ScalingWarning::Lost);
        }
        Ok(result)
    }

    // The only topology read in the engine, including every poll iteration.
    fn read(&self, budget: &mut ReadBudget) -> Reading {
        let mut since = None;
        let result = loop {
            let now = self.clock.now();
            if budget.stop.is_some_and(|stop| now >= stop) {
                break Err(Empty);
            }
            let read = self.backend.topology().map_err(Fault);
            if !read.as_ref().is_ok_and(|t| t.outputs.is_empty()) {
                break read;
            }
            let Some(stop) = budget.stop else {
                break Err(Empty);
            };
            let start = *since.get_or_insert_with(|| self.clock.now());
            let end = stop.min(start.saturating_add(Duration::from_secs(5)));
            let remaining = end.saturating_sub(self.clock.now());
            if remaining.is_zero() {
                break Err(Empty);
            }
            self.clock.sleep(remaining.min(Duration::from_millis(100)));
        };
        if let Some(start) = since {
            budget.absent += self.clock.now().saturating_sub(start);
        }
        result
    }

    fn initial(&self) -> ResultOf<Topology> {
        self.read(&mut ReadBudget::default()).map_err(|e| match e {
            Empty => Error::Plan(PlanError::SnapshotMissing),
            Fault(e) => e.into(),
        })
    }

    fn read_deadline(&self) -> Duration {
        self.clock.now().saturating_add(Duration::from_secs(5))
    }
    fn verify(
        &self,
        budget: &mut ReadBudget,
        until: Duration,
        matches: impl Fn(&Topology) -> bool,
    ) -> Step<Topology> {
        let actual = self.poll(budget, until, &matches)?;
        if !matches(&actual) {
            return Err(Error::Mismatch.into());
        }
        Ok(actual)
    }
    fn poll(
        &self,
        budget: &mut ReadBudget,
        until: Duration,
        matches: impl Fn(&Topology) -> bool,
    ) -> Reading {
        let until = until.min(budget.active(self.read_deadline()));
        let mut delay = Duration::from_millis(50);
        loop {
            let read = self.read(budget);
            match &read {
                Err(Empty) => return Err(Empty),
                Ok(t) if matches(t) => return read,
                _ => {}
            }
            let left = budget.remaining(self.clock.now(), until);
            if left.is_zero() {
                return read;
            }
            self.clock.sleep(delay.min(left));
            delay = (delay * 2).min(Duration::from_secs(1));
        }
    }
    fn protected(
        &self,
        start: Duration,
        j: &mut Journal,
        f: impl FnOnce(&mut Journal) -> Step<Outcome>,
    ) -> Outcome {
        // Catch unwinding while the lock is held. Recovery uses a new read, never
        // the possibly stale plan from the interrupted operation.
        match catch_unwind(AssertUnwindSafe(|| f(j))) {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(Empty)) => self.disconnected(start),
            Ok(Err(Fault(cause))) => self.rollback(start, j, cause),
            Err(_) => self.rollback(start, j, Error::Panicked),
        }
    }
    fn save(
        &self,
        start: Duration,
        j: &mut Journal,
        verified: Topology,
        budget: &mut ReadBudget,
        until: Duration,
        saved: &mut Option<bool>,
    ) -> Step<Outcome> {
        // The target constrains verification. Activation can reveal preferences
        // and timings that only the observed layout can supply for persistence.
        let target = j.target.resolve(&verified)?;
        compare(&target, &verified).map_err(|_| Error::Mismatch)?;
        let confirming = matches!(j.state, JournalState::Pending { .. });
        let p = if confirming {
            j.target.confirmed_plan(&verified)?
        } else {
            Snapshot::capture(&verified)?.resolve(&verified)?
        };
        let valid = self.backend.validate(&p).is_ok();
        // Retry read errors, but refuse a readable change before writing.
        let live = self.poll(budget, until, |_| true)?;
        p.check_current(&live).map_err(|_| Error::Changed)?;
        // A tolerated read-back must never become the centre of a new tolerance.
        let matches = |t: &Topology| {
            if confirming {
                matches_snapshot(&j.target, t)
            } else {
                compare(&p, t).is_ok()
            }
        };
        if !matches(&live) {
            return Err(Error::Changed.into());
        }
        let persisted = valid && self.backend.apply(&p, Persistence::Save).is_ok();
        *saved = Some(persisted);
        let actual = self.verify(budget, until, matches)?;
        // The temporary read can be the first report of custom scaling.
        let lost = p.lost_custom(&actual);
        let mut result = self.commit(start, j, actual, persisted)?;
        if lost && let Outcome::Applied { observed, .. } = &mut result {
            observed.scaling_warning = Some(ScalingWarning::Lost);
        }
        Ok(result)
    }
    fn commit(
        &self,
        start: Duration,
        j: &mut Journal,
        t: Topology,
        persisted: bool,
    ) -> ResultOf<Outcome> {
        let lost = j.target.lost_custom(&t) || j.previous.lost_custom(&t);
        j.target = Snapshot::capture(&t)?;
        let before = j.state;
        j.state = JournalState::Committing { persisted };
        let prior = j.unpublished.take();
        self.storage.write_journal(j).inspect_err(|_| {
            j.unpublished = prior;
            j.state = before;
        })?;
        // The durable decision above is the commit point. If publishing the
        // secondary file unwinds, startup can finish it without changing displays.
        self.watchdog.retire();
        let result = catch_unwind(AssertUnwindSafe(|| {
            self.finish_publication(
                j,
                persisted,
                self.read_deadline().min(start.saturating_add(STEP_LIMIT)),
            )
        }))
        .unwrap_or(Err(StorageError::Panicked));
        let mut observed = self.observe(start, Ok(t));
        observed.scaling_warning = lost.then_some(ScalingWarning::Lost);
        Ok(Outcome::Applied {
            observed,
            persisted,
            pending: None,
            storage_error: result.err(),
        })
    }
    fn finish_publication(
        &self,
        j: &mut Journal,
        persisted: bool,
        end: Duration,
    ) -> Result<(), StorageError> {
        while let Err(e) = self.storage.write_known_good(&j.target) {
            let left = end.saturating_sub(self.clock.now());
            if left.is_zero() {
                return Err(e);
            }
            self.clock.sleep(left.min(Duration::from_millis(250)));
        }
        j.state = JournalState::Committed { persisted };
        self.storage.write_journal(j).inspect_err(|_| {
            // The durable decision remains unfinished if the close failed.
            j.state = JournalState::Committing { persisted };
        })
    }
    fn disconnected(&self, start: Duration) -> Outcome {
        Outcome::Failed {
            duration: self.clock.now().saturating_sub(start),
            cause: Error::Plan(PlanError::SnapshotMissing),
        }
    }

    fn mark(&self, j: &mut Journal, phase: JournalState) -> Result<(), StorageError> {
        let prior = std::mem::replace(&mut j.state, phase);
        let write = self.storage.write_journal(j);
        record_write(self.storage, j, write.is_err().then_some(prior));
        write
    }

    /// The ten-second budget limits retries. A blocked driver call cannot be interrupted.
    fn rollback(&self, start: Duration, j: &mut Journal, cause: Error) -> Outcome {
        // A readable empty desktop is different from a read failure (rule 8).
        let mut budget = ReadBudget::submitted(start);
        let mut current = self.read(&mut budget);
        if matches!(current, Err(Empty)) {
            return self.disconnected(start);
        }
        // A failed marker must never take time or attempts away from restoration.
        let cause = self
            .mark(j, JournalState::Recovering)
            .err()
            .map_or(cause, Error::Storage);
        let end = budget
            .active(self.clock.now())
            .saturating_add(Duration::from_secs(10));
        let mut delay = Duration::from_millis(250);
        loop {
            match self.restore_once(&j.previous, current, &mut budget, end) {
                Ok(t) => return self.closed(start, j, t, cause),
                Err(Empty) => return self.disconnected(start),
                Err(Fault(_)) => {}
            }
            let left = budget.remaining(self.clock.now(), end);
            if left.is_zero() {
                break;
            }
            self.clock.sleep(delay.min(left));
            if budget.remaining(self.clock.now(), end).is_zero() {
                break;
            }
            delay = (delay * 2).min(Duration::from_secs(2));
            current = self.read(&mut budget);
        }
        if matches!(self.read(&mut budget), Err(Empty)) {
            return self.disconnected(start);
        }
        self.extend(start, ExtensionJournal::Mark(j), Some(cause))
    }

    fn restore_once(
        &self,
        s: &Snapshot,
        current: Reading,
        budget: &mut ReadBudget,
        end: Duration,
    ) -> Step<Topology> {
        let current = current?;
        let p = s.resolve(&current)?;
        if compare(&p, &current).is_ok() {
            return Ok(current);
        }
        self.backend.validate(&p)?;
        p.check_current(&self.read(budget)?)
            .map_err(|_| Error::Changed)?;
        self.backend.apply(&p, Persistence::Save)?;
        self.verify(budget, end, |t| compare(&p, t).is_ok())
    }
    fn closed(&self, start: Duration, j: &mut Journal, t: Topology, cause: Error) -> Outcome {
        let cause = self
            .close_entry(j, JournalState::RolledBack)
            .err()
            .map_or(cause, Error::Storage);
        Outcome::RolledBack {
            observed: self.observe(start, Ok(t)).check_scaling(&j.previous),
            cause,
        }
    }

    fn close_entry(&self, j: &mut Journal, state: JournalState) -> Result<(), StorageError> {
        let prior = std::mem::replace(&mut j.state, state);
        let result = match self.storage.write_journal(j) {
            Ok(()) => Ok(()),
            Err(write) if j.unpublished.is_none() => {
                if self.storage.remove_journal().is_ok() {
                    Err(write)
                } else {
                    Err(StorageError::JournalMayReplay)
                }
            }
            Err(_) => Err(StorageError::JournalMayReplay),
        };
        record_write(
            self.storage,
            j,
            (result == Err(StorageError::JournalMayReplay)).then_some(prior),
        );
        self.watchdog.retire();
        result
    }

    // Only startup uses this read. Explicit
    // restore --extend must remain available even if closure keeps failing.
    fn recovery_entry(&self) -> ResultOf<Option<Journal>> {
        let mut entry = self.storage.journal()?;
        if let Some(state) = pending_write(self.storage, entry.as_ref())
            && let Some(j) = entry.as_mut()
            && self.resume_write(j, state)?
        {
            return Ok(None);
        }
        Ok(entry)
    }

    // A missed marker resumes its phase. A missed close is bookkeeping only.
    fn resume_write(&self, j: &mut Journal, state: JournalState) -> Result<bool, StorageError> {
        if state.unfinished() {
            j.state = state;
            return Ok(false);
        }
        if j.kind == TransitionKind::Extend {
            self.finish_extension(j, false)?;
        } else {
            self.close_entry(j, state)?;
        }
        Ok(true)
    }

    fn discard_entry(&self, error: StorageError) -> Result<(), StorageError> {
        let removed = self.storage.remove_journal();
        self.watchdog.retire();
        Err(if removed.is_err() {
            StorageError::JournalMayReplay
        } else {
            error
        })
    }

    fn emergency(&self, start: Duration, requested: bool) -> Outcome {
        // A live test owns even a damaged journal. Defer quarantine as well
        // as writes until the user-requested extension has been verified.
        let live = requested && self.watchdog.ensure_idle().is_err();
        // Under the lock the first inspection is authoritative. Keep the
        // original id and disk phase through verification, even on IO loss.
        use ExtensionJournal::*;
        match self.storage.inspect_journal() {
            Ok(Some(mut j)) => {
                let preserve = !matches!(j.state, JournalState::Committing { .. })
                    && (live || requested && j.state.unfinished());
                let journal = if preserve {
                    Preserve(Some(&mut j))
                } else {
                    Mark(&mut j)
                };
                self.extend(start, journal, None)
            }
            Ok(None) if live => self.extend(start, Preserve(None), None),
            Ok(None) => match Journal::extension() {
                Ok(mut j) => self.extend(start, Mark(&mut j), None),
                Err(e) => self.extend(start, Unavailable(e), None),
            },
            Err(e) => self.extend(start, Unavailable(e), None),
        }
    }

    fn finish_extension(&self, j: &mut Journal, failed: bool) -> Result<(), StorageError> {
        if j.kind == TransitionKind::Extend {
            let result = self.storage.remove_journal();
            let prior = std::mem::replace(&mut j.state, JournalState::Superseded);
            record_write(self.storage, j, result.is_err().then_some(prior));
            self.watchdog.retire();
            return result;
        }
        let state = if failed {
            JournalState::RecoveryFailed
        } else {
            JournalState::Superseded
        };
        self.close_entry(j, state)
    }

    fn extend(
        &self,
        start: Duration,
        mut entry: ExtensionJournal<'_>,
        failure: Option<Error>,
    ) -> Outcome {
        use ExtensionJournal::*;
        let mut storage_error = if let Unavailable(e) = entry {
            Some(e)
        } else {
            None
        };
        // A failed publication must leave the durable acceptance intact.
        // Other states carry any older unpublished snapshot through extension.
        let publication = match &entry {
            Mark(j) if matches!(j.state, JournalState::Committing { .. }) => {
                self.storage.write_known_good(&j.target)
            }
            _ => Ok(()),
        };
        if publication.is_ok()
            && let Mark(j) = &mut entry
        {
            // Keep the old unfinished entry until the driver call. It may be
            // the only evidence for recovery if topology reads also fail.
            if let Err(e) = self.mark(j, JournalState::Extending) {
                storage_error = Some(e);
            }
        }
        let call = self.backend.extend_all();
        let actual = match self.poll(
            &mut ReadBudget::submitted(start),
            Duration::MAX,
            fully_extended,
        ) {
            Err(Empty) => return self.disconnected(start),
            Err(Fault(e)) => Err(e),
            Ok(t) => Ok(t),
        };
        let success = actual.as_ref().is_ok_and(fully_extended);
        let close = match entry {
            Mark(_) if publication.is_err() => {
                self.watchdog.retire();
                publication
            }
            Mark(j) => self.finish_extension(j, failure.is_some() || !success),
            Preserve(Some(j)) if success => self.finish_extension(j, false),
            Preserve(None) if success => {
                self.watchdog.retire();
                Ok(())
            }
            Unavailable(_) if success => match self.storage.journal() {
                Ok(Some(j)) if matches!(j.state, JournalState::Committing { .. }) => {
                    self.watchdog.retire();
                    self.storage.write_known_good(&j.target)
                }
                Ok(Some(mut j)) => self.finish_extension(&mut j, false),
                Ok(None) => {
                    self.watchdog.retire();
                    Ok(())
                }
                Err(e) => self.discard_entry(e),
            },
            Preserve(_) | Unavailable(_) => Ok(()),
        };
        if let Err(e) = close {
            storage_error = Some(e);
        }
        let observed = self.observe(start, actual);
        if success && failure.is_none() {
            Outcome::Applied {
                observed,
                persisted: false,
                pending: None,
                storage_error,
            }
        } else {
            let cause = storage_error
                .map(Error::Storage)
                .or_else(|| call.err().map(Error::Backend))
                .or(failure)
                .unwrap_or(Error::Mismatch);
            Outcome::RecoveryFailed { observed, cause }
        }
    }

    // No readable state means there is no evidence for a new display change.
    // Only resume work whose journal already authorizes recovery.
    fn unreadable_entry(
        &self,
        start: Duration,
        error: BackendError,
        j: &mut Journal,
    ) -> ResultOf<Option<Outcome>> {
        let extend = match j.state {
            JournalState::Applying | JournalState::Pending { .. } => false,
            JournalState::Recovering | JournalState::Extending => true,
            _ => return Err(error.into()),
        };
        self.console()?;
        Ok(Some(if extend {
            self.extend(start, ExtensionJournal::Mark(j), Some(error.into()))
        } else {
            self.rollback(start, j, error.into())
        }))
    }

    /// Check the slot before even reading the desktop or quarantining state.
    pub fn recover(&self) -> Option<Outcome> {
        self.recover_with_warning().0
    }

    /// A failed publication can accompany NoChange when the desktop has
    /// moved on. Applied already carries its own storage warning.
    pub fn recover_with_warning(&self) -> (Option<Outcome>, Option<StorageError>) {
        let mut warning = None;
        let result = self
            .locked(|start| {
                self.watchdog.ensure_idle()?;
                let read = match self.poll(&mut ReadBudget::default(), Duration::MAX, |_| true) {
                    Err(Empty) => {
                        // Idle startup needs no display. Inspect without retrying
                        // a pending write until a connected read resumes recovery.
                        let entry = self.storage.inspect_journal()?;
                        let pending = pending_write(self.storage, entry.as_ref()).is_some()
                            || entry.is_some_and(|j| j.state.unfinished());
                        return Ok(pending.then(|| self.disconnected(start)));
                    }
                    Err(Fault(e)) => Err(e),
                    Ok(t) => Ok(t),
                };
                self.resume(start, read, None, &mut warning)
            })
            .unwrap_or_else(Some);
        (result, warning)
    }
    fn resume(
        &self,
        start: Duration,
        read: Result<Topology, BackendError>,
        guard: Option<&mut Journal>,
        warning: &mut Option<StorageError>,
    ) -> ResultOf<Option<Outcome>> {
        // Rule 1 precedes startup bookkeeping. A guard already checked the
        // session and owns the entry, even if it came from its fallback.
        if read.as_ref().is_ok_and(|t| t.active().next().is_none()) {
            return Ok(Some(match guard {
                Some(j) => self.extend(start, ExtensionJournal::Mark(j), None),
                None => {
                    self.console()?;
                    self.emergency(start, false)
                }
            }));
        }
        let guarding = guard.is_some();
        let mut startup = if guarding {
            None
        } else {
            self.recovery_entry()?
        };
        let Some(j) = guard.or(startup.as_mut()) else {
            read?;
            return Ok(None);
        };
        let t = match read {
            Ok(t) => t,
            Err(e) => return self.unreadable_entry(start, e, j),
        };
        match j.state {
            JournalState::Committed { .. }
            | JournalState::Superseded
            | JournalState::RolledBack
            | JournalState::RecoveryFailed => {
                if let Some(s) = &j.unpublished
                    && self.storage.write_known_good(s).is_ok()
                {
                    j.unpublished = None;
                    self.storage.write_journal(j)?;
                }
                return Ok(None);
            }
            JournalState::Extending => {
                if fully_extended(&t) {
                    let closed = self.finish_extension(j, false);
                    // A completed extension still failed the guarded test.
                    if guarding {
                        return Ok(Some(Outcome::RecoveryFailed {
                            observed: self.observe(start, Ok(t)),
                            cause: closed.err().map_or(Error::Interrupted, Error::Storage),
                        }));
                    }
                    closed?;
                    return Ok(None);
                }
                self.console()?;
                return Ok(Some(self.extend(start, ExtensionJournal::Mark(j), None)));
            }
            JournalState::Committing { persisted } => {
                self.watchdog.retire();
                // Startup tries once. A new switch gets its own publication budget.
                let storage_error = self.finish_publication(j, persisted, start).err();
                // Publication repairs the accepted copy. It cannot certify a
                // different desktop that appeared since the commit.
                if !matches_snapshot(&j.target, &t) {
                    *warning = storage_error;
                    return Ok(Some(Outcome::NoChange(self.observe(start, Ok(t)))));
                }
                return Ok(Some(Outcome::Applied {
                    observed: self.observe(start, Ok(t)),
                    persisted,
                    pending: None,
                    storage_error,
                }));
            }
            _ => {}
        }
        self.console()?;
        if matches_snapshot(&j.previous, &t) {
            return Ok(Some(self.closed(start, j, t, Error::Interrupted)));
        }
        let interactive = matches!(j.kind, TransitionKind::Confirm | TransitionKind::Temporary);
        if j.state != JournalState::Recovering && !interactive && matches_snapshot(&j.target, &t) {
            return self.commit(start, j, t, false).map(Some);
        }
        if j.state == JournalState::Recovering {
            return Ok(Some(self.extend(
                start,
                ExtensionJournal::Mark(j),
                Some(Error::Interrupted),
            )));
        }
        Ok(Some(self.rollback(start, j, Error::Interrupted)))
    }
    fn keep(&self, start: Duration, j: &mut Journal, keep: &mut KeepState) -> Outcome {
        // Rule 15 gives all checks together five connected seconds, including
        // checks before a prolonged disconnect released the lock.
        let mut budget = ReadBudget::submitted(start);
        let checking = self.clock.now();
        let until = checking.saturating_add(Duration::from_secs(5).saturating_sub(keep.spent));
        let result = self.protected(start, j, |j| {
            let matches = |t: &Topology| matches_snapshot(&j.target, t);
            if let Some(persisted) = keep.saved {
                let verified = self.verify(&mut budget, until, matches)?;
                return Ok(self.commit(start, j, verified, persisted)?);
            }
            let verified = self.poll(&mut budget, until, matches)?;
            self.save(start, j, verified, &mut budget, until, &mut keep.saved)
        });
        keep.spent += budget.active(self.clock.now()).saturating_sub(checking);
        result
    }

    /// Under the lock, only explicit retirement or a finished journal
    /// releases a guard. Missing and damaged files provide no such evidence.
    pub fn guard_step(&self, g: &mut GuardState, input: GuardInput) -> GuardDecision {
        use GuardDecision::{Done, Leave, Wait};
        const POLL: Duration = Duration::from_millis(25);
        const RETRY: Duration = Duration::from_secs(1);
        let start = self.clock.now();
        g.timely_keep |= matches!(input, GuardInput::Keep(at) if at < g.due);
        if matches!(input, GuardInput::Lost | GuardInput::Cancel) {
            g.lost.get_or_insert(start);
        }
        let Ok(_lock) = self.lock.acquire() else {
            return Wait(POLL);
        };
        let retired = self.watchdog.retired();
        let mut pending_target = None;
        let fallback = match self.storage.journal() {
            Ok(Some(j)) if j.id == g.last.id => {
                g.unreadable_since = None;
                // A peer commits the observed target, replacing the capture.
                // Keep the pending target for diagnostics only.
                let old = std::mem::replace(&mut g.last, j);
                if !g.last.state.unfinished() {
                    pending_target = Some(old.target);
                }
                false
            }
            _ if retired => return Leave,
            _ => {
                let now = self.clock.now();
                let due = g.lost.map_or(g.due, |t| t.min(g.due));
                let since = *g.unreadable_since.get_or_insert(now);
                if now < due.max(since).saturating_add(Duration::from_secs(5)) {
                    return Wait(POLL);
                }
                true
            }
        };
        let mut j = g.last.clone();
        let timely = g.timely_keep;
        let cause = if timely {
            Error::Mismatch
        } else {
            Error::Expired
        };
        if retired || !j.state.unfinished() {
            return self.settled(
                start,
                &mut j,
                retired,
                cause,
                pending_target.as_ref().unwrap_or(&g.last.target),
            );
        }
        if !fallback
            && let Some(state) = pending_write(self.storage, Some(&j))
            && self.resume_write(&mut j, state).unwrap_or(true)
        {
            return Leave;
        }
        let pending = matches!(j.state, JournalState::Pending { .. });
        // Only delivery gets an allowance. Never extend the input deadline.
        if pending
            && !timely
            && let GuardInput::Wait(checked_at) | GuardInput::Watch(checked_at) = input
            && checked_at < g.due.saturating_add(Duration::from_millis(100))
        {
            return Wait(POLL);
        }
        if self.console().is_err() {
            return Wait(RETRY);
        }
        if g.waiting_for_display {
            if matches!(self.read(&mut ReadBudget::default()), Err(Empty)) {
                return Wait(RETRY);
            }
            g.waiting_for_display = false;
        }
        let result = if pending {
            let outcome = if timely && !fallback && j.kind == TransitionKind::Confirm {
                self.keep(start, &mut j, &mut g.keep)
            } else {
                self.rollback(start, &mut j, cause)
            };
            Ok(Some(outcome))
        } else {
            match self.poll(&mut ReadBudget::default(), Duration::MAX, |_| true) {
                Err(Empty) => return Wait(RETRY),
                Ok(t) => self.resume(start, Ok(t), Some(&mut j), &mut None),
                Err(Fault(e)) => self.resume(start, Err(e), Some(&mut j), &mut None),
            }
        };
        match result {
            Err(_) | Ok(Some(Outcome::Failed { .. })) => {
                g.waiting_for_display = matches!(
                    result,
                    Ok(Some(Outcome::Failed {
                        cause: Error::Plan(PlanError::SnapshotMissing),
                        ..
                    }))
                );
                // Preserve the consumed attempt even if the next read fails.
                if j.state.unfinished() {
                    g.last = j;
                }
                Wait(RETRY)
            }
            // An extension can succeed without accepting the requested layout.
            Ok(Some(Outcome::Applied { observed, .. })) if j.state == JournalState::Superseded => {
                Done(Outcome::RecoveryFailed {
                    observed,
                    cause: Error::Interrupted,
                })
            }
            Ok(outcome) => outcome.map_or(Leave, Done),
        }
    }
    /// A retired guard may report the result for its own caller. Only an
    /// unretired survivor can finish publication after its peer crashed.
    fn settled(
        &self,
        start: Duration,
        j: &mut Journal,
        retired: bool,
        cause: Error,
        pending: &Snapshot,
    ) -> GuardDecision {
        use GuardDecision::{Done, Leave};
        // A terminal decision belongs to this test. Any new display loss
        // belongs to the next start. This observation is only for reporting.
        let read = match self.read(&mut ReadBudget::default()) {
            Err(Empty) => Ok(Topology { outputs: vec![] }),
            Err(Fault(e)) => Err(e),
            Ok(t) => Ok(t),
        };
        let mut warning = None;
        if let JournalState::Committing { persisted } = j.state {
            warning = if retired {
                Some(StorageError::PublicationPending)
            } else {
                self.watchdog.retire();
                self.finish_publication(j, persisted, start).err()
            };
        }
        let observed = self.observe(start, read).check_scaling(&j.previous);
        Done(match j.state {
            JournalState::RolledBack => Outcome::RolledBack { observed, cause },
            JournalState::RecoveryFailed | JournalState::Superseded => Outcome::RecoveryFailed {
                observed,
                cause: Error::Interrupted,
            },
            JournalState::Committed { persisted } | JournalState::Committing { persisted } => {
                Outcome::Applied {
                    observed: observed.check_scaling(pending),
                    persisted,
                    pending: None,
                    storage_error: warning,
                }
            }
            _ => return Leave,
        })
    }
}
fn fully_extended(t: &Topology) -> bool {
    let states: Vec<_> = t.active().map(|(_, a)| a).collect();
    states.len() == t.outputs.len() && planner::check_layout(&states).is_ok()
}
fn matches_snapshot(s: &Snapshot, t: &Topology) -> bool {
    s.resolve(t).is_ok_and(|p| compare(&p, t).is_ok())
}
