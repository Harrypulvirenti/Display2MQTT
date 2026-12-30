use std::{
    fs, io,
    path::Path,
    thread,
    time::{Duration, Instant},
};

// Direct children are reaped by handle. An orphaned watchdog is not a
// child of the test runner. Both guards must drop their shared locks before
// the fixture can be removed, even after the journal looks finished.
pub fn slot_free(root: &Path) -> io::Result<bool> {
    let slot = match fs::File::open(root.join("Display2MQTT/sim/guard.slot")) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(e),
    };
    match slot.try_lock() {
        Ok(()) => Ok(true),
        Err(fs::TryLockError::WouldBlock) => Ok(false),
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}

pub fn cleanup(root: &Path) {
    let start = Instant::now();
    loop {
        match slot_free(root) {
            Ok(true) => break,
            Ok(false) if start.elapsed() < Duration::from_secs(12) => {
                thread::sleep(Duration::from_millis(25));
            }
            result => {
                // Keep a live guard's files intact, including on test failure.
                if thread::panicking() {
                    eprintln!("Guard slot still unavailable at {root:?} ({result:?})");
                    return;
                }
                panic!("Guard slot still unavailable at {root:?} ({result:?})");
            }
        }
    }
    if let Err(e) = fs::remove_dir_all(root) {
        if thread::panicking() {
            eprintln!("Could not remove test fixture {root:?}: {e}");
        } else {
            panic!("Could not remove test fixture {root:?}: {e}");
        }
    }
}

use std::process::{Child, Command};
// Keep every long-lived process owned until reaped, even if a broker
// assertion or a deadline panics before the normal shutdown sequence.
pub struct OwnedChild(Option<Child>);
impl std::ops::Deref for OwnedChild {
    type Target = Child;
    fn deref(&self) -> &Child {
        self.0.as_ref().unwrap()
    }
}
impl std::ops::DerefMut for OwnedChild {
    fn deref_mut(&mut self) -> &mut Child {
        self.0.as_mut().unwrap()
    }
}
impl OwnedChild {
    pub fn wait_with_output(mut self) -> std::io::Result<std::process::Output> {
        self.0.take().unwrap().wait_with_output()
    }
}
impl Drop for OwnedChild {
    fn drop(&mut self) {
        if let Some(p) = &mut self.0 {
            let _ = p.kill();
            let _ = p.wait();
        }
    }
}
pub trait SpawnOwned {
    fn spawn_owned(&mut self) -> OwnedChild;
}
impl SpawnOwned for Command {
    fn spawn_owned(&mut self) -> OwnedChild {
        OwnedChild(Some(self.spawn().unwrap()))
    }
}
