//! Foreground and windowless daemon. Only configuration crosses into the agent's worker.
//! Runtime owns thread-local backend and watchdog state.
#[cfg(any(windows, feature = "sim"))]
pub(crate) mod control;
pub(crate) mod files;
#[cfg(any(windows, feature = "sim"))]
pub(crate) mod installer;
#[cfg(any(windows, feature = "sim"))]
pub(crate) mod maintenance;
mod retry;
use crate::{
    output::{Problem, Report, error},
    runtime::{self, Runtime},
};
use display2mqtt_core::*;
use display2mqtt_mqtt::{
    Agent, ClientOptions, ComponentList, ErrorCode, ProfileApplier, StateReader,
};
use files::{Entities, event};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

static STOP: AtomicBool = AtomicBool::new(false);

#[cfg(feature = "sim")]
pub(crate) fn stop_requested() -> bool {
    STOP.load(Ordering::Acquire)
}

pub fn stop() -> Result<Report, Problem> {
    #[cfg(all(windows, not(feature = "sim")))]
    {
        let sent = match control::stop(Duration::from_secs(30)) {
            Ok(sent) => sent,
            Err(report) => return Ok(report),
        };
        Ok(Report::new(
            if sent {
                "Daemon stopped"
            } else {
                "No daemon running"
            },
            serde_json::json!({"running":false}),
        ))
    }
    #[cfg(any(not(windows), feature = "sim"))]
    Err(error(1, "unsupported platform"))
}

fn file_pause(duration: Duration) -> bool {
    event("Retrying file access", None);
    let mut delay = duration;
    pause(&mut delay);
    !STOP.load(Ordering::Acquire)
}

fn stopped() -> Report {
    Report::new("Daemon stopped", serde_json::json!({"stopped":true}))
}

pub fn run(
    background: bool,
    path: impl FnOnce() -> Result<PathBuf, Problem>,
) -> Result<Report, Problem> {
    #[cfg(all(windows, not(feature = "sim")))]
    if let Err(problem) = maintenance::admit(std::path::Path::new("")) {
        if let Ok(dir) = display2mqtt_windows::state_dir(false) {
            files::install(&dir);
            files::event(maintenance::BUSY, None);
        }
        return Err(problem);
    }
    #[cfg(all(windows, not(feature = "sim")))]
    let pump = display2mqtt_windows::lifecycle::Pump::start(&STOP, !background);
    #[cfg(all(windows, not(feature = "sim")))]
    let rt = if background && pump.is_ok() {
        let dir = retry::attempt(|| display2mqtt_windows::state_dir(true), file_pause);
        if STOP.load(Ordering::Acquire) {
            return Ok(stopped());
        }
        crate::windows::with_dir(dir.map_err(|_| error(1, runtime::STATE_ADVICE))?, false)
    } else {
        runtime::open(true, false)?
    };
    #[cfg(any(not(windows), feature = "sim"))]
    let rt = runtime::open(true, false)?;
    files::install(&rt.dir);
    // Keep the final log entry ordered before the next daemon can start.
    let mut lease = None;
    let result = (|| {
        #[cfg(all(windows, not(feature = "sim")))]
        let pump = pump.map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                error(
                    9,
                    "Display2MQTT daemon is already running in this state folder.",
                )
            } else {
                error(
                    1,
                    "Cannot start the Windows notification window or stop event.",
                )
            }
        })?;
        #[cfg(any(not(windows), feature = "sim"))]
        ctrlc::set_handler(|| STOP.store(true, Ordering::Release))
            .map_err(|_| error(1, "Cannot install Ctrl+C handler"))?;
        #[cfg(any(windows, feature = "sim"))]
        maintenance::admit(&rt.dir).inspect_err(|_| event(maintenance::BUSY, None))?;
        let claim = files::singleton(&rt.dir, |d| background && file_pause(d));
        if STOP.load(Ordering::Acquire) {
            return Ok(());
        }
        lease = Some(claim?);
        #[cfg(any(windows, feature = "sim"))]
        maintenance::admit(&rt.dir).inspect_err(|_| event(maintenance::BUSY, None))?;
        event("started", None);
        let path = path().and_then(|p| {
            std::path::absolute(p).map_err(|_| error(3, "Cannot resolve configuration path"))
        });
        let status = rt.dir.join("daemon-status.json");
        let result = serve(rt, path, background);
        let _ = files::clear_status(&status);
        #[cfg(all(windows, not(feature = "sim")))]
        pump.finish()
            .map_err(|_| error(1, "Windows notification thread failed."))?;
        result
    })();
    match &result {
        Ok(()) => event("stopped", None),
        Err(problem) => files::failure(problem),
    }
    drop(lease);
    result.map(|()| stopped())
}
fn serve(rt: Runtime, path: Result<PathBuf, Problem>, background: bool) -> Result<(), Problem> {
    recover(&rt);
    if STOP.load(Ordering::Acquire) {
        return Ok(());
    }
    let path = path?;
    let launch = background
        .then(|| {
            std::env::var("DISPLAY2MQTT_LAUNCH_ID")
                .ok()?
                .parse::<u32>()
                .ok()
        })
        .flatten();
    let mut snapshot = json!({
        "schema_version":1,"maintenance":1,"config_revision":null,"config_path":path.to_str(),
        "connected":false,"profile":null,"last_error":null,"started":false,"launch":launch,
    });
    let status = Status::start(rt.dir.clone(), snapshot.clone());
    #[cfg(feature = "sim")]
    if std::env::var("DISPLAY2MQTT_SIM_FAULT").as_deref() == Ok("restart-late") {
        // The test releases startup after observing the restart timeout.
        std::fs::File::open(rt.dir.join("startup-gate"))
            .unwrap()
            .lock()
            .unwrap();
    }
    let text = retry::attempt(
        || std::fs::read_to_string(&path),
        |d| background && file_pause(d),
    );
    if STOP.load(Ordering::Acquire) {
        return Ok(());
    }
    let invalid = || error(3, "Cannot load daemon configuration. Run config validate.");
    let cfg = loaded(&text.map_err(|_| invalid())?, &mut snapshot).map_err(|e| {
        if e.0 == TOO_MANY_APPROVED_PROFILES {
            error(3, TOO_MANY_APPROVED_PROFILES)
        } else {
            invalid()
        }
    })?;
    status.update(&snapshot);
    let mqtt = cfg
        .mqtt
        .as_ref()
        .ok_or_else(|| error(3, "Missing MQTT settings"))?;
    let topics = ClientOptions::validate_settings(mqtt).map_err(|e| error(3, e))?;
    let (entities, previous) = Entities::open(rt.dir.join("entities.json"), mqtt, &topics);
    let password = match std::env::var("DISPLAY2MQTT_MQTT_PASSWORD") {
        Ok(value) if !value.is_empty() => Some(value),
        Ok(_) | Err(std::env::VarError::NotPresent) if mqtt.username.is_none() => None,
        Ok(_) | Err(std::env::VarError::NotPresent) => {
            let mut delay = Duration::from_secs(1);
            loop {
                if STOP.load(Ordering::Acquire) {
                    return Ok(());
                }
                match crate::password::load(&rt.dir, &mqtt.device_id) {
                    Ok(Some(value)) => break Some(value),
                    Ok(None) => {
                        const MISSING: &str =
                            "No MQTT password stored. Run display2mqtt config set-password.";
                        event(MISSING, None);
                        return Err(error(3, MISSING));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                        return Err(error(
                            3,
                            "Invalid stored MQTT password. Run display2mqtt config set-password.",
                        ));
                    }
                    Err(_) => {
                        if delay == Duration::from_secs(1) {
                            event("Cannot read MQTT password. Retrying.", None);
                        }
                        pause(&mut delay);
                    }
                }
            }
        }
        Err(_) => return Err(error(3, "Invalid MQTT password encoding")),
    };
    let agent = Agent::new(
        &cfg,
        ClientOptions {
            previous,
            password,
            ..Default::default()
        },
    )
    .map_err(|e| error(3, e))?;
    let mut reader = Reader {
        rt,
        entities,
        status,
        snapshot,
    };
    // Agent::run may detach its worker when MQTT shutdown times out. The
    // sole sender lives in the applier until the last engine call returns.
    let (lifetime, finished) = mpsc::channel();
    let result = agent.run(
        Applier {
            cfg: cfg.clone(),
            _lifetime: lifetime,
        },
        &mut reader,
        &STOP,
    );
    let _ = finished.recv();
    result.map_err(|_| error(1, "MQTT shutdown or worker failure"))
}

fn reason(e: &TransitionError) -> &'static str {
    use TransitionError::*;
    match e {
        Busy => "busy",
        LockUnavailable => "lock unavailable",
        Session(SessionState::Remote) => "remote session",
        Session(SessionState::Disconnected) => "disconnected session",
        Session(_) => "session unavailable",
        Backend(b) => match b.kind {
            BackendErrorKind::AccessDenied => "access denied",
            BackendErrorKind::SessionUnavailable => "session unavailable",
            BackendErrorKind::ValidationFailed => "validation failed",
            BackendErrorKind::TopologyChanged => "topology changed",
            _ => "display API error",
        },
        Plan(PlanError::Missing(_) | PlanError::SnapshotMissing) => "display missing",
        Plan(_) => "display plan refused",
        Storage(StorageError::Corrupt) => "damaged journal set aside",
        Storage(StorageError::JournalMayReplay) => "journal closure pending",
        Storage(_) => "journal unavailable",
        Changed => "topology changed",
        Mismatch => "readback mismatch",
        Interrupted => "interrupted",
        _ => "transition failed",
    }
}

// Recovery owns the layout decision, including retrying a failed close.
// Only an unfinished recovery can block a new job. A warning about a
// secondary copy of an accepted layout does not invalidate the commit.
fn recovery_step(engine: &TransitionEngine<'_, Runtime>) -> Option<Outcome> {
    let (result, warning) = engine.recover_with_warning();
    if warning.is_some() {
        event("storage warning", None);
    }
    let result = result?;
    // A verified change with an unfinished entry cannot count as a
    // successful MQTT command. Only standalone extension can leave its
    // marker behind with an ordinary I/O error instead of JournalMayReplay.
    let pending = |error| {
        error == StorageError::JournalMayReplay
            || match engine.storage.inspect_journal() {
                Ok(entry) => entry.is_some_and(|j| j.state.unfinished()),
                Err(_) => true,
            }
    };
    let (observed, error) = match &result {
        Outcome::Failed { .. } | Outcome::RecoveryFailed { .. } => return Some(result),
        Outcome::RolledBack {
            observed,
            cause: TransitionError::Storage(e @ StorageError::JournalMayReplay),
        } => (observed, *e),
        Outcome::Applied {
            observed,
            storage_error: Some(e),
            ..
        } if pending(*e) => (observed, *e),
        _ => {
            record(&result);
            return None;
        }
    };
    Some(Outcome::Failed {
        cause: TransitionError::Storage(error),
        duration: observed.duration,
    })
}

fn recover(rt: &Runtime) {
    let storage = FileStorage::new(rt.dir.clone());
    let engine = rt.engine(&storage);
    let mut last = None;
    let mut delay = Duration::from_secs(1);
    while !STOP.load(Ordering::Acquire) {
        let Some(Outcome::Failed { cause, .. } | Outcome::RecoveryFailed { cause, .. }) =
            recovery_step(&engine)
        else {
            return;
        };
        let cause = reason(&cause);
        if last != Some(cause) {
            event(cause, None);
            last = Some(cause)
        }
        pause(&mut delay);
    }
}

fn pause(delay: &mut Duration) {
    let until = Instant::now() + *delay;
    while !STOP.load(Ordering::Acquire) && Instant::now() < until {
        thread::sleep(
            until
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(50)),
        )
    }
    *delay = (*delay * 2).min(Duration::from_secs(30));
}

// Keep retrying even during credential waits and slow broker handshakes.
// Keep the previous publication live through atomic replacement. A failed
// replacement drops its lock even if the old JSON cannot be removed.
struct Status {
    changes: Option<mpsc::Sender<Value>>,
    writer: Option<thread::JoinHandle<()>>,
}
impl Status {
    fn start(dir: PathBuf, mut data: Value) -> Self {
        let (changes, rx) = mpsc::channel();
        let writer = thread::Builder::new()
            .spawn(move || {
                let initial = Duration::from_millis(100);
                let mut delay = initial;
                let mut published = files::Publication::publish(&dir, &mut data);
                loop {
                    if published.is_ok() {
                        let Ok(next) = rx.recv() else { break };
                        data = next;
                        delay = initial;
                    } else {
                        event("daemon status write failed", None);
                        let end = Instant::now() + delay;
                        loop {
                            match rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
                                Ok(next) => data = next,
                                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                                Err(mpsc::RecvTimeoutError::Timeout) => break,
                            }
                        }
                        delay = (delay * 2).min(Duration::from_secs(5));
                    }
                    published = files::Publication::publish(&dir, &mut data);
                }
            })
            .ok();
        Self {
            changes: Some(changes),
            writer,
        }
    }
    fn update(&self, data: &Value) {
        if let Some(tx) = &self.changes {
            let _ = tx.send(data.clone());
        }
    }
}
impl Drop for Status {
    fn drop(&mut self) {
        self.changes.take();
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}
struct Reader {
    status: Status,
    snapshot: Value,
    rt: Runtime,
    entities: Entities,
}
impl StateReader for Reader {
    fn agent_started(&mut self) {
        self.snapshot["started"] = json!(true);
        self.status.update(&self.snapshot);
        event("MQTT agent running", None)
    }
    fn agent_status(
        &mut self,
        ready: bool,
        connection: Option<&'static str>,
        error: Option<ErrorCode>,
        profile: Option<&str>,
    ) {
        let last = if let Some(code) = connection {
            json!(code)
        } else {
            json!(error)
        };
        if self.snapshot["connected"] != ready
            || self.snapshot["profile"].as_str() != profile
            || self.snapshot["last_error"] != last
        {
            self.snapshot["connected"] = json!(ready);
            self.snapshot["profile"] = json!(profile);
            self.snapshot["last_error"] = last;
            self.status.update(&self.snapshot);
        }
    }
    #[cfg(all(windows, not(feature = "sim")))]
    fn take_refresh(&mut self) -> Option<bool> {
        Some(display2mqtt_windows::lifecycle::take_refresh())
    }
    fn read(&mut self) -> Result<(Topology, SessionState), ErrorCode> {
        let b = &self.rt.backend;
        let t = b.topology().map_err(|_| ErrorCode::Internal)?;
        Ok((t, b.session().unwrap_or(SessionState::Unknown)))
    }
    fn obsolete_discovery(&self) -> Option<&str> {
        self.entities.pending.first().map(String::as_str)
    }
    fn discovery_removed(&mut self) {
        if self.entities.removed().is_err() {
            event("entities write failed", None)
        }
    }
    fn before_discovery(&mut self) {
        self.entities.prepare();
    }
    fn discovery_published(&mut self, list: &ComponentList) {
        if self.entities.save(list).is_err() {
            event("entities write failed", None)
        }
    }
}

struct Applier {
    cfg: Config,
    _lifetime: mpsc::Sender<()>,
}
impl ProfileApplier for Applier {
    // Agent's CommandGate checked unattended and allow_restore against
    // this same immutable configuration before dispatching either job.
    fn apply(&mut self, profile: &str) -> Outcome {
        self.change(Some(profile))
    }
    fn restore_known_good(&mut self) -> Outcome {
        self.change(None)
    }
}
impl Applier {
    fn change(&self, profile: Option<&str>) -> Outcome {
        let result = self.execute(profile);
        record(&result);
        result
    }
    fn execute(&self, profile: Option<&str>) -> Outcome {
        let Ok(rt) = runtime::open(true, false) else {
            return Outcome::Failed {
                cause: TransitionError::LockUnavailable,
                duration: Duration::ZERO,
            };
        };
        let storage = FileStorage::new(rt.dir.clone());
        let engine = rt.engine(&storage);
        // Another process may have crashed since the daemon came online.
        if let Some(failure) = recovery_step(&engine) {
            return failure;
        }
        // Dispatch already admitted this command. Shutdown cancels the waiter
        // in Agent and lets the entire admitted operation finish.
        match profile {
            Some(name) => match ProfileName::new(name) {
                Ok(name) => engine.apply(&self.cfg, &name, ApplyMode::Permanent),
                Err(_) => Outcome::Failed {
                    cause: TransitionError::Plan(PlanError::UnknownProfile),
                    duration: Duration::ZERO,
                },
            },
            None => engine.restore(Restore::KnownGood),
        }
    }
}
fn record(result: &Outcome) {
    if let Some(warning) = result.scaling_warning() {
        event(runtime::scaling_message(warning), None);
    }
    let (label, duration) = match result {
        Outcome::Applied {
            observed,
            persisted,
            storage_error,
            ..
        } => {
            if storage_error == &Some(StorageError::Corrupt) {
                event("damaged journal set aside", None)
            } else if storage_error.is_some() {
                event("storage warning", None)
            }
            if !persisted {
                event("layout not saved", None)
            }
            ("applied", observed.duration)
        }
        Outcome::NoChange(o) => ("unchanged", o.duration),
        Outcome::RolledBack { observed, .. } => ("rolled back", observed.duration),
        Outcome::RecoveryFailed { observed, .. } => ("recovery failed", observed.duration),
        Outcome::Failed { duration, cause } => (reason(cause), *duration),
    };
    event(label, Some(duration))
}

fn loaded(text: &str, snapshot: &mut Value) -> Result<Config, ConfigError> {
    let config = Config::parse(text)?;
    snapshot["runtime_revision"] = json!(crate::config::settings::runtime_revision(text, &config));
    snapshot["config_revision"] = json!(crate::config::settings::revision(text));
    Ok(config)
}

#[test]
fn loaded_revision_survives_file_edit() {
    let path = std::env::current_exe()
        .unwrap()
        .with_file_name(format!("target-revision-{}", std::process::id()));
    let mut file = std::fs::File::create_new(&path).unwrap();
    use std::io::Write;
    let original = "# before\n[displays]\n";
    file.write_all(original.as_bytes()).unwrap();
    drop(file);
    let mut data = json!({});
    loaded(&std::fs::read_to_string(&path).unwrap(), &mut data).unwrap();
    std::fs::write(&path, "# after\n[displays]\n").unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(
        data["config_revision"],
        crate::config::settings::revision(original)
    );
}
