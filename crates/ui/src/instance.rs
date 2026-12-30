use std::{
    fs::{self, File, TryLockError},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

// Allow ten normal 500 ms polls, including time for the first window to load.
const RESPONSE_WAIT: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_millis(50);

// An exiting instance or an unrelated lock holder may briefly overlap startup.
const LOCK_GRACE: Duration = Duration::from_millis(150);

// Closing a descriptor alone can leave a Unix lock alive in a concurrently
// spawned child until exec. Release it explicitly, even on early returns.
struct Held(File);
impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub struct Owner {
    // Release the PID lease before the lifetime lock on normal shutdown.
    pid: Option<Held>,
    lock: Option<Held>,
    generation: u128,
    request: PathBuf,
    pub initial_shown: Option<SystemTime>,
}

fn lock_file(path: &Path) -> io::Result<File> {
    crate::adapter::direct_open(path, true, true)
}

fn open_lifetime(dir: &Path, create: bool, grace: Instant) -> io::Result<File> {
    let path = dir.join("ui.lock");
    loop {
        match crate::adapter::direct_open(&path, create, create) {
            // Windows can reject the open itself with a sharing or lock violation.
            Err(e)
                if cfg!(windows)
                    && matches!(e.raw_os_error(), Some(32 | 33))
                    && Instant::now() < grace =>
            {
                std::thread::sleep(RETRY)
            }
            result => return result,
        }
    }
}

#[cfg(test)]
pub(crate) fn claim(dir: &Path) -> io::Result<Option<Owner>> {
    claim_mode(dir, false)
}
fn claim_mode(dir: &Path, quiet: bool) -> io::Result<Option<Owner>> {
    claim_retry(dir, quiet, retry)
}
fn retry(deadline: Instant) -> bool {
    if Instant::now() >= deadline {
        return false;
    }
    std::thread::sleep(RETRY);
    true
}
fn claim_retry(
    dir: &Path,
    quiet: bool,
    mut wait: impl FnMut(Instant) -> bool,
) -> io::Result<Option<Owner>> {
    let grace = Instant::now() + LOCK_GRACE;
    let mut owner = Owner {
        generation: SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos(),
        lock: None,
        request: dir.join("ui.show"),
        pid: None,
        initial_shown: None,
    };
    let mut posted = false;
    let deadline = if quiet {
        grace
    } else {
        Instant::now() + RESPONSE_WAIT
    };
    // Even opening the lock can involve a wait. Never move this baseline
    // forward while a manual launch may be creating or renewing ui.show.
    let old_show = if quiet {
        owner.pending().ok().flatten()
    } else {
        None
    };
    let lock = open_lifetime(dir, true, grace)?;
    loop {
        match lock.try_lock() {
            Ok(()) => {
                owner.lock = Some(Held(lock));
                let _ = fs::remove_file(dir.join("ui.pid"));
                clean_generations(dir);
                owner.pid = publish_pid(dir, owner.generation).ok().map(Held);
                // The first manual window covers pending requests. A quiet
                // owner discards only the old stamp, preserving any renewal.
                let covered = if quiet {
                    old_show
                } else {
                    owner.pending().ok().flatten()
                };
                if let Some(stamp) = covered
                    && owner.acknowledge(stamp).is_err()
                {
                    owner.initial_shown = Some(stamp);
                }
                return Ok(Some(owner));
            }
            Err(TryLockError::WouldBlock) if quiet => {
                if !wait(deadline) {
                    return Ok(None);
                }
                continue;
            }
            Err(TryLockError::WouldBlock) => (),
            Err(TryLockError::Error(e)) => return Err(e),
        }
        // A deleting marker may briefly reject access on Windows. Do not
        // renew it on every retry or mistake a timeout for acknowledgement.
        let result = if posted {
            owner.pending().map(|stamp| stamp.is_some())
        } else {
            #[cfg(windows)]
            if let Ok(pid) = read_pid(dir) {
                let _ = display2mqtt_windows::allow_tray_foreground(pid);
            }
            owner.post().map(|()| {
                posted = true;
                true
            })
        };
        match result {
            Ok(false) => return Ok(None),
            Ok(true) if Instant::now() >= deadline => return Err(ErrorKind::TimedOut.into()),
            Err(error) if Instant::now() >= deadline => return Err(error),
            _ => std::thread::sleep(RETRY),
        }
    }
}

impl Owner {
    pub fn pid_published(&self) -> bool {
        self.pid.is_some()
    }
    // Serialise renewals with compare-and-delete, including startup cleanup.
    // No guard is held while sleeping, showing the window or polling at idle.
    fn marker_guard(&self) -> io::Result<Held> {
        let guard = lock_file(&self.request.with_extension("show.lock"))?;
        guard.try_lock()?;
        Ok(Held(guard))
    }

    fn post(&self) -> io::Result<()> {
        let _guard = self.marker_guard()?;
        if let Some(previous) = self.pending()? {
            // The timestamp is a generation, not a wall-clock deadline. Advance
            // even on filesystems that store write times in two-second ticks.
            let next = previous
                .checked_add(Duration::from_secs(2))
                .ok_or_else(|| io::Error::other("Invalid show request time"))?;
            crate::adapter::direct_open(&self.request, true, false)?
                .set_modified(next.max(SystemTime::now()))?;
        } else {
            File::create_new(&self.request)?;
        }
        Ok(())
    }

    pub fn pending(&self) -> io::Result<Option<SystemTime>> {
        match crate::adapter::direct_file(&self.request).and_then(|f| f.metadata()) {
            Ok(m) if m.is_file() && m.len() == 0 => m.modified().map(Some),
            Ok(_) => Err(io::Error::other("Invalid show request")),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn acknowledge(&self, shown: SystemTime) -> io::Result<()> {
        let _guard = self.marker_guard()?;
        if self.pending()? == Some(shown) {
            fs::remove_file(&self.request)?;
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Quit {
    Absent,
    Closed,
    Busy,
}

// Only the new lifetime lock holder can retire earlier generations.
fn clean_generations(dir: &Path) {
    let Ok(files) = dir.read_dir() else { return };
    for file in files.flatten() {
        let name = file.file_name();
        if let Some((id, "pid" | "quit" | "busy")) = name
            .to_str()
            .and_then(|n| n.strip_prefix("ui-"))
            .and_then(|n| n.split_once('.'))
            && id.bytes().all(|b| b.is_ascii_digit())
            && id.parse::<u128>().is_ok()
            && let Ok(f) = crate::adapter::direct_file(&file.path())
            && f.try_lock_shared().is_ok()
        {
            let _ = fs::remove_file(file.path());
        }
    }
}
fn publish_pid(dir: &Path, generation: u128) -> io::Result<File> {
    use std::io::Write;
    // An exclusive Windows file lock prevents reading the locked bytes.
    // Publish the PID separately, after acquiring the lifetime lock.
    let temp = dir.join(format!("ui-{generation}.pid"));
    let mut f = File::create_new(&temp)?;
    let result = writeln!(f, "{} {generation}", std::process::id());
    // A shared lock keeps Windows readers working. A stale PID file after
    // a crash has no owner and fails the reader's exclusive-lock probe.
    let result = result
        .and_then(|_| f.try_lock_shared().map_err(io::Error::from))
        .and_then(|_| fs::rename(&temp, dir.join("ui.pid")));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result.map(|_| f)
}
fn identity(dir: &Path) -> io::Result<(u32, u128)> {
    use std::io::Read;
    let mut s = String::new();
    let file = crate::adapter::direct_file(&dir.join("ui.pid"))?;
    match file.try_lock() {
        Ok(()) => {
            file.unlock()?;
            return Err(ErrorKind::NotFound.into());
        }
        Err(TryLockError::WouldBlock) => (),
        Err(TryLockError::Error(e)) => return Err(e),
    }
    file.take(64).read_to_string(&mut s)?;
    let bad = ErrorKind::InvalidData;
    let (pid, g) = s
        .strip_suffix('\n')
        .and_then(|s| s.split_once(' '))
        .ok_or(bad)?;
    let pid = pid.parse::<u32>().map_err(|_| bad)?;
    if pid == 0 || pid == u32::MAX {
        return Err(bad.into());
    }
    Ok((pid, g.parse().map_err(|_| bad)?))
}
#[cfg(any(windows, test))]
fn read_pid(dir: &Path) -> io::Result<u32> {
    identity(dir).map(|p| p.0)
}

impl Owner {
    fn quit_path(&self) -> PathBuf {
        self.request
            .with_file_name(format!("ui-{}.quit", self.generation))
    }
    pub fn quit_request(&self, busy: bool) -> io::Result<bool> {
        if !self.pid_published() {
            return Ok(false);
        }
        let path = self.quit_path();
        let f = match crate::adapter::direct_file(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        // A timed-out or dead sender cannot leave a shutdown request behind.
        match f.try_lock_shared() {
            Ok(()) => f.unlock().map(|()| false),
            Err(TryLockError::WouldBlock) if busy => {
                fs::rename(&path, path.with_extension("busy"))?;
                Ok(false)
            }
            Err(TryLockError::WouldBlock) => Ok(true),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }
}
fn marker_exists(path: &Path) -> io::Result<bool> {
    match crate::adapter::direct_file(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}
pub fn request_quit(dir: &Path) -> io::Result<Quit> {
    quit_retry(dir, retry)
}
fn quit_retry(dir: &Path, mut wait: impl FnMut(Instant) -> bool) -> io::Result<Quit> {
    let grace = Instant::now() + LOCK_GRACE;
    let lifetime = match open_lifetime(dir, false, grace) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Quit::Absent),
        Err(e) => return Err(e),
    };
    let free = || match lifetime.try_lock_shared() {
        Ok(()) => lifetime.unlock().map(|()| true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(e)) => Err(e),
    };
    // The lifetime lock determines presence. The PID lease only identifies
    // the generation to address, and can be absent at either end of its life.
    let deadline = Instant::now() + RESPONSE_WAIT;
    let generation = loop {
        if free()? {
            return Ok(Quit::Absent);
        }
        if let Ok((_, generation)) = identity(dir) {
            break generation;
        }
        if !wait(deadline) {
            return Err(ErrorKind::TimedOut.into());
        }
    };
    let path = dir.join(format!("ui-{generation}.quit"));
    let busy = path.with_extension("busy");
    if marker_exists(&busy)? {
        fs::remove_file(&busy)?
    }
    // A probe can briefly hold a shared lock. Reopen on contention because
    // another sender may have retired the marker in the meantime.
    let request = loop {
        let request = lock_file(&path)?;
        match request.try_lock() {
            Ok(()) => break Held(request),
            Err(TryLockError::WouldBlock) => {
                drop(request);
                if !wait(deadline) {
                    return Err(ErrorKind::TimedOut.into());
                }
                if free()? || identity(dir).is_ok_and(|(_, current)| current != generation) {
                    return Ok(Quit::Closed);
                }
            }
            Err(TryLockError::Error(e)) => return Err(e),
        }
    };
    let result = (|| {
        loop {
            if marker_exists(&busy)? {
                return Ok(Quit::Busy);
            }
            // A successor may already hold the lock. Never redirect the request.
            if free()? || identity(dir).is_ok_and(|(_, current)| current != generation) {
                return Ok(Quit::Closed);
            }
            if !wait(deadline) {
                return Err(ErrorKind::TimedOut.into());
            }
        }
    })();
    let _ = fs::remove_file(&path);
    let _ = fs::remove_file(busy);
    drop(request);
    result
}

pub enum Start {
    Guarded(Owner),
    Unguarded,
    Exit,
}

#[cfg(test)]
pub fn start(dir: io::Result<PathBuf>) -> io::Result<Start> {
    launch(dir, false, || Ok(false))
}
pub fn launch(
    dir: io::Result<PathBuf>,
    quiet: bool,
    maintenance: impl FnOnce() -> io::Result<bool>,
) -> io::Result<Start> {
    let start = match dir {
        Ok(dir) => match claim_mode(&dir, quiet)? {
            Some(owner) => Start::Guarded(owner),
            None => return Ok(Start::Exit),
        },
        Err(_) => Start::Unguarded,
    };
    // Close the race with the launcher's check. The installer can now see
    // this owner in its second --quit, or we drop the lock before showing UI.
    if quiet && maintenance().unwrap_or(true) {
        return Ok(Start::Exit);
    }
    Ok(start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn simultaneous_starts_request_one_show_and_release_on_exit() {
        const KEY: &str = "DISPLAY2MQTT_TEST_UI_DIR";
        if let Some(dir) = std::env::var_os(KEY) {
            assert!(claim(Path::new(&dir)).unwrap().is_none());
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let owner = claim(dir.path()).unwrap().unwrap();
        assert!(owner.pending().unwrap().is_none());
        let mut children: Vec<_> = (0..3)
            .map(|_| {
                Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "instance::tests::simultaneous_starts_request_one_show_and_release_on_exit",
                    ])
                    .env(KEY, dir.path())
                    .stdout(std::process::Stdio::null())
                    .spawn()
                    .unwrap()
            })
            .collect();
        wait_for(|| {
            if let Some(stamp) = owner.pending().unwrap() {
                owner.acknowledge(stamp).ok();
            }
            children.iter_mut().all(|c| c.try_wait().unwrap().is_some())
        });
        for child in &mut children {
            assert!(child.wait().unwrap().success());
        }
        assert!(owner.pending().unwrap().is_none());
        drop(owner);
        assert!(claim(dir.path()).unwrap().is_some());
    }

    #[test]
    fn refuses_to_consume_an_unrelated_file() {
        let dir = tempfile::tempdir().unwrap();
        let owner = claim(dir.path()).unwrap().unwrap();
        fs::write(dir.path().join("ui.show"), "other").unwrap();
        assert!(owner.pending().is_err());
    }

    #[test]
    fn takeover_if_owner_exits_before_acknowledgement() {
        let dir = tempfile::tempdir().unwrap();
        let owner = claim(dir.path()).unwrap().unwrap();
        std::thread::scope(|scope| {
            let second = scope.spawn(|| claim(dir.path()).unwrap());
            let start = std::time::Instant::now();
            while owner.pending().unwrap().is_none() {
                assert!(start.elapsed().as_secs() < 3);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            drop(owner);
            assert!(second.join().unwrap().is_some());
        });
    }

    #[test]
    fn missing_directory_is_an_error_not_an_existing_instance() {
        let dir = tempfile::tempdir().unwrap();
        assert!(claim(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn only_a_refused_state_folder_allows_unguarded_start() {
        assert!(matches!(
            start(Err(ErrorKind::PermissionDenied.into())),
            Ok(Start::Unguarded)
        ));
        let dir = tempfile::tempdir().unwrap();
        let _owner = claim(dir.path()).unwrap().unwrap();
        fs::write(dir.path().join("ui.show"), "other").unwrap();
        assert!(start(Ok(dir.path().into())).is_err());
    }

    #[test]
    fn unanswered_launch_times_out_instead_of_reporting_success() {
        let dir = tempfile::tempdir().unwrap();
        let _owner = claim(dir.path()).unwrap().unwrap();
        let result = start(Ok(dir.path().into()));
        assert!(matches!(result, Err(e) if e.kind() == ErrorKind::TimedOut));
        assert!(dir.path().join("ui.show").is_file());
    }

    #[test]
    fn transient_marker_error_is_retried() {
        let dir = tempfile::tempdir().unwrap();
        let owner = claim(dir.path()).unwrap().unwrap();
        let marker = dir.path().join("ui.show");
        fs::create_dir(&marker).unwrap();
        std::thread::scope(|scope| {
            let second = scope.spawn(|| start(Ok(dir.path().into())));
            std::thread::sleep(Duration::from_millis(100));
            fs::remove_dir(&marker).unwrap();
            wait_for(|| {
                owner
                    .pending()
                    .unwrap()
                    .is_some_and(|stamp| owner.acknowledge(stamp).is_ok())
            });
            assert!(matches!(second.join().unwrap(), Ok(Start::Exit)));
        });
    }

    #[test]
    fn guarded_start_preserves_unrelated_marker() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("ui.show");
        fs::write(&marker, "other").unwrap();
        let before = Instant::now();
        let Ok(Start::Guarded(owner)) = start(Ok(dir.path().into())) else {
            panic!("bad marker blocked the lifetime lock owner");
        };
        assert!(before.elapsed() < RESPONSE_WAIT / 2);
        assert!(owner.pending().is_err());
        assert_eq!(fs::read(marker).unwrap(), b"other");
    }

    #[test]
    fn new_owner_consumes_leftover_before_first_window() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("ui.show");
        File::create_new(&marker).unwrap();
        let Start::Guarded(owner) = start(Ok(dir.path().into())).unwrap() else {
            panic!()
        };
        assert!(owner.pending().unwrap().is_none());
        File::create_new(marker).unwrap();
        assert!(owner.pending().unwrap().is_some());
    }

    #[test]
    fn four_processes_race_for_first_lock() {
        const KEY: &str = "DISPLAY2MQTT_TEST_FIRST_LOCK";
        if let Some(dir) = std::env::var_os(KEY) {
            let dir = Path::new(&dir);
            let id = std::process::id();
            File::create_new(dir.join(format!("ready-{id}"))).unwrap();
            wait_for(|| dir.join("go").exists());
            match start(Ok(dir.into())).unwrap() {
                Start::Guarded(owner) => {
                    File::create_new(dir.join(format!("winner-{id}"))).unwrap();
                    wait_for(|| {
                        if let Some(stamp) = owner.pending().unwrap() {
                            owner.acknowledge(stamp).ok();
                        }
                        dir.join("release").exists()
                    });
                }
                Start::Exit => {
                    File::create_new(dir.join(format!("forwarded-{id}"))).unwrap();
                }
                Start::Unguarded => panic!("duplicate UI"),
            }
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let count = |prefix: &str| {
            fs::read_dir(dir.path())
                .unwrap()
                .filter(|f| {
                    f.as_ref()
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .starts_with(prefix)
                })
                .count()
        };
        let mut children: Vec<_> = (0..4)
            .map(|_| {
                Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "instance::tests::four_processes_race_for_first_lock",
                    ])
                    .env(KEY, dir.path())
                    .stdout(std::process::Stdio::null())
                    .spawn()
                    .unwrap()
            })
            .collect();
        wait_for(|| count("ready-") == 4);
        assert!(!dir.path().join("ui.lock").exists());
        File::create_new(dir.path().join("go")).unwrap();
        wait_for(|| count("forwarded-") + count("winner-") == 4);
        File::create_new(dir.path().join("release")).unwrap();
        let statuses: Vec<_> = children
            .iter_mut()
            .map(|child| child.wait().unwrap())
            .collect();
        assert!(statuses.iter().all(|s| s.success()));
        assert_eq!(count("winner"), 1);
        assert_eq!(count("forwarded-"), 3);
    }

    fn wait_for(mut ready: impl FnMut() -> bool) {
        let start = std::time::Instant::now();
        while !ready() {
            assert!(start.elapsed() < Duration::from_secs(8));
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[cfg(test)]
mod controls {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn inherited_descriptors_do_not_prolong_ownership() {
        let d = tempfile::tempdir().unwrap();
        let owner = claim(d.path()).unwrap().unwrap();
        // Like a concurrent spawn before exec, these copies refer to the
        // same open file descriptions even after the parent closes them.
        let guard = owner.marker_guard().unwrap();
        let _marker = guard.0.try_clone().unwrap();
        let _pid = owner.pid.as_ref().unwrap().0.try_clone().unwrap();
        let _lifetime = owner.lock.as_ref().unwrap().0.try_clone().unwrap();
        drop(guard);
        let post = owner.post();
        drop(owner);
        assert!(post.is_ok(), "{post:?}");
        assert_eq!(request_quit(d.path()).unwrap(), Quit::Absent);
        assert!(read_pid(d.path()).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn inherited_lifetime_is_not_a_quit_ack() {
        let d = tempfile::tempdir().unwrap();
        let owner = claim(d.path()).unwrap().unwrap();
        let copies = (
            owner.lock.as_ref().unwrap().0.try_clone().unwrap(),
            owner.pid.as_ref().unwrap().0.try_clone().unwrap(),
        );
        drop(owner);
        // Ownership must end even while both inherited descriptors stay open.
        let result = quit_retry(d.path(), |_| panic!("inherited lock still held"));
        assert_eq!(result.unwrap(), Quit::Absent);
        drop(copies);
    }
    #[test]
    fn short_foreign_lock_does_not_lose_quiet_start() {
        let d = tempfile::tempdir().unwrap();
        let other = lock_file(&d.path().join("ui.lock")).unwrap();
        other.try_lock().unwrap();
        let mut held = Some(Held(other));
        let result = claim_retry(d.path(), true, |_| {
            drop(held.take().expect("unexpected second retry"));
            true
        });
        assert!(held.is_none(), "expected lock contention");
        assert!(result.unwrap().is_some());
    }
    #[test]
    fn short_foreign_lock_is_not_a_running_tray() {
        let d = tempfile::tempdir().unwrap();
        let other = lock_file(&d.path().join("ui.lock")).unwrap();
        other.try_lock().unwrap();
        let mut held = Some(Held(other));
        let result = quit_retry(d.path(), |_| {
            drop(held.take().expect("unexpected second retry"));
            true
        });
        assert!(held.is_none(), "expected lock contention");
        assert_eq!(result.unwrap(), Quit::Absent);
    }
    #[test]
    fn quiet_wait_preserves_manual_request() {
        for renew in [false, true] {
            let d = tempfile::tempdir().unwrap();
            let mut first = claim(d.path()).unwrap();
            if renew {
                first.as_ref().unwrap().post().unwrap();
            }
            let mut posted = None;
            let owner = claim_retry(d.path(), true, |_| {
                let first = first.take().unwrap();
                first.post().unwrap();
                posted = first.pending().unwrap();
                true
            })
            .unwrap()
            .unwrap();
            assert!(posted.is_some());
            assert_eq!(owner.pending().unwrap(), posted);
            assert!(owner.initial_shown.is_none());
        }
    }

    #[test]
    fn quit_waits_for_publication_before_posting() {
        let d = tempfile::tempdir().unwrap();
        let mut owner = claim(d.path()).unwrap().unwrap();
        owner.pid.take();
        fs::remove_file(d.path().join("ui.pid")).unwrap();
        let mut step = 0;
        let result = quit_retry(d.path(), |_| {
            step += 1;
            match step {
                1 => {
                    assert!(!owner.quit_path().exists());
                    owner.pid = Some(Held(publish_pid(d.path(), owner.generation).unwrap()));
                }
                2 => {
                    assert!(owner.quit_request(false).unwrap());
                    owner.pid.take();
                    owner.lock.take();
                }
                _ => panic!("missed lifetime release"),
            }
            true
        });
        assert_eq!(result.unwrap(), Quit::Closed);
        assert_eq!(step, 2);
    }
    #[test]
    fn quit_waits_through_pid_gap() {
        let d = tempfile::tempdir().unwrap();
        let mut owner = claim(d.path()).unwrap().unwrap();
        let pid = d.path().join("ui.pid");
        let mut step = 0;
        let result = quit_retry(d.path(), |_| {
            step += 1;
            match step {
                1 => {
                    assert!(owner.quit_request(false).unwrap());
                    owner.pid.take();
                }
                2 => fs::remove_file(&pid).unwrap(),
                3 => fs::create_dir(&pid).unwrap(),
                4 => {
                    owner.lock.take();
                }
                _ => panic!("missed lifetime release"),
            }
            true
        });
        assert_eq!(result.unwrap(), Quit::Closed);
        assert_eq!(step, 4);
    }

    #[test]
    fn quit_does_not_target_successor() {
        let d = tempfile::tempdir().unwrap();
        let mut first = claim(d.path()).unwrap();
        let mut next = None;
        let result = quit_retry(d.path(), |_| {
            let owner = first.take().unwrap();
            assert!(owner.quit_request(false).unwrap());
            drop(owner);
            next = claim(d.path()).unwrap();
            true
        });
        assert_eq!(result.unwrap(), Quit::Closed);
        assert!(!next.unwrap().quit_request(false).unwrap());
    }

    #[test]
    fn quit_pid_gap_needs_own_busy_marker_or_times_out() {
        for busy in [true, false] {
            let d = tempfile::tempdir().unwrap();
            let mut owner = claim(d.path()).unwrap().unwrap();
            let mut step = 0;
            let result = quit_retry(d.path(), |_| {
                step += 1;
                match step {
                    1 => {
                        owner.pid.take();
                        File::create_new(d.path().join("ui-0.busy")).unwrap();
                    }
                    2 if busy => {
                        fs::rename(owner.quit_path(), owner.quit_path().with_extension("busy"))
                            .unwrap()
                    }
                    2 => return false,
                    _ => panic!("missed busy marker"),
                }
                true
            });
            if busy {
                assert_eq!(result.unwrap(), Quit::Busy)
            } else {
                assert_eq!(result.unwrap_err().kind(), ErrorKind::TimedOut)
            }
            assert_eq!(step, 2);
            assert!(!owner.quit_path().exists());
        }
    }

    #[test]
    fn quiet_owner_ignores_old_show_only() {
        let d = tempfile::tempdir().unwrap();
        File::create_new(d.path().join("ui.show")).unwrap();
        let owner = claim_mode(d.path(), true).unwrap().unwrap();
        assert!(owner.pending().unwrap().is_none());
        owner.post().unwrap();
        assert!(owner.pending().unwrap().is_some());
    }
    #[test]
    fn crashed_owner_cannot_grant_focus() {
        let d = tempfile::tempdir().unwrap();
        let owner = claim(d.path()).unwrap().unwrap();
        assert_eq!(read_pid(d.path()).unwrap(), std::process::id());
        drop(owner);
        assert!(read_pid(d.path()).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn reject_linked_locks_and_markers() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let other = d.join("other");
        File::create_new(&other).unwrap();
        for name in ["ui.lock", "ui.show.lock", "ui-34.quit"] {
            let path = d.join(name);
            symlink(&other, &path).unwrap();
            assert!(lock_file(&path).is_err(), "{name}");
            fs::remove_file(path).unwrap();
        }
        let owner = claim(d).unwrap().unwrap();
        symlink(&other, &owner.request).unwrap();
        assert!(owner.post().is_err());
        symlink(&other, owner.quit_path()).unwrap();
        assert!(owner.quit_request(false).is_err());
        assert!(request_quit(d).is_err());
    }
    #[test]
    fn pid_failure_is_nonfatal() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        fs::create_dir(d.join("ui.pid")).unwrap();
        let owner = claim(d).unwrap().unwrap();
        assert!(!owner.pid_published());
        assert!(claim_mode(d, true).unwrap().is_none());
        assert!(request_quit(d).is_err());
        assert!(!d.join(format!("ui-{}.pid", owner.generation)).exists());
    }
    #[test]
    fn cleanup_is_scoped_to_dead_generations() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        for name in [
            "ui-14.pid",
            "ui-15.quit",
            "ui-16.busy",
            "ui-work.pid",
            "ui-12.json",
        ] {
            File::create_new(d.join(name)).unwrap();
        }
        let _owner = claim(d).unwrap().unwrap();
        for name in ["ui-14.pid", "ui-15.quit", "ui-16.busy"] {
            assert!(!d.join(name).exists());
        }
        assert!(d.join("ui-work.pid").exists() && d.join("ui-12.json").exists());
    }
    #[test]
    fn quiet_start_checks_maintenance_under_published_lock() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        for status in [
            Ok(true),
            Err(io::Error::from(ErrorKind::PermissionDenied)),
            Ok(false),
        ] {
            let blocked = !matches!(status, Ok(false));
            let mut checked = false;
            let result = launch(Ok(d.into()), true, || {
                checked = true;
                assert_eq!(read_pid(d).unwrap(), std::process::id());
                assert!(matches!(
                    lock_file(&d.join("ui.lock")).unwrap().try_lock(),
                    Err(TryLockError::WouldBlock)
                ));
                status
            })
            .unwrap();
            assert!(checked);
            if blocked {
                assert!(matches!(result, Start::Exit));
                assert_eq!(request_quit(d).unwrap(), Quit::Absent);
            } else {
                assert!(matches!(result, Start::Guarded(_)));
            }
        }
        assert!(matches!(
            launch(Ok(d.into()), false, || Ok(true)),
            Ok(Start::Guarded(_))
        ));
        assert!(matches!(
            launch(Err(ErrorKind::PermissionDenied.into()), true, || Ok(true)),
            Ok(Start::Exit)
        ));
    }
    #[test]
    fn quiet_launch_and_quit_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        assert_eq!(request_quit(d).unwrap(), Quit::Absent);
        let owner = claim(d).unwrap().unwrap();
        assert_eq!(read_pid(d).unwrap(), std::process::id());
        assert!(claim_mode(d, true).unwrap().is_none());
        assert!(owner.pending().unwrap().is_none());
        std::thread::scope(|scope| {
            for busy in [true, false] {
                let sender = scope.spawn(|| request_quit(d));
                let start = Instant::now();
                while !owner.quit_request(busy).unwrap() {
                    if busy && sender.is_finished() {
                        break;
                    }
                    assert!(start.elapsed() < Duration::from_secs(3));
                    std::thread::sleep(RETRY);
                }
                if busy {
                    assert_eq!(sender.join().unwrap().unwrap(), Quit::Busy);
                } else {
                    assert!(!sender.is_finished());
                    drop(owner);
                    assert_eq!(sender.join().unwrap().unwrap(), Quit::Closed);
                    break;
                }
            }
        });
    }
    #[test]
    fn abandoned_quit_does_not_close_a_later_tray() {
        let dir = tempfile::tempdir().unwrap();
        let owner = claim(dir.path()).unwrap().unwrap();
        File::create_new(owner.quit_path()).unwrap();
        assert!(!owner.quit_request(false).unwrap());
    }
}

#[test]
fn quit_retries_owner_probe() {
    let dir = tempfile::tempdir().unwrap();
    let owner = claim(dir.path()).unwrap().unwrap();
    let probe = lock_file(&owner.quit_path()).unwrap();
    probe.try_lock_shared().unwrap();
    let mut retries = 0;
    let result = quit_retry(dir.path(), |_| {
        retries += 1;
        match retries {
            1 => probe.unlock().unwrap(),
            2 => assert!(!owner.quit_request(true).unwrap()),
            _ => return false,
        }
        true
    });
    assert_eq!(result.unwrap(), Quit::Busy);
}

#[test]
fn quit_retry_never_targets_successor() {
    let dir = tempfile::tempdir().unwrap();
    let mut owner = claim(dir.path()).unwrap();
    let probe = lock_file(&owner.as_ref().unwrap().quit_path()).unwrap();
    probe.try_lock_shared().unwrap();
    let result = quit_retry(dir.path(), |_| {
        probe.unlock().unwrap();
        drop(owner.take());
        owner = claim(dir.path()).unwrap();
        true
    });
    assert_eq!(result.unwrap(), Quit::Closed);
    assert!(!owner.unwrap().quit_request(false).unwrap());
}

#[test]
fn quit_reopens_replaced_marker_after_contention() {
    let dir = tempfile::tempdir().unwrap();
    let owner = claim(dir.path()).unwrap().unwrap();
    let path = owner.quit_path();
    let probe = lock_file(&path).unwrap();
    probe.try_lock_shared().unwrap();
    let mut retries = 0;
    let result = quit_retry(dir.path(), |_| {
        retries += 1;
        match retries {
            1 => {
                probe.unlock().unwrap();
                fs::remove_file(&path).unwrap();
            }
            2 => assert!(!owner.quit_request(true).unwrap()),
            _ => return false,
        }
        true
    });
    assert_eq!(result.unwrap(), Quit::Busy);
}
