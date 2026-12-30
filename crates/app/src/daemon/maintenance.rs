//! The temporary helper owns every reservation. Signal files never confer ownership.
use super::{
    control::{self, fail, state},
    files, runtime,
};
use crate::output::{Problem, Report, error};
use display2mqtt_core::{FileStorage, JournalState};
use serde_json::json;
use std::{fs, io, path::Path, thread, time::Duration};

pub(super) const BUSY: &str =
    "Display2MQTT maintenance in progress. Start again after the installer finishes.";
pub(crate) fn admit(_dir: &Path) -> Result<(), Problem> {
    #[cfg(feature = "sim")]
    let active = files::locked(&crate::sim::desktop(_dir), "maintenance.lock")?;
    #[cfg(not(feature = "sim"))]
    let active = display2mqtt_windows::lifecycle::maintenance_active()
        .map_err(|_| error(1, "Cannot check maintenance status."))?;
    if active { Err(error(9, BUSY)) } else { Ok(()) }
}

pub(super) fn pending(dir: &Path) -> bool {
    if files::direct(&dir.join("journal.json")).is_err() {
        return true;
    }
    match FileStorage::new(dir.into()).inspect_journal() {
        Err(_) => true,
        Ok(None) => false,
        Ok(Some(j)) => {
            j.state.unfinished()
                || matches!(j.state, JournalState::Committing { .. })
                || j.unpublished.is_some()
        }
    }
}

fn session_error() -> Report {
    fail(
        1,
        "invalid_session",
        "Use a fresh installer folder without previous signals.",
    )
}
fn owner_error() -> Report {
    fail(
        1,
        "owner_unavailable",
        "The installer is no longer available. Start the installer again.",
    )
}

#[cfg(feature = "sim")]
fn pause(session: &Path, step: &str) {
    if std::env::var("DISPLAY2MQTT_SIM_FAULT").as_deref() == Ok(step) {
        std::fs::write(session.join(step), []).unwrap();
        thread::sleep(Duration::from_secs(15));
    }
}

pub fn hold(pid: u32, session: &Path) -> Result<Report, Report> {
    let meta = session.symlink_metadata().map_err(|_| session_error())?;
    if !meta.is_dir() || crate::config::redirected(&meta) {
        return Err(session_error());
    }
    for name in [
        "state.json",
        "ready.json",
        "release",
        "remove-data",
        "removed.json",
    ] {
        match session.join(name).symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            _ => return Err(session_error()),
        }
    }
    #[cfg(not(feature = "sim"))]
    let owner = display2mqtt_windows::lifecycle::Installer::open(pid).map_err(|_| owner_error())?;
    let check = || {
        #[cfg(not(feature = "sim"))]
        let alive = owner.alive();
        #[cfg(feature = "sim")]
        let alive = files::locked(session, &format!("owner-{pid}")).map_err(|_| owner_error())?;
        if alive { Ok(()) } else { Err(owner_error()) }
    };
    check()?;
    // Outlive all the reservations. A later installer command must never
    // mistake a ready file left by a dead process for a live hold.
    let lease = files::lock_file(session, "live.lock").map_err(|_| session_error())?;
    lease.try_lock().map_err(|_| session_error())?;
    let rt = runtime::open(true, false).map_err(|_| state())?;
    let dir = &rt.dir;
    let _reservation = control::reserve(dir)?;
    #[cfg(feature = "sim")]
    pause(session, "reserved");
    let limit = Duration::from_secs(30);
    #[cfg(feature = "sim")]
    let limit = if std::env::var("DISPLAY2MQTT_SIM_FAULT").as_deref() == Ok("hold-short") {
        Duration::from_millis(250)
    } else {
        limit
    };
    let _mutex = control::idle(&rt, limit, || Ok(()), check)?;
    #[cfg(feature = "sim")]
    pause(session, "idle");
    #[cfg(not(feature = "sim"))]
    let _signal = display2mqtt_windows::lifecycle::maintenance_signal().map_err(|_| state())?;
    #[cfg(feature = "sim")]
    let _signal = {
        let f =
            files::lock_file(&crate::sim::desktop(dir), "maintenance.lock").map_err(|_| state())?;
        f.try_lock().map_err(|_| state())?;
        f
    };
    #[cfg(feature = "sim")]
    pause(session, "sealed");
    let old = control::snapshot(dir)?;
    let running = old["running"] == true;
    if running {
        if old["config_path"].is_null() {
            return Err(control::unavailable());
        }
        if old["maintenance"] != 1 {
            return Err(fail(
                1,
                "incompatible_version",
                "This daemon cannot coordinate an update. Stop the old version manually and retry with a compatible installation.",
            ));
        }
    }
    // A stop can complete after a timeout or after the helper dies. Preserve
    // restart information independently of permission to replace files.
    let recovery = pending(dir);
    let mut result = json!({
        "schema_version":1, "exit_code":0, "ready":false,
        "running":running, "config_path":old["config_path"], "recovery_pending":recovery
    });
    check()?;
    files::write_json(&session.join("state.json"), &result).map_err(|_| session_error())?;
    if running {
        control::stop_while(limit, check)?;
    }
    #[cfg(feature = "sim")]
    pause(session, "stopped");
    if files::running(dir).map_err(|_| state())? {
        return Err(control::unavailable());
    }
    check()?;
    result["ready"] = json!(true);
    files::write_json(&session.join("ready.json"), &result).map_err(|_| session_error())?;
    #[cfg(feature = "sim")]
    pause(session, "ready");
    let mut handled = false;
    loop {
        check()?;
        if session
            .join("release")
            .try_exists()
            .map_err(|_| session_error())?
        {
            break;
        }
        if !handled
            && session
                .join("remove-data")
                .try_exists()
                .map_err(|_| session_error())?
        {
            files::direct(&session.join("remove-data")).map_err(|_| session_error())?;
            check()?;
            let reply = if recovery || pending(dir) {
                json!({"schema_version":1,"exit_code":1,"code":"recovery_pending","error":"Keep the settings and state. Start the daemon to complete recovery first."})
            } else {
                match remove_data(dir) {
                    Ok(count) => json!({"schema_version":1,"exit_code":0,"removed":count}),
                    Err(_) => {
                        json!({"schema_version":1,"exit_code":1,"code":"remove_failed","error":"Could not remove all settings and state. Check remaining files and permissions."})
                    }
                }
            };
            files::write_json(&session.join("removed.json"), &reply)
                .map_err(|_| session_error())?;
            handled = true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    result["ready"] = json!(false);
    Ok(Report::new("Maintenance hold released.", result))
}

fn ui_file(name: &str) -> bool {
    if name == "ui.pid" {
        return true;
    }
    let Some((digits, suffix)) = name.strip_prefix("ui-").and_then(|s| s.split_once('.')) else {
        return false;
    };
    !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && matches!(suffix, "pid" | "quit" | "busy" | "tmp")
}

// Only exact names in the two application directories. Leave lock files,
// staging, quarantined evidence and user-selected configurations alone.
pub(super) fn data_paths(dir: &Path) -> io::Result<Vec<std::path::PathBuf>> {
    let config = crate::default_path().map_err(|_| io::ErrorKind::InvalidInput)?;
    if !config.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    files::direct(&config)?;
    let parent = config.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut paths = vec![config.clone(), parent.join("config.toml.bak")];
    if parent.try_exists()? {
        for entry in fs::read_dir(parent)? {
            let entry = entry?;
            if crate::config::backup_number(
                entry.file_name().as_encoded_bytes(),
                b"config.toml.bak.",
                false,
            )
            .is_some()
            {
                paths.push(entry.path());
            }
        }
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name().to_str().is_some_and(ui_file) {
            paths.push(entry.path());
        }
    }
    for name in [
        "ui.json",
        "ui.show",
        "ui-panic.log",
        "daemon.log",
        "daemon.log.1",
        "daemon-status.json",
        "watchdog.log",
        "entities.json",
        "known-good.json",
        "journal.json",
    ] {
        paths.push(dir.join(name));
    }
    for path in &paths {
        files::direct(path)?;
    }
    Ok(paths)
}

fn remove_data(dir: &Path) -> io::Result<usize> {
    let paths = data_paths(dir)?;
    let mut count = 0;
    for path in paths {
        files::direct(&path)?;
        match fs::remove_file(path) {
            Ok(()) => count += 1,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    Ok(count)
}
