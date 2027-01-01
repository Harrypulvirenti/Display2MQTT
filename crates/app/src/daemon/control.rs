//! Commands use the same private state directory, singleton and test slot as the daemon.
use super::{files, runtime};
use crate::{
    config,
    output::{Report, error},
    password, startup,
};
use display2mqtt_core::{ProfileName, TransitionError, TransitionLock, Watchdog};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Report>;
pub(super) fn fail(exit: u8, code: &str, message: &str) -> Report {
    let mut r = Report::failure(error(exit, message));
    r.data = json!({"code":code});
    r
}
pub(super) fn state() -> Report {
    fail(
        1,
        "state_unavailable",
        "Cannot inspect the private daemon state.",
    )
}
pub(super) fn unavailable() -> Report {
    fail(
        1,
        "status_unavailable",
        "Cannot read the running daemon's status.",
    )
}
pub(super) fn snapshot(dir: &Path) -> Result<Value> {
    // A replacement may retire the publication between read and probe.
    let first = read_snapshot(dir)?;
    if first["running"] == true && first["started"].is_null() {
        return read_snapshot(dir);
    }
    Ok(first)
}
fn read_snapshot(dir: &Path) -> Result<Value> {
    let idle = |running: bool| {
        json!({
            "running":running,"started":(!running).then_some(false),
            "connected":false,"last_error":null,"profile":null,"config_path":null
        })
    };
    if !dir.try_exists().map_err(|_| state())? {
        return Ok(idle(files::running(dir).map_err(|_| state())?));
    }
    if !files::locked(dir, "daemon.lock").map_err(|_| state())? {
        #[cfg(not(feature = "sim"))]
        let active = display2mqtt_windows::lifecycle::active().map_err(|_| state())?;
        #[cfg(feature = "sim")]
        let active = false;
        return Ok(idle(active));
    }
    let path = dir.join("daemon-status.json");
    files::direct(&path).map_err(|_| unavailable())?;
    let f = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(idle(true)),
        Err(_) => return Err(unavailable()),
    };
    let mut bytes = Vec::new();
    f.take(262145)
        .read_to_end(&mut bytes)
        .map_err(|_| unavailable())?;
    if bytes.len() > 262144 {
        return Err(unavailable());
    }
    let mut v: Value = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
    let publication = v["publication"].as_u64().ok_or_else(unavailable)?;
    let started = v["started"].as_bool().ok_or_else(unavailable)?;
    let connected = v["connected"].as_bool().ok_or_else(unavailable)?;
    if v["schema_version"] != 1
        || !v.get("launch").is_some_and(|id| {
            id.is_null()
                || id
                    .as_u64()
                    .is_some_and(|n| (1..=u32::MAX as u64).contains(&n))
        })
        || !v["config_path"]
            .as_str()
            .is_some_and(|p| Path::new(p).is_absolute())
        || !v
            .get("profile")
            .is_some_and(|p| p.is_null() || p.as_str().is_some_and(|s| ProfileName::new(s).is_ok()))
        || !started && (connected || !v["profile"].is_null() || !v["last_error"].is_null())
    {
        return Err(unavailable());
    }
    let last = v.get("last_error").ok_or_else(unavailable)?;
    let connection_error = matches!(
        last.as_str(),
        Some(
            "broker_protocol"
                | "broker_unreachable"
                | "client_id_refused"
                | "broker_unavailable"
                | "login_refused"
                | "tls_failed"
                | "subscription_refused"
                | "broker_timeout"
        )
    );
    if connection_error && connected
        || !connection_error
            && !last.is_null()
            && serde_json::from_value::<display2mqtt_mqtt::ErrorCode>(last.clone()).is_err()
    {
        return Err(unavailable());
    }
    if !files::locked(dir, &format!("daemon-status-{publication}.lock"))
        .map_err(|_| unavailable())?
    {
        return Ok(idle(true));
    }
    v["running"] = json!(true);
    Ok(v)
}

pub fn status() -> Report {
    let v = match runtime::open(false, false)
        .map_err(|_| state())
        .and_then(|rt| snapshot(&rt.dir))
    {
        Ok(v) => v,
        Err(r) => return r,
    };
    status_report(v)
}
fn status_report(v: Value) -> Report {
    let mut r = Report::new(
        format!(
            "Running: {}\nStarted: {}\nConnected: {}",
            v["running"], v["started"], v["connected"]
        ),
        json!({}),
    );
    if let Some(token) = v["runtime_revision"].as_str() {
        r.data["runtime_revision"] = json!(token);
    }
    r.data["config_revision"] = json!(v["config_revision"].as_str());
    for key in [
        "running",
        "started",
        "connected",
        "profile",
        "last_error",
        "config_path",
    ] {
        r.data[key] = v[key].clone();
        if let Some(s) = v[key].as_str() {
            r.line(format!("{key}: {s}"));
        }
    }
    r
}

pub fn restart(explicit: Option<PathBuf>) -> Report {
    ordered(explicit).unwrap_or_else(|r| r)
}
fn invalid() -> Report {
    fail(
        3,
        "invalid_settings",
        "Check the daemon configuration before restarting.",
    )
}
fn validate(dir: &Path, path: &Path) -> Result<()> {
    let m = config::validated(path)
        .map_err(|e| {
            if e.1 == display2mqtt_core::TOO_MANY_APPROVED_PROFILES {
                config::settings::approval_limit_report()
            } else {
                invalid()
            }
        })?
        .mqtt
        .ok_or_else(invalid)?;
    match std::env::var("DISPLAY2MQTT_MQTT_PASSWORD") {
        Ok(p) if !p.is_empty() => {
            if m.username.is_none() || p.len() > 65535 {
                return Err(invalid());
            }
        }
        Err(std::env::VarError::NotUnicode(_)) => return Err(invalid()),
        _ if m.username.is_some()
            && !password::stored(dir, &m.device_id).map_err(|_| {
                fail(
                    1,
                    "password_unavailable",
                    "Cannot read the stored password.",
                )
            })? =>
        {
            return Err(fail(
                3,
                "password_missing",
                "Store an MQTT password before restarting.",
            ));
        }
        _ => (),
    }
    Ok(())
}
const STEP: Duration = Duration::from_millis(25);
pub(super) fn stop(limit: Duration) -> Result<bool> {
    stop_while(limit, || Ok(()))
}
pub(super) fn stop_while(limit: Duration, check_owner: impl Fn() -> Result<()>) -> Result<bool> {
    check_owner()?;
    let signal = || fail(1, "stop_failed", "Cannot signal the running daemon.");
    #[cfg(not(feature = "sim"))]
    let sent = display2mqtt_windows::lifecycle::request_stop().map_err(|_| signal())?;
    // The Windows event covers an early startup retry, even when the
    // state directory cannot yet be opened. Always signal it first.
    let dir = runtime::open(false, false).map_err(|_| state())?.dir;
    #[cfg(feature = "sim")]
    let sent = {
        files::private()
            .create_new(true)
            .open(dir.join("sim-stop"))
            .map_err(|_| signal())?;
        true
    };
    let end = Instant::now() + limit;
    while files::running(&dir).map_err(|_| state())? {
        check_owner()?;
        if !sent {
            return Err(signal());
        }
        if Instant::now() >= end {
            return Err(fail(
                1,
                "stop_timeout",
                "The daemon is still stopping. Check its status.",
            ));
        }
        thread::sleep(STEP);
    }
    Ok(sent)
}

fn ordered(explicit: Option<PathBuf>) -> Result<Report> {
    let rt = runtime::open(true, false).map_err(|_| state())?;
    let dir = &rt.dir;
    let _reservation = reserve(dir)?;
    let old = snapshot(dir)?;
    let running = old["running"] == true;
    let path = match explicit {
        Some(p) => p,
        None if running => PathBuf::from(old["config_path"].as_str().ok_or_else(unavailable)?),
        None => startup::saved_config()
            .map_err(|_| {
                fail(
                    1,
                    "startup_unavailable",
                    "Cannot inspect startup registration.",
                )
            })?
            .map_or_else(crate::default_path, Ok)
            .map_err(|_| invalid())?,
    };
    let path = std::path::absolute(path).map_err(|_| invalid())?;
    if path.to_str().is_none() {
        return Err(invalid());
    }
    let launcher = startup::launcher().map_err(|_| state())?;
    if !cfg!(feature = "sim") && !launcher.is_file() {
        return Err(fail(
            1,
            "launcher_missing",
            "Keep the launcher beside display2mqtt.exe.",
        ));
    }
    validate(dir, &path)?;
    #[cfg(feature = "sim")]
    let fault = std::env::var("DISPLAY2MQTT_SIM_FAULT").unwrap_or_default();
    let limit = Duration::from_secs(30);
    #[cfg(feature = "sim")]
    let limit = if matches!(
        fault.as_str(),
        "restart-short" | "restart-late" | "restart-start-timeout" | "restart-stop-timeout"
    ) {
        Duration::from_millis(250)
    } else {
        limit
    };
    let mutex = idle(&rt, limit, || validate(dir, &path), || Ok(()))?;
    // Windows mutex ownership is thread-local. All exits drop this guard
    // on the acquiring thread, including stop and launch timeouts.
    let now = snapshot(dir)?;
    if now["running"] != old["running"]
        || now["config_path"] != old["config_path"]
        || now["launch"] != old["launch"]
    {
        return Err(unavailable());
    }
    #[cfg(feature = "sim")]
    if fault == "restart-pause" {
        let end = Instant::now() + limit;
        fs::write(dir.join("restart-held"), []).map_err(|_| state())?;
        while !dir.join("restart-go").exists() && Instant::now() < end {
            thread::sleep(STEP);
        }
    }
    if running {
        stop(limit)?;
    }
    // Only the child of this launcher inherits our ID. A separate
    // foreground daemon winning the startup race cannot report success.
    let id = std::process::id();
    launch(&launcher, dir, &path, id, limit)?;
    // The replacement needs this mutex for normal startup recovery.
    drop(mutex);
    let end = Instant::now() + limit;
    loop {
        match snapshot(dir) {
            // Recovery precedes publication. The old file may still be unreadable.
            Err(r) if r.data["code"] == "status_unavailable" => (),
            Err(r) => return Err(r),
            Ok(v) if v["running"] != true => return Err(start_failed()),
            Ok(v) if v["started"].is_null() => (),
            Ok(v) if v["launch"] != id || v["config_path"] != json!(path) => {
                return Err(start_failed());
            }
            Ok(v) if v["started"] == true => break,
            Ok(_) => (),
        }
        if Instant::now() >= end {
            return Err(start_timeout());
        }
        thread::sleep(STEP);
    }
    Ok(Report::new(
        "Background daemon started",
        json!({"running":true,"restarted":running,"config_path":path}),
    ))
}
fn start_failed() -> Report {
    fail(1, "start_failed", "Cannot start the background daemon.")
}
fn start_timeout() -> Report {
    fail(
        1,
        "start_timeout",
        "The daemon may still come up. Check daemon status.",
    )
}
fn launch(launcher: &Path, dir: &Path, path: &Path, id: u32, limit: Duration) -> Result<()> {
    #[cfg(feature = "sim")]
    let fault = std::env::var("DISPLAY2MQTT_SIM_FAULT").unwrap_or_default();
    #[cfg(feature = "sim")]
    if matches!(fault.as_str(), "restart-pause" | "restart-launch-failed") {
        return Err(start_failed());
    }
    let mut cmd = if cfg!(feature = "sim") {
        let mut cmd = Command::new(std::env::current_exe().map_err(|_| start_failed())?);
        cmd.args(["daemon", "--background"]);
        cmd
    } else {
        Command::new(launcher)
    };
    cmd.arg("--config")
        .arg(path)
        .env("DISPLAY2MQTT_LAUNCH_ID", id.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(feature = "sim")]
    let launch = match fault.as_str() {
        // The integration test owns and reaps the replacement, even on panic.
        "restart-managed" | "restart-late" => {
            files::private()
                .create_new(true)
                .open(dir.join("sim-launch"))
                .map_err(|_| start_failed())?;
            false
        }
        "restart-start-timeout" => false,
        _ => true,
    };
    #[cfg(not(feature = "sim"))]
    let launch = true;
    let mut child = launch
        .then(|| cmd.spawn())
        .transpose()
        .map_err(|_| start_failed())?;
    let end = Instant::now() + limit.min(Duration::from_secs(5));
    loop {
        if let Some(p) = &mut child
            && let Some(exit) = p.try_wait().map_err(|_| start_failed())?
        {
            if !exit.success() {
                return Err(start_failed());
            }
            child = None;
        }
        // The replacement cannot publish until recovery has the display mutex.
        if files::locked(dir, "daemon.lock").map_err(|_| state())? {
            break;
        }
        if Instant::now() >= end {
            return Err(start_timeout());
        }
        thread::sleep(STEP);
    }
    Ok(())
}

pub(super) fn reserve(dir: &Path) -> Result<fs::File> {
    let reservation = files::lock_file(dir, "restart.lock").map_err(|_| state())?;
    reservation.try_lock().map_err(|e| match e {
        fs::TryLockError::WouldBlock => fail(
            9,
            "restart_busy",
            "Another restart or maintenance operation is in progress.",
        ),
        _ => state(),
    })?;
    Ok(reservation)
}
pub(super) fn idle(
    rt: &runtime::Runtime,
    limit: Duration,
    validate_again: impl Fn() -> Result<()>,
    check_owner: impl Fn() -> Result<()>,
) -> Result<crate::watchdog::Guard> {
    // A selected file can live on a slow share. Recheck after contention,
    // outside the mutex, then acquire and inspect the slot together again.
    let end = Instant::now() + limit;
    let mut recheck = false;
    loop {
        check_owner()?;
        if Instant::now() >= end {
            return Err(fail(
                9,
                "busy",
                "A transition or timed test is still running.",
            ));
        }
        match rt.acquire().and_then(|g| rt.ensure_idle().map(|_| g)) {
            Ok(g) if recheck => {
                drop(g);
                validate_again()?;
                recheck = false;
                continue;
            }
            Ok(g) if Instant::now() < end => return Ok(g),
            Ok(_) | Err(TransitionError::Busy) => recheck = true,
            Err(_) => return Err(state()),
        }
        thread::sleep(STEP);
    }
}

pub fn remove_discovery(
    path: std::result::Result<PathBuf, crate::output::Problem>,
    dry_run: bool,
    expected: Option<&str>,
) -> Report {
    let invalid = || {
        fail(
            3,
            "invalid_settings",
            "Check the MQTT configuration. The device stays in Home Assistant.",
        )
    };
    let Ok(path) = path else { return invalid() };
    // Never reopen the file between checking the preview and selecting the broker.
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e)
            if expected.is_some()
                && matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData
                ) =>
        {
            return config::settings::conflict();
        }
        Err(_) => return invalid(),
    };
    let revision = config::settings::revision(&text);
    if expected.is_some_and(|r| r != revision) {
        return config::settings::conflict();
    }
    let Some(m) = display2mqtt_core::Config::parse(&text)
        .ok()
        .and_then(|c| c.mqtt)
    else {
        return invalid();
    };
    let Ok(t) = display2mqtt_mqtt::ClientOptions::validate_settings(&m) else {
        return invalid();
    };
    let topic = t.discovery;
    let destination = format!("Host {}, port {}, topic {topic}.", m.host, m.port);
    let mut data = json!({"host":m.host,"port":m.port,"topic":topic});
    if dry_run {
        data["revision"] = json!(revision);
        return Report::new(format!("{destination} Revision {revision}."), data);
    }
    let clear = || -> Result<()> {
        let dir = runtime::open(true, false).map_err(|_| state())?.dir;
        let running = || {
            fail(
                9,
                "daemon_running",
                "Stop the daemon before removing discovery.",
            )
        };
        if files::running(&dir).map_err(|_| state())? {
            return Err(running());
        }
        // Exclude a daemon racing this standalone command. A maintenance
        // hold blocks admission separately and does not own this lease.
        let lease = files::lock_file(&dir, "daemon.lock").map_err(|_| state())?;
        lease.try_lock().map_err(|_| running())?;
        match files::Entities::record(&dir.join("entities.json")) {
            Ok(data) if data["topic"] != topic => {
                return Err(fail(
                    1,
                    "topic_changed",
                    "The last discovery topic differs from the current configuration.",
                ));
            }
            Ok(data) if !files::Entities::same_broker(&data, &m) => {
                return Err(fail(1, "broker_changed", files::MANUAL));
            }
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(fail(
                    1,
                    "discovery_unknown",
                    "No discovery publication is known for this installation. In Home Assistant, open Settings > Devices & services > Devices, select the device and choose Delete from the Device info menu.",
                ));
            }
            Err(_) => {
                return Err(fail(
                    1,
                    "discovery_unavailable",
                    "Cannot verify the last discovery topic.",
                ));
            }
        }
        let unavailable = || fail(1, "password_unavailable", "Cannot read the MQTT password.");
        let password = match std::env::var("DISPLAY2MQTT_MQTT_PASSWORD") {
            Ok(v) if !v.is_empty() => Some(v),
            Err(std::env::VarError::NotUnicode(_)) => return Err(unavailable()),
            _ if m.username.is_some() => Some(
                password::load(&dir, &m.device_id)
                    .map_err(|_| unavailable())?
                    .ok_or_else(|| fail(3, "password_missing", "The MQTT password is missing."))?,
            ),
            _ => None,
        };
        password::warn_transport(&m);
        display2mqtt_mqtt::remove_discovery(
            &m,
            display2mqtt_mqtt::ClientOptions {
                password,
                ..Default::default()
            },
        )
        .map_err(|code| {
            fail(
                1,
                code,
                "No broker acknowledgement received for the discovery message.",
            )
        })
    };
    match clear() {
        Ok(()) => {
            data["acknowledged"] = json!(true);
            Report::new(
                format!(
                    "{destination} The broker acknowledged receipt. This does not confirm publish permission, retained message deletion or removal from Home Assistant."
                ),
                data,
            )
        }
        Err(mut r) => {
            if let Some(p) = &mut r.problem {
                p.1.push_str(&format!(
                    " Assume the device stays in Home Assistant. {destination}"
                ));
            }
            data["acknowledged"] = json!(false);
            data["code"] = r.data["code"].take();
            r.data = data;
            r
        }
    }
}

#[test]
fn old_status_has_null_revision() {
    let report = status_report(
        json!({"running":true,"started":true,"connected":true,"config_path":"old","profile":null,"last_error":null}),
    );
    assert_eq!(report.data.get("config_revision"), Some(&Value::Null));
}
