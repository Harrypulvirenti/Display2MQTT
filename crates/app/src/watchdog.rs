//! The only unlocked journal read in the handshake is read-only. The parent
//! holds the engine lock until it has either applied or restored the old entry.
use crate::runtime::{Runtime, open};
use display2mqtt_core::*;
use std::{
    cell::RefCell,
    fs,
    io::{self, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[cfg(all(windows, not(feature = "sim")))]
use display2mqtt_windows::watch as platform;
#[cfg(any(not(windows), feature = "sim"))]
#[path = "portable.rs"]
mod platform;
pub use platform::{Guard, lock, now};
pub const ADVICE: &str =
    "Recovery watchdog unavailable. Start display2mqtt from a normal console window.";
const STEP: Duration = Duration::from_millis(25);

#[derive(Default)]
pub struct Supervisor {
    child: RefCell<Option<Child>>,
    state: RefCell<Option<GuardState>>,
    slot: RefCell<Option<platform::Slot>>,
}
impl Supervisor {
    pub fn confirmation_pipe(&self) -> std::process::ChildStdin {
        self.child
            .borrow_mut()
            .as_mut()
            .unwrap()
            .stdin
            .take()
            .unwrap()
    }
    pub fn take_state(&self) -> Option<GuardState> {
        self.state.take()
    }
    #[cfg(any(windows, feature = "sim"))]
    pub fn can_submit(&self) -> bool {
        let unattended = self.child.borrow().is_none();
        unattended
            || (self
                .state
                .borrow()
                .as_ref()
                .is_some_and(|s| now() < s.deadline())
                && self.running())
    }
    pub fn running(&self) -> bool {
        self.child
            .borrow_mut()
            .as_mut()
            .is_none_or(|c| matches!(c.try_wait(), Ok(None)))
    }
    #[cfg(feature = "sim")]
    pub fn inject_wait_fault(&self, dir: &Path) {
        if fault("disconnect-and-lose-child") {
            let layout = crate::sim::desktop(dir).join("layout.json");
            fs::copy(&layout, dir.join("before-loss")).unwrap();
            fs::write(layout, b"[]").unwrap();
        }
        if fault("disconnect-and-lose-child") || fault("die-during-wait") || fault("lose-both") {
            let mut slot = self.child.borrow_mut();
            let child = slot.as_mut().unwrap();
            child.kill().unwrap();
            child.wait().unwrap();
            if fault("disconnect-and-lose-child") {
                fs::write(dir.join("child-exited"), []).unwrap();
            }
            if fault("lose-both") {
                std::process::exit(42)
            }
        }
        if fault("stall-wait") {
            // Let the watchdog enforce expiry before the foreground can act.
            let start = Instant::now();
            while self.running() && start.elapsed() < Duration::from_secs(8) {
                thread::sleep(STEP);
            }
        }
    }
    pub fn finish(&self) {
        if let Some(mut c) = self.child.take() {
            // EOF also wakes the portable watcher after a successful commit.
            drop(c.stdin.take());
            let start = Instant::now();
            while matches!(c.try_wait(), Ok(None)) && start.elapsed() < Duration::from_secs(2) {
                thread::sleep(STEP);
            }
        }
    }
}
fn launch(id: Option<TransitionId>, deadline: Duration) -> io::Result<Child> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg("__watchdog")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    platform::configure(&mut cmd);
    let mut child = cmd.spawn()?;
    let result = (|| {
        let token = platform::parent_token(&child)?;
        let input = child.stdin.as_mut().unwrap();
        input.write_all(&token.to_le_bytes())?;
        input.write_all(&[u8::from(id.is_some())])?;
        input.write_all(&id.unwrap_or(TransitionId([0; 16])).0)?;
        let mut pipe = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::Builder::new().spawn(move || {
            let mut byte = [0];
            let _ = tx.send(pipe.read_exact(&mut byte).is_ok() && byte == [1]);
        })?;
        let limit = Instant::now();
        while limit.elapsed() < Duration::from_secs(5) && now() < deadline {
            match rx.recv_timeout(STEP) {
                Ok(true) if id.is_none() || child.try_wait()?.is_none() => return Ok(()),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                _ => break,
            }
        }
        Err(io::Error::other(ADVICE))
    })();
    if let Err(e) = result {
        // No acknowledgement was sent, so this child cannot own a rollback.
        stop(&mut child);
        return Err(e);
    }
    Ok(child)
}
fn stop(child: &mut Child) {
    let _ = child.kill();
    let start = Instant::now();
    while matches!(child.try_wait(), Ok(None)) && start.elapsed() < Duration::from_millis(250) {
        thread::sleep(STEP);
    }
}
pub fn probe() -> bool {
    let start = Instant::now();
    let Ok(mut child) = launch(None, Duration::MAX) else {
        return false;
    };
    while start.elapsed() < Duration::from_secs(5) {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => thread::sleep(STEP),
            Err(_) => break,
        }
    }
    stop(&mut child);
    false
}
fn pending(dir: &Path, id: TransitionId) -> Option<GuardState> {
    GuardState::new(id, FileStorage::new(dir.into()).inspect_journal().ok()??)
}
impl Watchdog for Runtime {
    fn ensure_idle(&self) -> Result<(), TransitionError> {
        match platform::occupied(&self.dir) {
            Ok(false) => Ok(()),
            Ok(true) => Err(TransitionError::Busy),
            Err(_) => Err(TransitionError::LockUnavailable),
        }
    }
    fn retire(&self) {
        if platform::retire(&self.dir)
            .or_else(|_| platform::retire(&self.dir))
            .is_err()
        {
            if self.watching {
                let _ = log(&self.dir, "retirement failed");
            } else {
                crate::output::diagnostic(
                    "Cannot signal watchdog retirement. Check the display layout and run doctor from a normal console.",
                );
            }
        }
    }
    fn retired(&self) -> bool {
        self.supervisor
            .slot
            .borrow()
            .as_ref()
            .is_some_and(platform::retired)
    }
    fn start_ready(&self, id: TransitionId) -> bool {
        let Some(state) = pending(&self.dir, id) else {
            return false;
        };
        let Ok(slot) = platform::claim(&self.dir) else {
            return false;
        };
        let Ok(mut child) = launch(Some(id), state.deadline()) else {
            return false;
        };
        if child.stdin.as_mut().unwrap().write_all(&[1]).is_err() {
            stop(&mut child);
            return false;
        }
        #[cfg(feature = "sim")]
        if fault("die-before-apply") {
            stop(&mut child);
        }
        if !matches!(child.try_wait(), Ok(None)) {
            return false;
        }
        self.supervisor.slot.replace(Some(slot));
        self.supervisor.state.replace(Some(state));
        self.supervisor.child.replace(Some(child));
        true
    }
}
#[cfg(feature = "sim")]
fn fault(value: &str) -> bool {
    std::env::var("DISPLAY2MQTT_SIM_FAULT").as_deref() == Ok(value)
}

pub fn child() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut token = [0; 8];
    let mut kind = [0];
    let mut id = TransitionId([0; 16]);
    input.read_exact(&mut token)?;
    input.read_exact(&mut kind)?;
    input.read_exact(&mut id.0)?;
    let parent = platform::parent(u64::from_le_bytes(token))?;
    #[cfg(feature = "sim")]
    if fault("no-ready") {
        return Err(io::Error::other(ADVICE));
    }
    if kind == [0] {
        io::stdout().write_all(&[1])?;
        io::stdout().flush()?;
        #[cfg(feature = "sim")]
        if fault("probe-stuck") {
            thread::sleep(Duration::from_secs(7))
        }
        return Ok(());
    }
    if kind != [1] {
        return Err(io::Error::other(ADVICE));
    }
    let mut rt = open(true, false).map_err(|_| io::Error::other(ADVICE))?;
    rt.supervisor.slot.replace(Some(platform::join(&rt.dir)?));
    let state = pending(&rt.dir, id).ok_or_else(|| io::Error::other(ADVICE))?;
    rt.watching = true;
    // The parent holds the mutex. Do not enter guard_step until the pipe
    // acknowledges readiness or closes, even if the parent dies mid-handshake.
    #[cfg(feature = "sim")]
    let silent = fault("ready-timeout");
    #[cfg(not(feature = "sim"))]
    let silent = false;
    let mut ack = [0];
    let ready = silent
        || io::stdout()
            .write_all(&[1])
            .and_then(|_| io::stdout().flush())
            .is_ok();
    // No acknowledgement means no apply. A delayed child must never
    // enter a subsequent test after its own parent died during startup.
    if !ready || input.read_exact(&mut ack).is_err() || ack != [1] {
        return Ok(());
    }
    drop(input);
    // A single complete frame survives the writer's death. Both the
    // acknowledgement and the timestamp use the existing private pipe.
    let (tx, rx) = mpsc::channel();
    let listening = thread::Builder::new()
        .spawn(move || {
            let mut bytes = [0; 8];
            if io::stdin().read_exact(&mut bytes).is_ok() {
                let _ = tx.send(Duration::from_millis(u64::from_le_bytes(bytes)));
            }
        })
        .is_ok();
    let mut received = None;
    let result = guard(&rt, state, || {
        if let Some(at) = received {
            return GuardInput::Keep(at);
        }
        let checked_at = now();
        match rx.try_recv() {
            Ok(at) => {
                received = Some(at);
                GuardInput::Keep(at)
            }
            Err(mpsc::TryRecvError::Empty) if listening => {
                if platform::running(&parent) {
                    GuardInput::Watch(checked_at)
                } else {
                    // A completed pipe write can outlive its writer. Let the
                    // reader drain it before treating process exit as loss.
                    received = rx.recv_timeout(Duration::from_millis(100)).ok();
                    received.map_or(GuardInput::Lost, GuardInput::Keep)
                }
            }
            _ => GuardInput::Lost,
        }
    });
    let message = match result {
        Some(Outcome::RolledBack { .. }) => "restored",
        Some(Outcome::Applied { .. }) => "committed",
        None => return Ok(()),
        _ => "recovery failed",
    };
    log(&rt.dir, message)
}
pub fn guard(
    rt: &Runtime,
    mut state: GuardState,
    mut input: impl FnMut() -> GuardInput,
) -> Option<Outcome> {
    let store = crate::guard_store::GuardStore::new(rt);
    let engine = rt.engine(&store);
    #[cfg(feature = "sim")]
    crate::sim::delay_survivor(rt);
    #[cfg(feature = "sim")]
    let mut input = {
        let deadline = state.deadline();
        let mut trace = fault("late-forward");
        if trace {
            platform::HANDOFF_LIMIT
                .set(deadline + Duration::from_millis(50))
                .unwrap();
        }
        move || {
            let event = input();
            if trace && let GuardInput::Keep(at) = event {
                trace = false;
                let received = now();
                assert!(at < deadline);
                let name = if rt.watching {
                    "peer-receipt"
                } else {
                    "local-receipt"
                };
                fs::write(
                    rt.dir.join(name),
                    (received - deadline).as_millis().to_string(),
                )
                .unwrap();
            }
            event
        }
    };
    loop {
        match engine.guard_step(&mut state, input()) {
            GuardDecision::Leave => return None,
            GuardDecision::Done(result) => return Some(result),
            GuardDecision::Wait(delay) => thread::sleep(delay),
        }
    }
}
fn log(dir: &Path, message: &str) -> io::Result<()> {
    // One fixed vocabulary entry per recovery. Never include a path or a native error.
    let path = dir.join("watchdog.log");
    if path.symlink_metadata().is_ok_and(|m| !m.is_file()) {
        return Err(io::Error::other("Invalid log"));
    }
    let line = format!("{} {message}\n", now().as_millis());
    let append = path
        .metadata()
        .is_ok_and(|m| m.len() + line.len() as u64 <= 4096);
    fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(!append)
        .append(append)
        .open(path)?
        .write_all(line.as_bytes())
}
