//! Development process protocol. The parent owns the only pipe writer.
//! File locks, unlike sentinel files, disappear even after a forced exit.
use display2mqtt_core::TransitionError;
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

// Each simulated CLI and watchdog has its own process. Both read the same
// absolute deadline from the pending journal.
#[cfg(feature = "sim")]
pub(super) static HANDOFF_LIMIT: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();

pub fn now() -> Duration {
    #[cfg(feature = "sim")]
    {
        let wall = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        // Keep delivery inside the test window even if either guard is
        // descheduled. Resume wall time on a broken or missing handoff.
        if let Some(&limit) = HANDOFF_LIMIT.get()
            && wall < limit + Duration::from_secs(5)
        {
            return wall.min(limit);
        }
        wall
    }
    #[cfg(not(feature = "sim"))]
    {
        Duration::ZERO
    }
}
pub fn configure(_: &mut Command) {}
pub fn parent_token(_: &Child) -> io::Result<u64> {
    Ok(0)
}
pub struct Parent;
pub fn parent(_: u64) -> io::Result<Parent> {
    Ok(Parent)
}
// The portable guard detects parent loss through the pipe reader's EOF.
pub fn running(_: &Parent) -> bool {
    true
}
pub type Guard = File;
fn file(path: &Path) -> io::Result<File> {
    File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
}
pub fn lock(dir: &Path) -> Result<Guard, TransitionError> {
    #[cfg(feature = "sim")]
    if super::fault("mutex-refused") {
        return Err(TransitionError::LockUnavailable);
    }
    #[cfg(feature = "sim")]
    let dir = crate::sim::desktop(dir);
    let f = file(&dir.join("fixture.lock")).map_err(|_| TransitionError::LockUnavailable)?;
    let start = Instant::now();
    loop {
        match f.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) if start.elapsed() < Duration::from_millis(500) => {
                thread::sleep(super::STEP)
            }
            Err(fs::TryLockError::WouldBlock) => return Err(TransitionError::Busy),
            Err(_) => return Err(TransitionError::LockUnavailable),
        }
    }
    #[cfg(feature = "sim")]
    if super::fault("hold-lock") {
        fs::write(dir.join("locked"), []).unwrap();
        thread::sleep(Duration::from_secs(15));
    }
    Ok(f)
}
// Each simulated desktop is one user. Never unlink the slot file:
// guard death releases the OS lock, including after a forced exit.
pub struct Slot {
    _lease: File,
    signal: PathBuf,
}
fn slot_path(dir: &Path) -> PathBuf {
    #[cfg(feature = "sim")]
    let dir = crate::sim::desktop(dir);
    dir.join("guard.slot")
}
pub fn occupied(dir: &Path) -> io::Result<bool> {
    let f = match File::open(slot_path(dir)) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    match f.try_lock() {
        Ok(()) => Ok(false),
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}
pub fn claim(dir: &Path) -> io::Result<Slot> {
    // The engine checked vacancy under the same transition lock.
    let path = slot_path(dir);
    file(&path)?;
    fs::write(path.with_extension("retired"), [])?;
    join(dir)
}
pub fn join(dir: &Path) -> io::Result<Slot> {
    let path = slot_path(dir);
    let lease = File::open(&path)?;
    lease.try_lock_shared()?;
    Ok(Slot {
        _lease: lease,
        signal: path.with_extension("retired"),
    })
}
pub fn retired(slot: &Slot) -> bool {
    slot.signal.metadata().is_ok_and(|m| m.len() > 0)
}
pub fn retire(dir: &Path) -> io::Result<()> {
    if occupied(dir)? {
        fs::write(slot_path(dir).with_extension("retired"), [1])?;
    }
    Ok(())
}
