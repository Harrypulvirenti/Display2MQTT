use crate::{output::*, runtime::Runtime};
use display2mqtt_core::{
    sim::{SimBackend, SimStep},
    *,
};
use std::{cell::RefCell, fs, io::Write, path::PathBuf, rc::Rc};

type Layout = Vec<(OutputIdentity, Option<ActiveState>)>;
fn fixture() -> Layout {
    [Technology::DisplayPort, Technology::Hdmi]
        .into_iter()
        .enumerate()
        .map(|(i, technology)| {
            (
                OutputIdentity {
                    technology,
                    hardware_id: Some(format!("ABC123{}", 4 + i)),
                    friendly_name: Some(format!("Panel {}", i + 1)),
                    device_path: Some(format!("fixture-{i}")),
                    adapter_path: None,
                    connector_instance: Some(i as u32),
                },
                Some(ActiveState {
                    mode: DisplayMode {
                        resolution: Resolution {
                            width: 1920,
                            height: 1080,
                        },
                        refresh: RefreshRate::new(60000, 1001).unwrap(),
                    },
                    position: Position {
                        x: 1920 * i as i32,
                        y: 0,
                    },
                    primary: i == 0,
                    preferences: Some(Preferences::default()),
                    timing: Some(Timing::try_from(format!("v1:fixture-{i}")).unwrap()),
                }),
            )
        })
        .collect()
}
// Tests can keep the virtual desktop and its kernel lock on a different
// volume from the journal, as on Windows.
pub fn desktop(dir: &std::path::Path) -> PathBuf {
    std::env::var_os("DISPLAY2MQTT_SIM_DESKTOP").map_or_else(|| dir.into(), PathBuf::from)
}
pub fn open(changes: bool, emergency: bool) -> Result<Runtime, Problem> {
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Display2MQTT/sim");
    let folder_error = changes && fs::create_dir_all(&dir).is_err();
    let supervisor = Rc::new(crate::watchdog::Supervisor::default());
    let file = desktop(&dir).join("layout.json");
    let fault = std::env::var("DISPLAY2MQTT_SIM_FAULT").unwrap_or_default();
    let no_state = folder_error
        || fault == "state-refused"
        || emergency && std::env::var_os("LOCALAPPDATA").is_none();
    if no_state && !emergency {
        return Err(error(1, crate::runtime::STATE_ADVICE));
    }
    Ok(Runtime {
        backend: Box::new(Device {
            supervisor: supervisor.clone(),
            fault: RefCell::new(fault.clone()),
            initialized: std::cell::Cell::new(false),
            file,
            last: RefCell::default(),
        }),
        dir,
        supervisor,
        watching: false,
        no_state,
        busy: fault == "busy",
    })
}

struct Device {
    supervisor: Rc<crate::watchdog::Supervisor>,
    fault: RefCell<String>,
    initialized: std::cell::Cell<bool>,
    file: PathBuf,
    last: RefCell<Option<Topology>>,
}
impl Device {
    // A simulator operation starts from the published state. An unsuccessful
    // write drops its private candidate, including on the recovery path.
    fn read(&self) -> Result<SimBackend, BackendError> {
        let mut layout: Layout = match fs::read(&self.file) {
            Ok(bytes) => {
                self.initialized.set(true);
                serde_json::from_slice(&bytes).map_err(|_| failed(Operation::Topology))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !self.initialized.get() => {
                fixture()
            }
            Err(_) => return Err(failed(Operation::Topology)),
        };
        if *self.fault.borrow() == "missing" && !layout.is_empty() {
            layout.remove(0);
        }
        Ok(SimBackend::new(Topology {
            outputs: layout
                .into_iter()
                .enumerate()
                .map(|(i, (identity, active))| Output {
                    key: OutputKey::new(1, i as u32),
                    identity,
                    active,
                    hdr_enabled: None,
                })
                .collect(),
        }))
    }
    fn save(&self, candidate: SimBackend, op: Operation) -> Result<(), BackendError> {
        let layout: Layout = candidate
            .current_topology()
            .outputs
            .into_iter()
            .map(|o| (o.identity, o.active))
            .collect();
        let tmp = self
            .file
            .with_extension(format!("{}.tmp", std::process::id()));
        let mut f = fs::File::create_new(&tmp).map_err(|_| failed(op))?;
        let write = || -> std::io::Result<()> {
            f.write_all(&serde_json::to_vec(&layout)?)?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, &self.file)
        };
        if write().is_err() {
            let _ = fs::remove_file(tmp);
            return Err(failed(op));
        }
        self.initialized.set(true);
        Ok(())
    }
}
fn failed(operation: Operation) -> BackendError {
    BackendError {
        operation,
        kind: BackendErrorKind::Failure,
        code: None,
    }
}
impl DisplayBackend for Device {
    fn topology(&self) -> Result<Topology, BackendError> {
        let mut t = self.read()?.topology()?;
        // SimBackend can activate a mode without a prior capture. Model the
        // live signal a driver would report for that mode on the next read.
        for o in &mut t.outputs {
            if let Some(a) = &mut o.active
                && a.timing.is_none()
            {
                let m = a.mode;
                a.timing = Some(
                    Timing::try_from(format!(
                        "v1:fixture-{}x{}-{}",
                        m.resolution.width, m.resolution.height, m.refresh
                    ))
                    .unwrap(),
                );
            }
        }
        self.last.replace(Some(t.clone()));
        Ok(t)
    }
    fn modes(&self, k: &OutputKey) -> Result<Option<Vec<DisplayMode>>, BackendError> {
        self.read()?.modes(k)
    }
    fn validate(&self, p: &Plan) -> Result<(), BackendError> {
        let b = self.read()?;
        if *self.fault.borrow() == "refused" {
            b.push(SimStep::Fail(BackendError {
                kind: BackendErrorKind::ValidationFailed,
                ..failed(Operation::Validate)
            }));
        }
        b.validate(p)
    }
    fn apply(&self, p: &Plan, s: Persistence) -> Result<(), BackendError> {
        if matches!(
            self.fault.borrow().as_str(),
            "no-ready" | "ready-timeout" | "die-before-apply"
        ) {
            fs::write(self.file.with_file_name("applied"), []).unwrap();
        }
        if s == Persistence::Temporary && !self.supervisor.can_submit() {
            return Err(failed(Operation::Apply));
        }
        let b = self.read()?;
        let mut fault = self.fault.borrow_mut();
        if *fault == "pause-apply" {
            let start = std::time::Instant::now();
            fs::write(self.file.with_file_name("apply-paused"), []).unwrap();
            while !crate::daemon::stop_requested() {
                if start.elapsed() >= std::time::Duration::from_secs(8) {
                    return Err(failed(Operation::Apply));
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            fault.clear();
        }
        match fault.as_str() {
            "rollback" => b.push(SimStep::Fail(failed(Operation::Apply))),
            "recovery" => b.push(SimStep::Partial(Topology { outputs: vec![] })),
            "unsaved" if s == Persistence::Save => b.push(SimStep::Fail(failed(Operation::Apply))),
            _ => return b.apply(p, s).and_then(|_| self.save(b, Operation::Apply)),
        }
        fault.clear();
        b.apply(p, s)?;
        self.save(b, Operation::Apply)
    }
    fn extend_all(&self) -> Result<(), BackendError> {
        let b = self.read()?;
        let fault = self.fault.borrow();
        let pause = |point| {
            if *fault == point {
                fs::write(self.file.with_file_name("paused"), []).unwrap();
                std::thread::sleep(std::time::Duration::from_secs(10));
            }
        };
        pause("before-extend");
        if *fault == "refuse-extend" {
            return Err(failed(Operation::ExtendAll));
        }
        b.extend_all()?;
        self.save(b, Operation::ExtendAll)?;
        pause("after-extend");
        Ok(())
    }
    fn session(&self) -> Result<SessionState, BackendError> {
        Ok(
            if *self.fault.borrow() == "remote"
                || self.file.with_file_name("session-unavailable").exists()
            {
                SessionState::Remote
            } else {
                SessionState::Console
            },
        )
    }
}
impl crate::runtime::Device for Device {
    fn last_read(&self) -> Option<Topology> {
        self.last.borrow().clone()
    }
}

// Crash at a durable journal boundary while still owning the real file lock.
pub fn crash_marker(rt: &Runtime) -> Option<String> {
    let role = if rt.watching { "child" } else { "parent" };
    std::env::var("DISPLAY2MQTT_SIM_FAULT")
        .ok()?
        .strip_prefix(&format!("crash-{role}-"))
        .map(str::to_owned)
}
pub fn delay_survivor(rt: &Runtime) {
    if std::env::var("DISPLAY2MQTT_SIM_FAULT").is_ok_and(|f| f.starts_with("crash-"))
        && crash_marker(rt).is_none()
    {
        let start = std::time::Instant::now();
        while !rt.dir.join("cut").exists() && start.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
}
