use crate::{output::*, watchdog};
use display2mqtt_core::*;
use serde_json::{Value, json};
use std::rc::Rc;
use std::{
    io::{self, BufRead, Read, Write},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

pub trait Device: DisplayBackend {
    // Plan errors may contain keys valid only on the read used to plan.
    fn last_read(&self) -> Option<Topology>;
}
pub enum Change {
    Apply {
        path: Result<PathBuf, Problem>,
        pinned: Option<Box<Config>>,
        name: String,
        mode: ApplyMode,
        progress: bool,
    },
    Restore(Restore),
}

pub struct Runtime {
    pub backend: Box<dyn Device>,
    pub dir: PathBuf,
    pub supervisor: Rc<watchdog::Supervisor>,
    pub watching: bool,
    pub no_state: bool,
    pub busy: bool,
}
pub(crate) fn scaling_message(warning: ScalingWarning) -> &'static str {
    match warning {
        ScalingWarning::Lost => {
            "Windows no longer reports custom scaling. Set it again in the graphics driver, then capture the profile again."
        }
        ScalingWarning::EditedMode => {
            "The display mode changed since capture. Check custom scaling in the graphics driver, set it again if needed, then capture the profile again."
        }
    }
}

pub const STATE_ADVICE: &str = "Cannot access the private state folder under LOCALAPPDATA. Check ownership and write permissions. Mixing elevated and normal consoles can cause this. Retry from a normal console.";
pub fn open(_changes: bool, _emergency: bool) -> Result<Runtime, Problem> {
    #[cfg(feature = "sim")]
    {
        crate::sim::open(_changes, _emergency)
    }
    #[cfg(all(windows, not(feature = "sim")))]
    {
        crate::windows::open(_changes, _emergency)
    }
    #[cfg(all(not(windows), not(feature = "sim")))]
    {
        Err(error(1, "unsupported platform"))
    }
}
impl Clock for Runtime {
    fn now(&self) -> Duration {
        watchdog::now()
    }
    fn sleep(&self, d: Duration) {
        std::thread::sleep(d)
    }
}
impl TransitionLock for Runtime {
    type Guard<'a> = watchdog::Guard;
    fn acquire(&self) -> Result<watchdog::Guard, TransitionError> {
        if self.busy {
            return Err(TransitionError::Busy);
        }
        watchdog::lock(&self.dir)
    }
}
pub fn validate(
    b: &dyn DisplayBackend,
    c: &Config,
    n: &ProfileName,
    t: &Topology,
    verbose: bool,
) -> Result<Report, Problem> {
    let decision = plan(c, n, t).map_err(|e| configured(e, t, c))?;
    let p = match decision {
        PlanDecision::Apply(p) => p,
        PlanDecision::NoChange => Snapshot::capture(t)
            .and_then(|s| s.resolve(t))
            .map_err(|e| configured(e, t, c))?,
    };
    b.validate(&p).map_err(backend)?;
    let mut dest = t.clone();
    for o in &mut dest.outputs {
        o.active = p
            .outputs()
            .iter()
            .find(|a| a.key == o.key)
            .map(|a| a.state.clone());
    }
    let mut r = Report::new(
        format!("{} valid", n.as_str()),
        json!({"profile":n.as_str(),"valid":true}),
    );
    r.displays(&dest, verbose);
    Ok(r)
}

impl Runtime {
    // FileStorage quarantines corrupt records. Diagnostics must never move them.
    fn unfinished(&self) -> Result<bool, Problem> {
        let Some(j) = FileStorage::new(self.dir.clone())
            .inspect_journal()
            .map_err(|e| failure(TransitionError::Storage(e), None))?
        else {
            return Ok(false);
        };
        Ok(j.state.unfinished())
    }
    pub fn doctor(&self, c: Result<Config, Problem>, verbose: bool) -> Report {
        let b = &*self.backend;
        let version = env!("CARGO_PKG_VERSION");
        let mut r = Report::new(
            format!("display2mqtt {version}"),
            json!({"version":version,"mqtt":"not checked by this version","profiles":[],"errors":[]}),
        );
        let mut problems = vec![];
        let ready = watchdog::probe();
        r.data["watchdog"] = json!(ready);
        r.line(if ready {
            "Watchdog available"
        } else {
            watchdog::ADVICE
        });
        if !ready {
            problems.push(error(1, watchdog::ADVICE));
        }
        match b.session() {
            Ok(s) => {
                r.line(format!("Session: {s:?}"));
                r.data["session"] = json!(format!("{s:?}"));
                if !s.can_change() {
                    problems.push(failure(TransitionError::Session(s), None));
                }
            }
            Err(e) => problems.push(backend(e)),
        }
        let t = b.topology().map_err(backend);
        if let Ok(t) = &t {
            r.displays(t, verbose);
            if t.active().next().is_none() {
                problems.push(error(4, "No active display"));
            }
            for (i, o) in t.outputs.iter().enumerate() {
                match b.modes(&o.key) {
                    Ok(modes) => {
                        r.data["displays"][i]["modes"] = json!(modes);
                        let text = modes
                            .map(|ms| ms.into_iter().map(mode).collect::<Vec<_>>().join(", "))
                            .unwrap_or_else(|| "unknown".into());
                        r.line(format!("{} modes: {text}", label(&o.identity)));
                    }
                    Err(e) => {
                        let Problem(n, msg) = backend(e);
                        problems.push(error(n, format!("{}: {msg}", label(&o.identity))));
                    }
                }
            }
        }
        let t = t.map_err(|e| problems.push(e)).ok();
        r.data["config_valid"] = json!(c.is_ok());
        match c {
            Err(e) => problems.push(e),
            Ok(c) => {
                r.line("Configuration valid");
                if let Some(mqtt) = &c.mqtt {
                    crate::password::warn_transport(mqtt);
                    let anonymous = mqtt.username.is_none();
                    if anonymous {
                        r.line("MQTT password: not needed (no user name)");
                    }
                    match crate::password::stored(&self.dir, &mqtt.device_id) {
                        Ok(stored) => {
                            r.data["password_stored"] = json!(stored);
                            if !anonymous {
                                r.line(if stored {
                                    "MQTT password: stored"
                                } else {
                                    "MQTT password: missing"
                                });
                            }
                        }
                        Err(_) if anonymous => (),
                        Err(e) => problems.push(e),
                    }
                }
                for n in c.profiles.keys() {
                    let title = crate::config::profile_title(&c, n.as_str());
                    let check = t
                        .as_ref()
                        .ok_or_else(|| error(1, "Topology unavailable"))
                        .and_then(|t| validate(b, &c, n, t, false));
                    let mut row = json!({"name":n.as_str(),"valid":check.is_ok()});
                    match check {
                        Ok(_) => r.line(format!("{title} valid")),
                        Err(Problem(code, msg)) => {
                            row["error"] = json!(msg);
                            if title != n.as_str() {
                                r.line(format!("{title} invalid"));
                            }
                            problems.push(error(code, format!("{}: {msg}", n.as_str())));
                        }
                    }
                    r.data["profiles"].as_array_mut().unwrap().push(row);
                }
            }
        }
        let running = match self.ensure_idle() {
            Ok(()) => false,
            Err(TransitionError::Busy) => {
                r.data["unfinished"] = json!(true);
                problems.push(error(1, "A display test is running"));
                true
            }
            Err(e) => {
                problems.push(failure(e, None));
                false
            }
        };
        match self.unfinished() {
            Ok(v) => {
                r.data["unfinished"] = json!(running || v);
                if v && !running {
                    problems.push(error(1, "Unfinished transition"));
                }
            }
            Err(e) => problems.push(e),
        }
        for p in problems {
            r.data["errors"].as_array_mut().unwrap().push(json!(p.1));
            if r.problem.is_none() {
                r.problem = Some(p)
            } else {
                diagnostic(&p.1);
            }
        }
        r
    }

    pub fn engine<'a>(&'a self, storage: &'a dyn Storage) -> TransitionEngine<'a, Self> {
        TransitionEngine {
            backend: &*self.backend,
            clock: self,
            lock: self,
            storage,
            watchdog: self,
        }
    }
    pub fn change(&self, change: Change, verbose: bool) -> Result<Report, Problem> {
        let storage = FileStorage::new(self.dir.clone());
        if matches!(change, Change::Restore(Restore::Extend)) {
            let unavailable = crate::guard_store::GuardStore::unavailable();
            let engine = self.engine(if self.no_state {
                &unavailable
            } else {
                &storage
            });
            return Ok(self.report(engine.restore(Restore::Extend), verbose, None));
        }
        let engine = self.engine(&storage);
        #[cfg(feature = "sim")]
        let cut = crate::guard_store::GuardStore::new(self);
        #[cfg(feature = "sim")]
        let engine = if crate::sim::crash_marker(self).is_some() {
            self.engine(&cut)
        } else {
            engine
        };
        let (recovery, warning) = engine.recover_with_warning();
        if let Some(e) = warning {
            diagnostic(&self.storage_warning(e));
        }
        if let Some(recovery) = recovery {
            if matches!(
                recovery,
                Outcome::Failed { .. } | Outcome::RecoveryFailed { .. }
            ) {
                return Ok(self.report(recovery, verbose, None));
            }
            let previous = self.report(recovery, verbose, None);
            diagnostic(&format!("Startup recovery: {}", previous.data["outcome"]));
            if let Some(p) = previous.problem {
                diagnostic(&p.1);
            }
        }
        let (c, name, m, progress) = match change {
            Change::Restore(restore) => {
                return Ok(self.report(engine.restore(restore), verbose, None));
            }
            Change::Apply {
                path,
                pinned,
                name,
                mode,
                progress,
            } => (
                match pinned {
                    Some(cfg) => *cfg,
                    None => crate::config::load(&path?)?,
                },
                name,
                mode,
                progress,
            ),
        };
        let result = engine.apply(&c, &crate::profile(&name)?, m);
        let initial_warning = result.scaling_warning();
        let mut result = if matches!(
            result,
            Outcome::Applied {
                pending: Some(_),
                ..
            }
        ) {
            #[cfg(feature = "sim")]
            self.supervisor.inject_wait_fault(&self.dir);
            let mut action = None;
            let state = self
                .supervisor
                .take_state()
                .expect("pending requires a completed handshake");
            let deadline = state.deadline();
            let timely = Arc::new(AtomicBool::new(false));
            let input = if progress && !confirmation_event(&name, deadline) {
                action = Some(GuardInput::Cancel);
                None
            } else if matches!(m, ApplyMode::Confirm(_)) {
                Some(confirm(
                    self.supervisor.confirmation_pipe(),
                    timely.clone(),
                    deadline,
                    self.dir.clone(),
                ))
            } else {
                None
            };
            let done = watchdog::guard(self, state, || {
                let checked_at = watchdog::now();
                if action.is_none()
                    && let Some(rx) = &input
                {
                    match rx.try_recv() {
                        Ok(value) => action = Some(value),
                        Err(mpsc::TryRecvError::Disconnected) => action = Some(GuardInput::Cancel),
                        Err(mpsc::TryRecvError::Empty) => {}
                    }
                }
                match action {
                    Some(value) => value,
                    None if !self.supervisor.running() => GuardInput::Lost,
                    None => GuardInput::Wait(checked_at),
                }
            });
            self.supervisor.finish();
            // A peer may finish while our guard is blocked acquiring the
            // mutex, before it samples the input channel again.
            match done.ok_or_else(|| {
                if timely.load(Ordering::Acquire) {
                    error(7, "The test ended without a verified confirmation.")
                } else {
                    error(1, "Transition no longer pending")
                }
            })? {
                Outcome::RolledBack {
                    observed,
                    cause: TransitionError::Expired,
                } if timely.load(Ordering::Acquire) => Outcome::RolledBack {
                    observed,
                    cause: TransitionError::Mismatch,
                },
                result => result,
            }
        } else {
            // A successful handshake can still be followed by failed apply,
            // rollback or publication. Check closure before leaving this guard.
            if let Some(state) = self.supervisor.take_state() {
                let recovery = watchdog::guard(self, state, || GuardInput::Cancel);
                if matches!(
                    result,
                    Outcome::Failed {
                        cause: TransitionError::Plan(PlanError::SnapshotMissing),
                        ..
                    }
                ) && matches!(recovery, Some(Outcome::RolledBack { .. }))
                {
                    self.supervisor.finish();
                    let mut report = self.report(result, verbose, Some(&c));
                    report.problem = Some(error(
                        4,
                        "All displays disconnected during the test. The previous layout was restored when a display returned.",
                    ));
                    return Ok(report);
                }
            }
            self.supervisor.finish();
            result
        };
        if let Outcome::Applied { observed, .. } | Outcome::RolledBack { observed, .. } =
            &mut result
        {
            observed.scaling_warning = observed.scaling_warning.or(initial_warning);
        }
        Ok(self.report(result, verbose, Some(&c)))
    }
    fn storage_warning(&self, e: StorageError) -> String {
        if self.no_state || matches!(e, StorageError::Io(io::ErrorKind::PermissionDenied)) {
            format!("Storage warning: {e:?}. {STATE_ADVICE}")
        } else {
            format!("Storage warning: {e:?}")
        }
    }

    fn report(&self, result: Outcome, verbose: bool, config: Option<&Config>) -> Report {
        let code = outcome(Ok(&result));
        let mut r = Report::default();
        let (name, obs, cause) = match result {
            Outcome::NoChange(o) => ("no_change", o, None),
            Outcome::Applied {
                observed,
                persisted,
                storage_error,
                ..
            } => {
                r.data["persisted"] = json!(persisted);
                if let Some(e) = storage_error {
                    let warning = self.storage_warning(e);
                    diagnostic(&warning);
                    r.data["warning"] = json!(warning);
                }
                ("applied", observed, None)
            }
            Outcome::RolledBack { observed, cause } => ("rolled_back", observed, Some(cause)),
            Outcome::RecoveryFailed { observed, cause } => {
                ("recovery_failed", observed, Some(cause))
            }
            Outcome::Failed { cause, duration } => {
                let last = self.backend.last_read();
                r.problem = Some(match cause {
                    TransitionError::Busy => error(
                        code,
                        "Another transition is running. Answer the test, wait for recovery, or use restore --extend. If the previous command is suspended, resume it or close its console to release the slot.",
                    ),
                    TransitionError::Plan(PlanError::SnapshotMissing)
                        if last.as_ref().is_some_and(|t| t.outputs.is_empty()) =>
                    {
                        error(
                            code,
                            "No display is connected. Pending recovery can continue when a display returns. Retry the command then.",
                        )
                    }
                    _ => describe(cause, last.as_ref(), config),
                });
                r.data = json!({"outcome":"failed","duration_ms":duration.as_millis()});
                return r;
            }
        };
        if let Some(warning) = obs.scaling_warning {
            let message = scaling_message(warning);
            diagnostic(message);
            let previous = r.data["warning"].as_str();
            r.data["warning"] = json!(match previous {
                Some(text) => format!("{text} {message}"),
                None => message.to_owned(),
            });
        }
        r.line(name.replace('_', " "));
        r.data["outcome"] = json!(name);
        r.data["duration_ms"] = json!(obs.duration.as_millis());
        if name == "no_change" {
            r.line("No new save requested");
            r.data["persisted"] = Value::Null;
        }
        if let Some(saved) = r.data["persisted"].as_bool() {
            r.line(format!("Saved for later: {saved}"));
        }
        if let Ok(t) = &obs.topology {
            r.displays(t, verbose);
        }
        if code != 0
            && let Some(e) = cause
        {
            r.problem = Some(error(code, failure(e, None).1));
        }
        r
    }
}
fn confirmation_event(name: &str, deadline: Duration) -> bool {
    let mut out = io::stdout().lock();
    let left = deadline.saturating_sub(watchdog::now());
    let event = json!({"schema_version":1,"event":"confirmation_required","profile":name,"remaining_ms":left.as_millis()});
    !left.is_zero() && writeln!(out, "{event}").and_then(|_| out.flush()).is_ok()
}

fn confirm(
    mut pipe: std::process::ChildStdin,
    timely: Arc<AtomicBool>,
    deadline: Duration,
    _dir: PathBuf,
) -> mpsc::Receiver<GuardInput> {
    diagnostic("Type keep and press Enter to keep this layout. Anything else restores it.");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let ok = io::stdin().lock().take(7).read_line(&mut line).is_ok()
            && matches!(line.as_str(), "keep\n" | "keep\r\n");
        let _ = tx.send(if ok {
            let at = watchdog::now();
            if at < deadline {
                timely.store(true, Ordering::Release);
                #[cfg(feature = "sim")]
                let fault = std::env::var("DISPLAY2MQTT_SIM_FAULT").unwrap_or_default();
                #[cfg(feature = "sim")]
                if fault == "late-forward" {
                    std::thread::sleep((deadline + Duration::from_millis(10)).saturating_sub(at));
                }
                let sent = pipe
                    .write_all(&(at.as_millis() as u64).to_le_bytes())
                    .is_ok();
                #[cfg(feature = "sim")]
                if sent && matches!(fault.as_str(), "keep-receipt" | "late-forward") {
                    let _ = std::fs::write(_dir.join("forwarded"), []);
                }
                #[cfg(feature = "sim")]
                if fault == "delay-local-receipt" {
                    std::thread::sleep(Duration::from_secs(7))
                }
                if !sent {
                    let _ = tx.send(GuardInput::Lost);
                    return;
                }
            }
            GuardInput::Keep(at)
        } else {
            GuardInput::Cancel
        });
    });
    rx
}
