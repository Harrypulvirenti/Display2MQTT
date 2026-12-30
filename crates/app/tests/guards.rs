#![cfg(feature = "sim")]
#![forbid(unsafe_code)]
mod common;
use common::{OwnedChild as Child, SpawnOwned};
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

struct Case(PathBuf);
impl Drop for Case {
    fn drop(&mut self) {
        common::cleanup(&self.0)
    }
}
impl Case {
    fn new() -> Self {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "guard-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap().replace(':', "_")
        ));
        fs::create_dir(&dir).unwrap();
        let c = Self(dir);
        assert!(c.cmd("config init").output().unwrap().status.success());
        c
    }
    fn dir(&self) -> PathBuf {
        self.0.join("Display2MQTT/sim")
    }
    fn cmd(&self, args: &str) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_display2mqtt"));
        c.current_dir(&self.0)
            .env("APPDATA", &self.0)
            .env("LOCALAPPDATA", &self.0)
            .env_remove("DISPLAY2MQTT_SIM_FAULT")
            .args(args.split_whitespace())
            .arg("--json");
        c
    }
    fn begin(&self, seconds: u32, fault: &str) -> Child {
        self.begin_profile("dp_only", seconds, fault)
    }
    fn begin_profile(&self, profile: &str, seconds: u32, fault: &str) -> Child {
        let mut p = self
            .cmd(&format!("profiles apply {profile} --confirm {seconds}"))
            .env("DISPLAY2MQTT_SIM_FAULT", fault)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn_owned();
        let mut line = String::new();
        BufReader::new(p.stderr.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert!(line.contains("keep"), "{line}");
        p
    }
    fn state(&self) -> Value {
        serde_json::from_slice::<Value>(&fs::read(self.dir().join("journal.json")).unwrap())
            .unwrap()["data"]["state"]
            .clone()
    }
    fn extended(&self) {
        let t: Value =
            serde_json::from_slice(&self.cmd("status").output().unwrap().stdout).unwrap();
        let displays = t["displays"].as_array().unwrap();
        assert_eq!(displays.len(), 2);
        assert!(displays.iter().all(|d| d["active"] == true));
    }
    fn profile(&self) -> Value {
        serde_json::from_slice::<Value>(&self.cmd("status").output().unwrap().stdout).unwrap()["profile"].clone()
    }
}
fn wait(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(10));
        sleep(Duration::from_millis(25))
    }
}
fn finish(mut p: Child) {
    let start = Instant::now();
    while p.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(12) {
            p.kill().unwrap();
            p.wait().unwrap();
            panic!("guard did not finish")
        }
        sleep(Duration::from_millis(25));
    }
}

#[test]
fn session_returns_after_expiry() {
    let c = Case::new();
    let mut p = c.begin(3, "");
    let flag = c.dir().join("session-unavailable");
    fs::write(&flag, []).unwrap();
    sleep(Duration::from_millis(3500));
    let stayed = p.try_wait().unwrap().is_none() && c.profile() == "dp_only";
    fs::remove_file(flag).unwrap();
    finish(p);
    assert!(stayed);
    assert_eq!(c.profile(), "current");
}
#[cfg(unix)]
fn unreadable(permanent: bool) {
    use std::os::unix::fs::PermissionsExt;
    let c = Case::new();
    let mut p = c.begin(3, "");
    let j = c.dir().join("journal.json");
    fs::set_permissions(&j, fs::Permissions::from_mode(0o000)).unwrap();
    sleep(Duration::from_millis(400));
    let stayed = p.try_wait().unwrap().is_none();
    if !permanent {
        fs::set_permissions(&j, fs::Permissions::from_mode(0o600)).unwrap()
    }
    let start = Instant::now();
    finish(p);
    if permanent {
        assert!(start.elapsed() >= Duration::from_secs(5))
    }
    assert!(stayed);
    assert_eq!(c.profile(), "current");
}
#[cfg(unix)]
#[test]
fn transient_read_error() {
    unreadable(false)
}
#[cfg(unix)]
#[test]
fn persistent_read_error() {
    unreadable(true)
}
fn verify_keep(success: bool) {
    let c = Case::new();
    assert!(c.cmd("restore --extend").output().unwrap().status.success());
    let path = c.dir().join("layout.json");
    let old = fs::read(&path).unwrap();
    let mut p = c.begin(3, "");
    let target = fs::read(&path).unwrap();
    fs::write(&path, old).unwrap();
    p.stdin.take().unwrap().write_all(b"keep\n").unwrap();
    sleep(Duration::from_millis(3300));
    if success {
        fs::write(&path, target).unwrap()
    }
    wait(|| p.try_wait().unwrap().is_some());
    let out = p.wait_with_output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(if success { 0 } else { 6 }),
        "{out:?}"
    );
    if success {
        assert_eq!(c.state()["committed"]["persisted"], true);
        assert_eq!(c.profile(), "dp_only")
    } else {
        assert_eq!(c.state(), "rolled_back");
        assert_eq!(c.profile(), "current")
    }
}
#[test]
fn keep_can_verify_after_deadline() {
    verify_keep(true)
}
#[test]
fn keep_failed_verification_restores() {
    verify_keep(false)
}

fn emergency(case: &str) {
    let c = Case::new();
    assert!(
        c.cmd("profiles apply dp_only")
            .output()
            .unwrap()
            .status
            .success()
    );
    let mut cmd = c.cmd("restore --extend");
    match case {
        "missing" => {
            cmd.env_remove("LOCALAPPDATA");
        }
        "refused" => {
            let path = c.0.join("not-a-directory");
            fs::write(&path, []).unwrap();
            cmd.env("LOCALAPPDATA", path)
                .env("DISPLAY2MQTT_SIM_DESKTOP", c.dir());
        }
        _ => unreachable!(),
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(v["warning"].is_string(), "{v}");
    c.extended()
}
#[test]
fn no_state_path() {
    emergency("missing")
}
#[test]
fn state_refused() {
    emergency("refused")
}
#[test]
fn permission_advice() {
    let c = Case::new();
    for (fault, resource) in [
        ("mutex-refused", "mutex"),
        ("state-refused", "state folder"),
    ] {
        let out = c
            .cmd("profiles apply dp_only")
            .env("DISPLAY2MQTT_SIM_FAULT", fault)
            .output()
            .unwrap();
        let msg = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success()
                && msg.contains(resource)
                && msg.contains("elevated")
                && msg.contains("normal"),
            "{msg}"
        );
    }
}

// An interrupted rollback should extend, an interrupted extension with
// an active desktop should close, and a durable commit should publish.
fn interrupted(role: &str, marker: &str) {
    let c = Case::new();
    let mut p = c.begin(3, &format!("crash-{role}-{marker}"));
    let dir = c.dir();
    // Seed interrupted apply/recovery under the same lock. This lets
    // either guard perform commit publication or last-resort extension.
    if marker != "recovering" {
        let lock = fs::File::options()
            .write(true)
            .open(dir.join("fixture.lock"))
            .unwrap();
        lock.lock().unwrap();
        let file = dir.join("journal.json");
        let mut j: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        if marker == "committing" {
            j["data"]["kind"] = Value::from("apply");
            j["data"]["state"] = Value::from("applying");
        } else {
            j["data"]["state"] = Value::from("recovering");
        }
        fs::write(file, serde_json::to_vec(&j).unwrap()).unwrap();
    }
    if role == "parent" {
        p.stdin.take().unwrap().write_all(b"\n").unwrap()
    }
    finish(p);
    wait(|| dir.join("cut").exists());
    wait(
        || matches!(c.state(),s if s=="recovery_failed" || s=="superseded" || s.get("committed").is_some()),
    );
    match marker {
        "recovering" => {
            assert_eq!(c.state(), "recovery_failed");
            c.extended()
        }
        "extending" => {
            assert_eq!(c.state(), "superseded");
            c.extended()
        }
        _ => {
            assert!(c.state().get("committed").is_some());
            assert!(dir.join("known-good.json").exists());
            assert_eq!(c.profile(), "dp_only")
        }
    }
}
#[test]
fn parent_recovering() {
    interrupted("parent", "recovering")
}
#[test]
fn child_recovering() {
    interrupted("child", "recovering")
}
#[test]
fn parent_extending() {
    interrupted("parent", "extending")
}
#[test]
fn child_extending() {
    interrupted("child", "extending")
}
#[test]
fn parent_committing() {
    interrupted("parent", "committing")
}
#[test]
fn child_committing() {
    interrupted("child", "committing")
}

#[cfg(unix)]
#[test]
fn read_only_filesystem_keeps_lock_and_session_checks() {
    use std::os::unix::fs::PermissionsExt;
    let c = Case::new();
    assert!(
        c.cmd("profiles apply dp_only")
            .output()
            .unwrap()
            .status
            .success()
    );
    // Separate the synthetic display and lock from the read-only journal volume.
    let base = c.0.join("volume");
    let state = base.join("Display2MQTT/sim");
    fs::create_dir_all(&state).unwrap();
    fs::set_permissions(&state, fs::Permissions::from_mode(0o500)).unwrap();
    let run = |fault: &str| {
        c.cmd("restore --extend")
            .env("LOCALAPPDATA", &base)
            .env("DISPLAY2MQTT_SIM_DESKTOP", c.dir())
            .env("DISPLAY2MQTT_SIM_FAULT", fault)
            .output()
            .unwrap()
    };
    let busy = run("busy");
    let remote = run("remote");
    let denied = run("mutex-refused");
    let before = c.profile();
    let out = run("");
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(busy.status.code(), Some(9));
    assert_eq!(remote.status.code(), Some(8));
    assert_eq!(denied.status.code(), Some(1));
    assert_eq!(before, "dp_only");
    assert!(out.status.success(), "{out:?}");
    assert!(serde_json::from_slice::<Value>(&out.stdout).unwrap()["warning"].is_string());
    c.extended();
}

#[test]
fn keep_queued_while_mutex_is_busy() {
    let c = Case::new();
    let mut p = c.begin(3, "keep-receipt");
    let lock = fs::File::options()
        .write(true)
        .open(c.dir().join("fixture.lock"))
        .unwrap();
    lock.lock().unwrap();
    sleep(Duration::from_millis(650));
    keep(&mut p);
    // Require a timely receipt, then prevent either guard settling until
    // after the full confirmation period, regardless of startup latency.
    wait(|| c.dir().join("forwarded").exists());
    sleep(Duration::from_secs(3));
    assert!(p.try_wait().unwrap().is_none());
    drop(lock);
    wait(|| p.try_wait().unwrap().is_some());
    let out = p.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["outcome"],
        "applied"
    );
    assert_eq!(c.state()["committed"]["persisted"], true);
    assert_eq!(c.profile(), "dp_only");
}
#[cfg(unix)]
#[test]
fn parent_lost_during_read_outage() {
    use std::os::unix::fs::PermissionsExt;
    let c = Case::new();
    let mut p = c.begin(30, "");
    let file = c.dir().join("journal.json");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    sleep(Duration::from_millis(150));
    p.kill().unwrap();
    p.wait().unwrap();
    wait(|| c.dir().join("watchdog.log").exists());
    assert_eq!(c.profile(), "current");
}

fn keep(p: &mut Child) {
    p.stdin.take().unwrap().write_all(b"keep\n").unwrap()
}
fn accepted(mut p: Child) {
    keep(&mut p);
    let out = p.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}")
}
#[test]
fn blind_watchdog() {
    let c = Case::new();
    accepted(c.begin(2, "blind-child"));
    sleep(Duration::from_millis(5500));
    assert_eq!(c.profile(), "dp_only");
}
#[test]
fn blind_sequential() {
    let c = Case::new();
    accepted(c.begin(2, "blind-child"));
    accepted(c.begin_profile("hdmi_only", 2, "blind-child"));
    sleep(Duration::from_millis(5500));
    assert_eq!(c.profile(), "hdmi_only");
}

fn missing_entry(damaged: bool, another: bool) {
    let c = Case::new();
    let p = c.begin(3, "");
    let file = c.dir().join("journal.json");
    if damaged {
        fs::write(&file, b"{").unwrap()
    } else {
        fs::remove_file(file).unwrap()
    }
    if another {
        assert!(
            !c.cmd("profiles apply absent")
                .output()
                .unwrap()
                .status
                .success()
        )
    }
    finish(p);
    assert_eq!(c.profile(), "current");
    if damaged {
        assert!(
            fs::read_dir(c.dir()).unwrap().flatten().any(|e| e
                .path()
                .extension()
                .is_some_and(|x| x == "corrupt")
                && fs::read(e.path()).unwrap() == b"{")
        );
    }
}
#[test]
fn damaged_then_command() {
    missing_entry(true, true)
}
#[test]
fn deleted_then_command() {
    missing_entry(false, true)
}
#[test]
fn damaged_without_command() {
    missing_entry(true, false)
}

#[cfg(unix)]
fn delayed_session(stop: &str) {
    let c = Case::new();
    let mut p = c.begin(4, "keep-receipt");
    let prompted = Instant::now();
    let flag = c.dir().join("session-unavailable");
    fs::write(&flag, []).unwrap();
    let signal = |p: &Child, s: &str| {
        // Never suspend a process while it owns the display lock.
        let lock = fs::File::options()
            .write(true)
            .open(c.dir().join("fixture.lock"))
            .unwrap();
        if s == "-STOP" {
            lock.lock().unwrap();
        }
        assert!(
            Command::new("kill")
                .args([s, &p.id().to_string()])
                .status()
                .unwrap()
                .success()
        )
    };
    sleep(Duration::from_millis(1300));
    if stop == "before" {
        signal(&p, "-STOP")
    }
    keep(&mut p);
    if stop == "after" {
        wait(|| c.dir().join("forwarded").exists());
        signal(&p, "-STOP")
    }
    // Keep the session unavailable through expiry, including when the
    // foreground is suspended. Only the peer can settle before SIGCONT.
    sleep(Duration::from_millis(4500).saturating_sub(prompted.elapsed()));
    fs::remove_file(&flag).unwrap();
    wait(|| {
        let state = c.state();
        state == "rolled_back" || state.get("committed").is_some()
    });
    let state = c.state();
    if !stop.is_empty() {
        signal(&p, "-CONT")
    }
    let status = p.wait().unwrap();
    if stop == "before" {
        assert_eq!(state, "rolled_back");
        assert_eq!(c.profile(), "current")
    } else {
        assert_eq!(state["committed"]["persisted"], true);
        assert_eq!(c.profile(), "dp_only");
        assert!(status.success())
    }
}
#[cfg(unix)]
#[test]
fn session_keep() {
    delayed_session("")
}
#[cfg(unix)]
#[test]
fn session_stopped_after() {
    delayed_session("after")
}
#[cfg(unix)]
#[test]
fn session_stopped_before() {
    delayed_session("before")
}

#[test]
fn publication_is_bounded() {
    let c = Case::new();
    let mut p = c.begin(2, "");
    let file = c.dir().join("known-good.json");
    fs::create_dir(&file).unwrap();
    let start = Instant::now();
    keep(&mut p);
    while p.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(7) {
        sleep(Duration::from_millis(25))
    }
    let elapsed = start.elapsed();
    let ended = p.try_wait().unwrap().is_some();
    if !ended {
        fs::remove_dir(&file).unwrap()
    }
    let out = p.wait_with_output().unwrap();
    assert!(
        ended && elapsed >= Duration::from_millis(4800) && out.status.success(),
        "{elapsed:?} {out:?}"
    );
    assert!(serde_json::from_slice::<Value>(&out.stdout).unwrap()["warning"].is_string());
    assert_eq!(c.profile(), "dp_only");
    let next = Instant::now();
    assert!(
        c.cmd("profiles apply hdmi_only")
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(next.elapsed() < Duration::from_secs(7));
    assert_eq!(c.profile(), "hdmi_only");
    fs::remove_dir(&file).unwrap();
    let _ = c.cmd("profiles apply absent").output().unwrap();
    assert!(file.is_file());
    assert!(c.state().get("committed").is_some());
}
#[test]
fn timely_keep_restored_by_peer_exits_six() {
    let c = Case::new();
    let mut p = c.begin(3, "");
    let file = c.dir().join("journal.json");
    fs::remove_file(file).unwrap();
    keep(&mut p);
    let out = p.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(6));
    assert_eq!(c.profile(), "current");
}
#[test]
fn deadline_handoff_allowance() {
    let c = Case::new();
    // The stdin reader timestamps keep before expiry and delays the real
    // pipe write until after expiry. Both guard clocks pause inside the
    // allowance. Core tests the exact 100 ms boundary.
    let mut p = c.begin(3, "late-forward");
    keep(&mut p);
    wait(|| p.try_wait().unwrap().is_some());
    let out = p.wait_with_output().unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let state = c.state();
    let profile = c.profile();
    // Either guard can settle the journal before its peer consumes keep.
    let receipts: Vec<_> = ["local-receipt", "peer-receipt"]
        .into_iter()
        .filter_map(|name| match fs::read_to_string(c.dir().join(name)) {
            Ok(ms) => Some((name, ms.parse::<u64>().unwrap())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => panic!("{name}: {e}"),
        })
        .collect();
    eprintln!(
        "late-forward: {} ({}) profile={profile} journal={state} receipt_ms_after_expiry={receipts:?}",
        report["outcome"], out.status
    );
    assert!(!receipts.is_empty());
    assert!(receipts.iter().all(|(_, ms)| (1..100).contains(ms)));
    assert!(c.dir().join("forwarded").exists());
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(report["exit_code"], 0);
    assert_eq!(report["outcome"], "applied");
    assert_eq!(report["persisted"], true);
    assert_eq!(state["committed"]["persisted"], true);
    assert_eq!(profile, "dp_only");
}
#[test]
fn doctor_bounds_exit_after_ready() {
    let c = Case::new();
    let start = Instant::now();
    let out = c
        .cmd("doctor")
        .env("DISPLAY2MQTT_SIM_FAULT", "probe-stuck")
        .output()
        .unwrap();
    assert!(start.elapsed() < Duration::from_secs(6));
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["watchdog"],
        false
    );
}

#[test]
fn keep_while_foreground_waits_for_peer_rollback() {
    let c = Case::new();
    assert!(c.cmd("restore --extend").output().unwrap().status.success());
    let file = c.dir().join("layout.json");
    let previous = fs::read(&file).unwrap();
    let mut p = c.begin(2, "delay-local-receipt");
    fs::write(file, previous).unwrap();
    keep(&mut p);
    let status = p.wait().unwrap();
    assert_eq!(c.profile(), "current");
    assert_eq!(status.code(), Some(6));
}

#[derive(Clone, Copy, Debug)]
enum JournalCondition {
    Normal,
    Missing,
    Damaged,
    #[cfg(unix)]
    Unreadable,
}
fn disturb(c: &Case, condition: JournalCondition) -> Vec<u8> {
    let path = c.dir().join("journal.json");
    let bytes = fs::read(&path).unwrap();
    match condition {
        JournalCondition::Normal => {}
        JournalCondition::Missing => fs::remove_file(path).unwrap(),
        JournalCondition::Damaged => fs::write(path, b"{").unwrap(),
        #[cfg(unix)]
        JournalCondition::Unreadable => {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap()
        }
    }
    bytes
}
type Snapshot = std::collections::BTreeMap<std::ffi::OsString, Result<Vec<u8>, std::io::ErrorKind>>;
fn snapshot(c: &Case) -> Snapshot {
    fs::read_dir(c.dir())
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            let name = e.file_name();
            // Windows can deny reads while either guard holds the mutex.
            // Keep the lock in the snapshot so creation or removal still fails.
            let contents = if name == "fixture.lock" {
                let metadata = e.metadata().unwrap();
                assert!(metadata.is_file());
                assert_eq!(metadata.len(), 0);
                Ok(Vec::new())
            } else {
                fs::read(e.path()).map_err(|err| err.kind())
            };
            (name, contents)
        })
        .collect()
}
fn busy_matrix(condition: JournalCondition, end: &str) {
    let c = Case::new();
    assert!(
        c.cmd("profiles apply hdmi_only")
            .output()
            .unwrap()
            .status
            .success()
    );
    let start = Instant::now();
    const SECONDS: u32 = 8;
    let mut p = c.begin(SECONDS, "keep-receipt");
    let original = disturb(&c, condition);
    let before = snapshot(&c);
    let mut failures = Vec::new();
    for args in [
        "profiles apply hdmi_only",
        "profiles apply dp_only",
        "profiles apply hdmi_only --temporary 1",
        "profiles apply hdmi_only --confirm 1",
        "restore",
        "restore --known-good",
    ] {
        let out = c.cmd(args).output().unwrap();
        let msg = String::from_utf8_lossy(&out.stderr);
        let after = snapshot(&c);
        // Report missing files, read errors and byte counts without dumping file contents.
        let details = |files: &Snapshot, name: &std::ffi::OsString| {
            files
                .get(name)
                .map(|result| result.as_ref().map(Vec::len).map_err(|e| *e))
        };
        let changed: std::collections::BTreeSet<_> = before
            .keys()
            .chain(after.keys())
            .filter(|name| before.get(*name) != after.get(*name))
            .map(|name| (name.clone(), details(&before, name), details(&after, name)))
            .collect();
        if out.status.code() != Some(9)
            || msg.contains("deadline")
            || !msg.contains("restore --extend")
            || !changed.is_empty()
        {
            failures.push((
                args,
                out.status.code(),
                msg.into_owned(),
                start.elapsed(),
                changed,
            ));
            break;
        }
    }
    if !failures.is_empty() {
        drop(p.stdin.take());
        finish(p);
        panic!("{condition:?}: {failures:?}")
    }
    assert_eq!(c.profile(), "dp_only");
    match end {
        "keep" => {
            keep(&mut p);
            if !matches!(condition, JournalCondition::Normal) {
                // Both guards receive keep during the outage. Let them
                // verify it once the record is readable again (rule 19).
                wait(|| c.dir().join("forwarded").exists());
                let tmp = c.dir().join("returned");
                fs::write(&tmp, original).unwrap();
                fs::rename(tmp, c.dir().join("journal.json")).unwrap();
            }
        }
        "cancel" => p.stdin.take().unwrap().write_all(b"\n").unwrap(),
        _ => {}
    }
    let _hold_open = p.stdin.take();
    assert!(p.wait().unwrap().success());
    if end == "deadline" {
        assert!(start.elapsed() >= Duration::from_secs(SECONDS.into()))
    }
    assert_eq!(
        c.profile(),
        if end == "keep" {
            "dp_only"
        } else {
            "hdmi_only"
        }
    );
}
fn emergency_slot(condition: JournalCondition) {
    let c = Case::new();
    assert!(
        c.cmd("profiles apply hdmi_only")
            .output()
            .unwrap()
            .status
            .success()
    );
    let mut p = c.begin(2, "blind-child");
    disturb(&c, condition);
    let out = c.cmd("restore --extend").output().unwrap();
    assert!(out.status.success(), "{out:?}");
    c.extended();
    wait(|| p.try_wait().unwrap().is_some());
    sleep(Duration::from_millis(5700));
    c.extended();
    wait(|| common::slot_free(&c.0).unwrap());
    #[cfg(unix)]
    if matches!(condition, JournalCondition::Unreadable) {
        use std::os::unix::fs::PermissionsExt;
        let file = c.dir().join("journal.json");
        if file.exists() {
            fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
    c.cmd("profiles apply absent").output().unwrap();
    c.extended();
}
macro_rules! slot_cases {
    ($condition:ident,$keep:ident,$cancel:ident,$expiry:ident,$extend:ident) => {
        #[test]
        fn $keep() {
            busy_matrix(JournalCondition::$condition, "keep")
        }
        #[test]
        fn $cancel() {
            busy_matrix(JournalCondition::$condition, "cancel")
        }
        #[test]
        fn $expiry() {
            busy_matrix(JournalCondition::$condition, "deadline")
        }
        #[test]
        fn $extend() {
            emergency_slot(JournalCondition::$condition)
        }
    };
}
slot_cases!(Normal, busy_keep, busy_cancel, busy_deadline, extend_normal);
slot_cases!(
    Missing,
    missing_keep,
    missing_cancel,
    missing_deadline,
    extend_missing
);
slot_cases!(
    Damaged,
    damaged_keep,
    damaged_cancel,
    damaged_deadline,
    extend_damaged
);
#[cfg(unix)]
slot_cases!(
    Unreadable,
    unreadable_keep,
    unreadable_cancel,
    unreadable_deadline,
    extend_unreadable
);

#[test]
fn simultaneous_tests_claim_one_slot() {
    let c = Case::new();
    // Keep the winner pending until the other process has been refused.
    // A gate on the display mutex can time out both contenders.
    let mut children = ["dp_only", "hdmi_only"].map(|profile| {
        c.cmd(&format!("profiles apply {profile} --confirm 15"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn_owned()
    });
    wait(|| children.iter_mut().any(|p| p.try_wait().unwrap().is_some()));
    for p in &mut children {
        drop(p.stdin.take());
    }
    let mut codes = children
        .each_mut()
        .map(|p| p.wait().unwrap().code().unwrap());
    codes.sort();
    assert_eq!(codes, [0, 9]);
    assert_eq!(c.profile(), "current");
}

#[test]
fn abandoned_slot_repairs_before_new_test() {
    let c = Case::new();
    let out = c
        .cmd("profiles apply dp_only --temporary 60")
        .env("DISPLAY2MQTT_SIM_FAULT", "lose-both")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(42));
    assert_eq!(c.profile(), "dp_only");
    let out = c
        .cmd("profiles apply hdmi_only --temporary 3")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(c.profile(), "current");
}

#[cfg(unix)]
#[test]
fn retired_slot_is_busy_until_the_last_guard_leaves() {
    let c = Case::new();
    let mut parent = c.begin(15, "");
    let gate = fs::File::options()
        .write(true)
        .open(c.dir().join("fixture.lock"))
        .unwrap();
    gate.lock().unwrap();
    let signal = |s: &str| {
        Command::new("kill")
            .args([s, &parent.id().to_string()])
            .status()
            .unwrap()
    };
    assert!(signal("-STOP").success());
    drop(gate);
    let extended = c.cmd("restore --extend").output().unwrap();
    sleep(Duration::from_millis(300));
    let refused = c
        .cmd("profiles apply dp_only --temporary 1")
        .output()
        .unwrap();
    let held = common::slot_free(&c.0);
    assert!(signal("-CONT").success());
    parent.wait().unwrap();
    assert!(!held.unwrap());
    wait(|| common::slot_free(&c.0).unwrap());
    assert!(extended.status.success());
    assert_eq!(refused.status.code(), Some(9));
    let message = String::from_utf8_lossy(&refused.stderr);
    assert!(
        message.contains("suspended") && message.contains("resume") && message.contains("close"),
        "{message}"
    );
    c.extended();
    accepted(c.begin(3, ""));
    assert_eq!(c.profile(), "dp_only");
}

#[test]
fn extension_without_state_retires_the_live_slot() {
    let c = Case::new();
    assert!(
        c.cmd("profiles apply hdmi_only")
            .output()
            .unwrap()
            .status
            .success()
    );
    let mut p = c.begin(2, "blind-child");
    let out = c
        .cmd("restore --extend")
        .env("DISPLAY2MQTT_SIM_FAULT", "state-refused")
        .output()
        .unwrap();
    assert!(out.status.success());
    wait(|| p.try_wait().unwrap().is_some());
    sleep(Duration::from_millis(5700));
    c.extended();
}

fn interrupted_extension(fault: &str, end: &str) {
    let c = Case::new();
    assert!(
        c.cmd("profiles apply hdmi_only")
            .output()
            .unwrap()
            .status
            .success()
    );
    let file = c.dir().join("journal.json");
    let test = if end == "restart" {
        assert!(
            c.cmd("profiles apply dp_only")
                .output()
                .unwrap()
                .status
                .success()
        );
        let mut j: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        j["data"]["kind"] = "confirm".into();
        j["data"]["state"] = serde_json::json!({"pending":{"deadline":{"secs":1,"nanos":0}}});
        fs::write(&file, serde_json::to_vec(&j).unwrap()).unwrap();
        None
    } else {
        Some(c.begin(if fault == "refuse-extend" { 8 } else { 3 }, ""))
    };
    let before = fs::read(&file).unwrap();
    let mut cmd = c.cmd("restore --extend");
    cmd.env("DISPLAY2MQTT_SIM_FAULT", fault);
    if fault == "refuse-extend" {
        assert_eq!(cmd.output().unwrap().status.code(), Some(7));
    } else {
        let mut ext = cmd.spawn_owned();
        wait(|| c.dir().join("paused").exists());
        ext.kill().unwrap();
        ext.wait().unwrap();
    }
    let unchanged = fs::read(&file).unwrap() == before;
    if let Some(mut p) = test {
        let _hold_open = match end {
            "keep" => {
                keep(&mut p);
                None
            }
            "deadline" => p.stdin.take(),
            "cancel" => {
                p.stdin.take().unwrap().write_all(b"\n").unwrap();
                None
            }
            _ => unreachable!(),
        };
        assert!(p.wait().unwrap().success());
    } else {
        c.cmd("profiles apply absent").output().unwrap();
    }
    assert_eq!(
        c.profile(),
        if end == "keep" {
            "dp_only"
        } else {
            "hdmi_only"
        }
    );
    assert!(unchanged);
    if end == "keep" {
        assert!(c.state().get("committed").is_some());
    } else {
        assert_eq!(c.state(), "rolled_back");
    }
}
#[test]
fn extend_killed_before_call() {
    interrupted_extension("before-extend", "deadline")
}
#[test]
fn extend_killed_after_call() {
    interrupted_extension("after-extend", "cancel")
}
#[test]
fn extend_refused_keep() {
    interrupted_extension("refuse-extend", "keep")
}
#[test]
fn extend_refused_cancel() {
    interrupted_extension("refuse-extend", "cancel")
}
#[test]
fn extend_refused_deadline() {
    interrupted_extension("refuse-extend", "deadline")
}
#[test]
fn extend_restart_before_call() {
    interrupted_extension("before-extend", "restart")
}
#[test]
fn extend_restart_after_call() {
    interrupted_extension("after-extend", "restart")
}
#[test]
fn extend_restart_refused() {
    interrupted_extension("refuse-extend", "restart")
}

#[test]
fn extend_restart_partial() {
    let c = Case::new();
    assert!(
        c.cmd("profiles apply dp_only")
            .output()
            .unwrap()
            .status
            .success()
    );
    let file = c.dir().join("journal.json");
    let mut j: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    j["data"]["state"] = "extending".into();
    fs::write(&file, serde_json::to_vec(&j).unwrap()).unwrap();
    c.cmd("profiles apply absent").output().unwrap();
    c.extended();
    assert_eq!(c.state(), "superseded");
}
#[test]
fn doctor_reports_slot_without_journal() {
    let c = Case::new();
    let mut p = c.begin(3, "");
    let j = c.dir().join("journal.json");
    let mut reports = Vec::new();
    for condition in [
        JournalCondition::Missing,
        JournalCondition::Damaged,
        #[cfg(unix)]
        JournalCondition::Unreadable,
    ] {
        let bytes = disturb(&c, condition);
        reports.push(c.cmd("doctor").output().unwrap());
        if j.exists() {
            fs::remove_file(&j).unwrap();
        }
        fs::write(&j, bytes).unwrap();
    }
    drop(p.stdin.take());
    finish(p);
    for out in reports {
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stdout).contains("test is running"));
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap()["unfinished"],
            true
        );
    }
}

fn interrupted_acceptance(blocked: bool, test: bool) {
    let c = Case::new();
    assert!(
        c.cmd("profiles apply hdmi_only")
            .output()
            .unwrap()
            .status
            .success()
    );
    let out = c
        .cmd("profiles apply dp_only")
        .env("DISPLAY2MQTT_SIM_FAULT", "crash-parent-committing")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(42));
    let good = c.dir().join("known-good.json");
    let old = fs::read(&good).unwrap();
    if blocked {
        fs::remove_file(&good).unwrap();
        fs::create_dir(&good).unwrap();
    }
    if test {
        assert!(
            c.cmd("profiles apply hdmi_only --temporary 3")
                .output()
                .unwrap()
                .status
                .success()
        );
        wait(|| common::slot_free(&c.0).unwrap());
    } else {
        let out = c.cmd("restore --extend").output().unwrap();
        assert!(out.status.success());
        c.extended();
        if blocked {
            assert!(serde_json::from_slice::<Value>(&out.stdout).unwrap()["warning"].is_string());
            assert!(c.state().get("committing").is_some());
        }
    }
    if blocked {
        fs::remove_dir(&good).unwrap();
        fs::write(&good, old).unwrap();
    }
    assert!(
        c.cmd("restore --known-good")
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(c.profile(), "dp_only");
}
#[test]
fn extend_after_acceptance() {
    interrupted_acceptance(false, false)
}
#[test]
fn extend_with_blocked_publication() {
    interrupted_acceptance(true, false)
}
#[test]
fn temporary_with_blocked_publication() {
    interrupted_acceptance(true, true)
}

#[test]
fn late_watchdog_after_parent_exit() {
    let c = Case::new();
    let mut parent = c.begin(8, "");
    let path = c.dir().join("layout.json");
    let layout = fs::read(&path).unwrap();
    let pending = c.state();
    fs::write(&path, b"[]").unwrap();
    parent.kill().unwrap();
    parent.wait().unwrap();
    sleep(Duration::from_millis(1500));
    let during = c.state();
    fs::write(&path, layout).unwrap();
    wait(|| c.state() == "rolled_back");
    c.extended();
    assert_eq!(during, pending);
}

#[test]
fn late_foreground_after_child_exit() {
    let c = Case::new();
    let parent = c
        .cmd("profiles apply dp_only --temporary 8")
        .env("DISPLAY2MQTT_SIM_FAULT", "disconnect-and-lose-child")
        .stdout(Stdio::null())
        .spawn_owned();
    wait(|| c.dir().join("child-exited").exists());
    let path = c.dir().join("layout.json");
    let layout = fs::read(c.dir().join("before-loss")).unwrap();
    let pending = c.state();
    assert_eq!(fs::read(&path).unwrap(), b"[]");
    sleep(Duration::from_millis(1500));
    let during = c.state();
    fs::write(&path, layout).unwrap();
    finish(parent);
    assert!(pending.get("pending").is_some());
    assert_eq!(c.state(), "rolled_back");
    c.extended();
    assert_eq!(during, pending);
}

#[test]
fn keep_reports_extension_as_failure() {
    let c = Case::new();
    let mut parent = c.begin(10, "keep-receipt");
    let dir = c.dir();
    // Deliver keep to both guards before exposing the interrupted recovery.
    let gate = fs::File::options()
        .write(true)
        .open(dir.join("fixture.lock"))
        .unwrap();
    gate.lock().unwrap();
    keep(&mut parent);
    wait(|| dir.join("forwarded").exists());
    let file = dir.join("journal.json");
    let mut j: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    j["data"]["state"] = "recovering".into();
    fs::write(file, serde_json::to_vec(&j).unwrap()).unwrap();
    let path = dir.join("layout.json");
    let mut layout: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for output in layout.as_array_mut().unwrap() {
        output[1] = Value::Null;
    }
    fs::write(path, serde_json::to_vec(&layout).unwrap()).unwrap();
    drop(gate);
    let out = parent.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(7), "{out:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["outcome"],
        "recovery_failed"
    );
    c.extended();
}

#[test]
fn lost_interactive_apply_reports_the_verified_restore() {
    for mode in ["--temporary", "--confirm"] {
        let c = Case::new();
        assert!(c.cmd("restore --extend").output().unwrap().status.success());
        let layout = c.dir().join("layout.json");
        let previous = fs::read(&layout).unwrap();
        let child = c
            .cmd(&format!("profiles apply dp_only {mode} 20"))
            .env("DISPLAY2MQTT_SIM_FAULT", "recovery")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn_owned();
        wait(|| fs::read(&layout).unwrap() == b"[]");
        sleep(Duration::from_millis(5600));
        fs::write(&layout, previous).unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(4), "{out:?}");
        let msg = String::from_utf8_lossy(&out.stderr);
        assert!(msg.contains("previous layout was restored"), "{msg}");
        assert_eq!(c.state(), "rolled_back");
        c.extended();
    }
}

#[test]
fn stale_publication_still_warns() {
    let c = Case::new();
    assert!(c.cmd("restore --extend").output().unwrap().status.success());
    let layout = c.dir().join("layout.json");
    let previous = fs::read(&layout).unwrap();
    fs::create_dir(c.dir().join("known-good.json")).unwrap();
    assert!(
        c.cmd("profiles apply dp_only")
            .output()
            .unwrap()
            .status
            .success()
    );
    fs::write(layout, previous).unwrap();
    let out = c.cmd("profiles apply absent").output().unwrap();
    let msg = String::from_utf8_lossy(&out.stderr);
    assert!(msg.contains("Storage warning"), "{msg}");
    assert!(c.state().get("committing").is_some());
}

#[test]
fn confirm_reports_remaining_time_before_input() {
    let c = Case::new();
    let mut child = c
        .cmd("profiles apply dp_only --confirm 5 --progress")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn_owned();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    let event: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(event["event"], "confirmation_required");
    assert_eq!(event["schema_version"], 1);
    assert_eq!(event["profile"], "dp_only");
    assert!((1..=5000).contains(&event["remaining_ms"].as_u64().unwrap()));
    child.stdin.take().unwrap().write_all(b"keep\n").unwrap();
    assert!(child.wait().unwrap().success());
    line.clear();
    output.read_line(&mut line).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap()["outcome"],
        "applied"
    );
}

#[test]
fn closed_progress_pipe_restores_even_with_keep() {
    let c = Case::new();
    let mut child = c
        .cmd("profiles apply dp_only --confirm 10 --progress")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn_owned();
    drop(child.stdout.take());
    let _ = child.stdin.take().unwrap().write_all(b"keep\n");
    assert!(child.wait().unwrap().success());
    c.extended();
}

#[test]
fn progress_requires_json_and_confirm() {
    let c = Case::new();
    for flags in ["--dry-run", "--temporary 1", ""] {
        let o = c
            .cmd(&format!("profiles apply dp_only --progress {flags}"))
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(2));
    }
}

// Start a fresh process on the same abandoned test for each input. A rollback
// must restore both outputs before restore --known-good can return to DP alone.
#[test]
fn scaling_hints_cannot_block_restart_rollback_or_known_good() {
    use serde_json::json;
    let c = Case::new();
    assert!(
        c.cmd("profiles apply dp_only")
            .output()
            .unwrap()
            .status
            .success()
    );
    let dir = c.dir();
    let journal = dir.join("journal.json");
    let good = dir.join("known-good.json");
    let layout = dir.join("layout.json");
    let read = |file: &PathBuf| serde_json::from_slice::<Value>(&fs::read(file).unwrap()).unwrap();
    let mut pending = read(&journal);
    pending["data"]["kind"] = json!("confirm");
    pending["data"]["state"] = json!({"pending":{"deadline":{"secs":1,"nanos":0}}});
    let accepted = read(&good);
    let initial = read(&layout);

    for slot in ["previous", "target", "known-good"] {
        for (field, hint, timing, scaling) in [
            ("custom_timing", json!(true), Value::Null, "Preferred"),
            (
                "custom_timing",
                json!(true),
                json!("v1:ordinary"),
                "Identity",
            ),
            (
                "custom_timing",
                json!("bad"),
                json!("v1:ordinary"),
                "Preferred",
            ),
            (
                "custom_scaling",
                json!({"wrong":true}),
                Value::Null,
                "Preferred",
            ),
            (
                "custom_scaling",
                json!(true),
                json!("v1:ordinary"),
                "Centered",
            ),
            ("custom_scaling", json!(true), Value::Null, "Preferred"),
            (
                "custom_scaling",
                json!(true),
                json!("v1:ordinary"),
                "Preferred",
            ),
        ] {
            let restart = |marked: bool| {
                let mut j = pending.clone();
                let mut g = accepted.clone();
                let snapshot = if slot == "known-good" {
                    &mut g["data"]
                } else {
                    &mut j["data"][slot]
                };
                let active = &mut snapshot["outputs"][0]["state"]["Active"];
                active["timing"] = timing.clone();
                active["preferences"]["scaling"] = json!(scaling);
                if marked {
                    active[field] = hint.clone();
                }
                for (file, value) in [(&journal, j), (&good, g), (&layout, initial.clone())] {
                    fs::write(file, value.to_string()).unwrap();
                }
                let run = |cmd: &str| {
                    let output = c.cmd(cmd).output().unwrap();
                    assert!(
                        output.status.success(),
                        "{slot} {field} {hint} {timing} {scaling} {output:?}"
                    );
                    serde_json::from_slice::<Value>(&output.stdout).unwrap()["outcome"].clone()
                };
                assert_eq!(run("profiles apply current"), "no_change");
                assert_eq!(c.state(), "rolled_back");
                let restored = read(&layout);
                assert_eq!(run("restore --known-good"), "applied");
                let mut states = [restored, read(&layout)];
                for state in &mut states {
                    // A valid observed hint can survive in the simulator.
                    if let Some(active) = state[0][1].as_object_mut() {
                        active.remove("custom_scaling");
                    }
                }
                states
            };
            assert_eq!(
                restart(false),
                restart(true),
                "{slot} {field} {hint} {timing} {scaling}"
            );
        }
    }
}
