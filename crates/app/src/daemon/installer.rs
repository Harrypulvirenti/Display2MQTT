//! Private interface for Setup. All commands run from the extracted copy.
//! The hold is a child of prepare, owned by Setup (not the short-lived parent).
use super::{control, files, runtime};
use crate::{
    config,
    output::{Problem, Report, error},
    password, startup,
};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const CLI: &str = "display2mqtt.exe";
const UI: &str = "display2mqtt-ui.exe";
const LAUNCHER: &str = "display2mqtt-launcher.exe";
const VERSION: &str = "Display2MQTT.version";
// Write the marker first so an interrupted fresh install can be repaired.
const PAYLOAD: [&str; 8] = [
    VERSION,
    CLI,
    LAUNCHER,
    UI,
    "LICENSE",
    "THIRD-PARTY-NOTICES.txt",
    "Inno-LICENSE.txt",
    "MICROSOFT-TERMS.txt",
];
const REPAIR: &str =
    "Installation incomplete. Run Setup again to repair Display2MQTT before starting it.";
const BUSY: &str = "Finish or undo the current display change and wait for other maintenance to finish, then retry.";
type Result<T> = std::result::Result<T, Problem>;

#[derive(clap::Args)]
pub(crate) struct Location {
    #[arg(long)]
    app: PathBuf,
    #[arg(long)]
    owner_pid: u32,
}
#[derive(clap::Subcommand)]
pub(crate) enum Operation {
    #[command(hide = true)]
    Prepare(Location),
    #[command(hide = true)]
    Finish(Location),
    #[command(hide = true)]
    Undo(Location),
    #[command(hide = true)]
    Preview(Location),
    #[command(hide = true)]
    Remove {
        #[command(flatten)]
        location: Location,
        #[arg(long)]
        discovery: bool,
        #[arg(long)]
        password: bool,
        #[arg(long)]
        data: bool,
    },
}

struct Setup {
    app: PathBuf,
    incoming: PathBuf,
    session: PathBuf,
    dir: PathBuf,
    pid: u32,
}

fn io_error(_: io::Error) -> Problem {
    error(
        1,
        "Check the installation folder and file permissions, then retry.",
    )
}
fn read(path: &Path) -> Result<Value> {
    files::direct(path).map_err(io_error)?;
    serde_json::from_slice(&fs::read(path).map_err(io_error)?).map_err(|_| error(1, REPAIR))
}
fn version(path: &Path) -> Result<[u64; 3]> {
    let invalid = || {
        error(
            1,
            "Cannot identify the installed version. Check the installation folder.",
        )
    };
    files::direct(path).map_err(io_error)?;
    fs::read_to_string(path)
        .map_err(io_error)?
        .trim()
        .split('.')
        .map(str::parse)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| invalid())?
        .try_into()
        .map_err(|_| invalid())
}
fn child(exe: &Path) -> Command {
    let mut c = Command::new(exe);
    if let Some(dir) = exe.parent() {
        c.current_dir(dir);
    }
    #[cfg(windows)]
    display2mqtt_windows::startup::hide(&mut c);
    c.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    c
}
fn reply(c: &mut Command, failure: &str) -> Result<Value> {
    let out = c
        .stdout(Stdio::piped())
        .output()
        .map_err(|_| error(1, failure))?;
    if out.status.code() == Some(9) {
        return Err(error(9, BUSY));
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|_| error(1, failure))?;
    if !out.status.success() || v["schema_version"] != 1 || v["exit_code"] != 0 {
        return Err(error(1, failure));
    }
    Ok(v)
}
// Detect a missing or damaged private backup before restoring any file.
fn fingerprint(path: &Path) -> Result<Value> {
    use std::hash::{DefaultHasher, Hasher};
    files::direct(path).map_err(io_error)?;
    if !path.try_exists().map_err(io_error)? {
        return Ok(Value::Null);
    }
    let mut hash = DefaultHasher::new();
    hash.write(&fs::read(path).map_err(io_error)?);
    Ok(json!(hash.finish()))
}
// Unix permits renaming and unlinking an open file. Model a Windows
// handle without delete sharing in simulator tests using an advisory lock.
#[cfg(all(unix, feature = "sim"))]
fn check_sharing(path: &Path) -> io::Result<()> {
    if path.try_exists()? {
        File::open(path)?
            .try_lock_shared()
            .map_err(io::Error::from)?;
    }
    Ok(())
}
fn copy_checked(src: &Path, dst: &Path, holder: &Setup) -> Result<()> {
    files::direct(src).map_err(io_error)?;
    files::direct(dst).map_err(io_error)?;
    // Never truncate an existing file (it may also have another name).
    let stage = dst.with_extension(format!("{}.new", std::process::id()));
    let mut out = files::private()
        .create_new(true)
        .open(&stage)
        .map_err(io_error)?;
    let result = (|| -> io::Result<()> {
        io::copy(&mut File::open(src)?, &mut out)?;
        out.sync_all()?;
        drop(out);
        #[cfg(unix)]
        fs::set_permissions(&stage, src.metadata()?.permissions())?;
        if fs::read(src)? != fs::read(&stage)? {
            return Err(io::Error::other("copy mismatch"));
        }
        holder.live().map_err(|_| io::Error::other("hold lost"))?;
        #[cfg(all(unix, feature = "sim"))]
        check_sharing(dst)?;
        fs::rename(&stage, dst)
    })();
    if result.is_err() {
        let _ = fs::remove_file(stage);
    }
    result.map_err(io_error)
}
fn wait(seconds: u64, mut done: impl FnMut() -> Result<bool>) -> Result<()> {
    let end = Instant::now() + Duration::from_secs(seconds);
    while !done()? {
        if Instant::now() >= end {
            return Err(error(
                1,
                "Maintenance timed out. Check daemon status before retrying.",
            ));
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

pub(crate) fn run(op: Operation) -> Result<Report> {
    use Operation::*;
    let location = match &op {
        Prepare(l) | Finish(l) | Undo(l) | Preview(l) | Remove { location: l, .. } => l,
    };
    let app = &location.app;
    let pid = location.owner_pid;
    if !app.is_absolute()
        || app.file_name().and_then(|s| s.to_str()) != Some("Display2MQTT")
        || pid == 0
    {
        return Err(error(1, "Invalid installation location."));
    }
    let dir = runtime::open(true, false)?.dir;
    let session = dir.join(format!("installer-{pid}"));
    let incoming = std::env::current_exe()
        .map_err(io_error)?
        .parent()
        .ok_or_else(|| error(1, REPAIR))?
        .to_owned();
    if incoming == *app {
        return Err(error(1, "Run maintenance from the temporary copy."));
    }
    let s = Setup {
        app: app.clone(),
        incoming,
        session,
        dir,
        pid,
    };
    files::direct(&s.session.join("live.lock")).map_err(io_error)?;
    for name in PAYLOAD {
        files::direct(&app.join(name)).map_err(io_error)?;
    }
    match op {
        Preview(_) => s.preview(),
        Finish(_) | Undo(_) => s.end(matches!(op, Undo(_))),
        Prepare(_) => s.begin(None),
        Remove {
            discovery,
            password,
            data,
            ..
        } => s.begin(Some([discovery, password, data])),
    }
}

impl Setup {
    fn live(&self) -> Result<()> {
        if !files::locked(&self.session, "live.lock")? {
            return Err(error(1, REPAIR));
        }
        let v = read(&self.session.join("ready.json"))?;
        if v["schema_version"] != 1 || v["ready"] != true || v["exit_code"] != 0 {
            return Err(error(1, REPAIR));
        }
        Ok(())
    }
    fn quit(&self) -> Result<bool> {
        let v = reply(
            child(&self.incoming.join(UI)).arg("--quit"),
            "Close the tray from its menu and try again.",
        )?;
        v["was_running"]
            .as_bool()
            .ok_or_else(|| error(1, "Cannot confirm tray shutdown."))
    }
    fn acquire(&self) -> Result<()> {
        let mut holder = child(&self.incoming.join(CLI))
            .args(["maintenance", "hold", "--owner-pid"])
            .arg(self.pid.to_string())
            .arg("--session")
            .arg(&self.session)
            .spawn()
            .map_err(io_error)?;
        wait(70, || {
            if let Some(status) = holder.try_wait().map_err(io_error)? {
                return Err(if status.code() == Some(9) {
                    error(9, BUSY)
                } else {
                    error(
                        1,
                        "Cannot stop the background program safely. Check daemon status and close any older version.",
                    )
                });
            }
            self.session
                .join("ready.json")
                .try_exists()
                .map_err(io_error)
        })?;
        self.live()
    }
    fn release(&self) -> Result<()> {
        File::create_new(self.session.join("release")).map_err(io_error)?;
        wait(10, || Ok(!files::locked(&self.session, "live.lock")?))
    }
    fn resume_daemon(&self) -> Result<()> {
        let state = self.session.join("state.json");
        if state.try_exists().map_err(io_error)? {
            let v = read(&state)?;
            if v["running"] == true {
                let path = v["config_path"].as_str().ok_or_else(|| error(1, REPAIR))?;
                let failure = "Check daemon status. Resume the background program with its previous configuration.";
                // Stop can settle after the holder times out or dies before ready.
                if !self.session.join("ready.json").is_file() {
                    wait(30, || Ok(!files::running(&self.dir)?))?;
                }
                let status = control::snapshot(&self.dir).map_err(|_| error(1, failure))?;
                if status["running"] == false {
                    let result = reply(
                        child(&self.app.join(CLI))
                            .args(["--json", "--config", path, "daemon", "restart"]),
                        failure,
                    )?;
                    if result["running"] != true || result["config_path"] != path {
                        return Err(error(1, failure));
                    }
                } else if status["started"] != true
                    || status["config_path"] != path
                    || !self.session.join("ready.json").exists()
                {
                    return Err(error(1, failure));
                }
            }
        }
        Ok(())
    }
    fn resume(&self, tray: bool) -> Result<()> {
        if !self.app.join(VERSION).try_exists().map_err(io_error)? {
            let state = self.session.join("state.json");
            if tray || (state.try_exists().map_err(io_error)? && read(&state)?["running"] == true) {
                return Err(error(
                    1,
                    "Open Display2MQTT from your ZIP folder to start it again.",
                ));
            }
            return Ok(());
        }
        let daemon = self.resume_daemon();
        if tray {
            child(&self.app.join(UI))
                .arg("--tray")
                .spawn()
                .map_err(|_| error(1, "Open Display2MQTT to resume the tray."))?;
        }
        daemon
    }
    fn begin(&self, remove: Option<[bool; 3]>) -> Result<Report> {
        let installed = self.app.join(VERSION).try_exists().map_err(io_error)?;
        if remove.is_none() {
            let new = version(&self.incoming.join(VERSION))?;
            if installed && version(&self.app.join(VERSION))? > new {
                return Err(error(
                    1,
                    "A newer version is installed. Use that version or a newer installer.",
                ));
            }
            for name in PAYLOAD {
                let src = self.incoming.join(name);
                files::direct(&src).map_err(io_error)?;
                if !src.is_file()
                    || (!installed && self.app.join(name).try_exists().map_err(io_error)?)
                {
                    return Err(error(
                        1,
                        "Check the incoming files and existing destination.",
                    ));
                }
            }
        } else if !installed {
            return Err(error(1, REPAIR));
        }
        let reg = startup::registration()?;
        let mut migration = None;
        let mut owned = false;
        if let Some(value) = reg.as_deref() {
            let invalid = || {
                error(
                    1,
                    "Unrecognised sign-in entry. Check Startup apps before continuing.",
                )
            };
            let (exe, cfg) = startup::target(value).ok_or_else(invalid)?;
            let exe = Path::new(exe);
            if exe.file_name().and_then(|s| s.to_str()) != Some(LAUNCHER) {
                return Err(invalid());
            }
            owned = exe == self.app.join(LAUNCHER);
            if !owned && remove.is_none() {
                migration = Some(startup::command(
                    &self.app.join(LAUNCHER),
                    cfg.map(Path::new),
                )?);
            }
        }
        fs::create_dir_all(&self.session).map_err(io_error)?;
        // PID reuse must never resurrect another attempt's state or consent.
        for entry in fs::read_dir(&self.session).map_err(io_error)? {
            let name = entry.map_err(io_error)?.file_name();
            #[cfg(feature = "sim")]
            if name == std::ffi::OsString::from(format!("owner-{}", self.pid)) {
                continue;
            }
            if remove.is_some() && name == "preview.json" {
                continue;
            }
            return Err(error(
                1,
                "Previous recovery files exist. Close Setup and start it again.",
            ));
        }
        let backup = self.session.join("previous");
        fs::create_dir(&backup).map_err(io_error)?;
        let mut tray = self.quit().inspect_err(|_| self.clean())?;
        let mut changed = false;
        let mut migrated = false;
        let mut result = (|| {
            self.acquire()?;
            tray |= self.quit()?;
            self.live()?;
            if startup::registration()? != reg {
                return Err(error(1, "Sign-in changed during installation. Retry."));
            }
            if let Some(choices) = remove {
                return self.remove(
                    choices,
                    owned.then_some(reg.as_deref()).flatten(),
                    &mut changed,
                );
            }
            fs::create_dir_all(&self.app).map_err(io_error)?;
            let mut saved = json!({});
            for name in PAYLOAD {
                let old = self.app.join(name);
                if old.try_exists().map_err(io_error)? {
                    copy_checked(&old, &backup.join(name), self)?;
                    saved[name] = fingerprint(&backup.join(name))?;
                }
            }
            files::write_json(
                &self.session.join("plan.json"),
                &json!({
                    "saved": saved, "app": self.app,
                    "tray": tray, "old": reg, "new": migration
                }),
            )
            .map_err(io_error)?;
            for name in PAYLOAD {
                self.live()?;
                changed = true;
                copy_checked(&self.incoming.join(name), &self.app.join(name), self)?;
            }
            self.verify()?;
            if let Some(new) = migration.as_deref() {
                self.live()?;
                startup::replace_registration(reg.as_deref(), Some(new))?;
                migrated = true;
            }
            Ok(Report::new(
                if installed {
                    "Updated Display2MQTT."
                } else {
                    "Installed Display2MQTT."
                },
                json!({}),
            ))
        })();
        if let Err(cause) = &mut result {
            if changed && remove.is_some() {
                // Optional cleanup cannot be undone. Preserve its result and the
                // exact removal failure, and never launch a partial installation.
                return result;
            }
            let restored = !changed || self.restore(migrated).is_ok();
            let recovery = self.release().and_then(|()| {
                if !restored {
                    return Err(error(1, REPAIR));
                }
                self.resume(tray)
            });
            match recovery {
                Ok(()) => self.clean(),
                Err(advice) => {
                    // Preserve the refusal and exit code even if resuming needs help.
                    cause.1.push(' ');
                    cause.1.push_str(&advice.1);
                }
            }
        }
        result
    }
    fn verify(&self) -> Result<()> {
        for name in PAYLOAD {
            self.live()?;
            if fs::read(self.app.join(name)).map_err(io_error)?
                != fs::read(self.incoming.join(name)).map_err(io_error)?
            {
                return Err(error(1, REPAIR));
            }
        }
        Ok(())
    }
    fn restore(&self, migrated: bool) -> Result<()> {
        let plan = read(&self.session.join("plan.json"))?;
        if !plan["saved"].is_object() {
            return Err(error(1, REPAIR));
        }
        let saved = &plan["saved"];
        let mut complete = true;
        if migrated && let Some(new) = plan["new"].as_str() {
            self.live()?;
            complete = startup::replace_registration(Some(new), plan["old"].as_str()).is_ok();
        }
        // A locked destination may be exactly the old file. Never rewrite
        // that one, and do not let one bad backup strand other replacements.
        for name in PAYLOAD.into_iter().rev() {
            self.live()?;
            let dest = self.app.join(name);
            if fingerprint(&dest).is_ok_and(|v| v == saved[name]) {
                continue;
            }
            if saved[name].is_null() {
                let _ = files::clear_status(&dest);
            } else {
                let old = self.session.join("previous").join(name);
                if fingerprint(&old).is_ok_and(|v| v == saved[name]) {
                    let _ = copy_checked(&old, &dest, self);
                }
            }
        }
        // The entire final set determines whether restarting is safe.
        for name in PAYLOAD {
            self.live()?;
            complete &= fingerprint(&self.app.join(name)).is_ok_and(|v| v == saved[name]);
        }
        if !complete {
            return Err(error(1, REPAIR));
        }
        Ok(())
    }
    fn end(&self, undo: bool) -> Result<Report> {
        self.live()?;
        let v = read(&self.session.join("plan.json"))?;
        if v["app"] != json!(self.app) {
            return Err(error(1, REPAIR));
        }
        let result = if undo {
            self.restore(true)
        } else {
            self.verify()
        };
        self.release()?;
        result.map_err(|_| error(1, REPAIR))?;
        self.resume(v["tray"] == true)?;
        self.clean();
        Ok(Report::new("Maintenance complete.", json!({})))
    }
    fn preview(&self) -> Result<Report> {
        let status = control::snapshot(&self.dir)
            .map_err(|_| error(1, "Cannot identify the active configuration."))?;
        let path = if status["running"] == true {
            PathBuf::from(
                status["config_path"]
                    .as_str()
                    .ok_or_else(|| error(1, "Cannot identify the active configuration."))?,
            )
        } else {
            startup::saved_config()?.unwrap_or(crate::default_path()?)
        };
        let invalid = || {
            error(
                3,
                "Cannot check MQTT cleanup. Check file permissions and MQTT settings, then retry before deleting data.",
            )
        };
        // Private one-line replies to Setup. A past discovery record is only
        // evidence for the data prompt, never a destination or consent.
        let local = || {
            let previous = match files::Entities::record(&self.dir.join("entities.json")) {
                // A crash after publication can leave only the intent on disk.
                Ok(record) => Some(
                    record["topic"].is_string()
                        || record["intent"].is_string()
                        || record["pending"]
                            .as_array()
                            .is_some_and(|topics| !topics.is_empty()),
                ),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Some(false),
                Err(_) => None,
            };
            Ok(Report::new(
                match previous {
                    Some(true) => "Previous discovery",
                    Some(false) => "No MQTT",
                    None => "Discovery unknown",
                },
                json!({"mqtt":false,"previous_discovery":previous}),
            ))
        };
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return local(),
            Err(_) => return Err(invalid()),
        };
        let Some(m) = display2mqtt_core::Config::parse(&text)
            .map_err(|_| invalid())?
            .mqtt
        else {
            return local();
        };
        let r = control::remove_discovery(Ok(path.clone()), true, None);
        if r.problem.is_some() {
            return Err(invalid());
        }
        let mut v = r.data;
        if v["revision"] != config::settings::revision(&text) {
            return Err(error(1, "Settings changed. Retry."));
        }
        v["path"] = json!(path);
        v["device"] = json!(m.device_id);
        fs::create_dir_all(&self.session).map_err(io_error)?;
        files::write_json(&self.session.join("preview.json"), &v).map_err(io_error)?;
        Ok(Report::new(
            format!(
                "Device {} on {}:{} at {}",
                m.device_id,
                m.host,
                m.port,
                v["topic"].as_str().unwrap_or_default()
            ),
            v,
        ))
    }
    fn optional(
        &self,
        [discovery, password, data]: [bool; 3],
        completed: &mut String,
    ) -> Result<()> {
        if discovery || password {
            let v = read(&self.session.join("preview.json"))?;
            let path = PathBuf::from(v["path"].as_str().ok_or_else(|| error(1, REPAIR))?);
            let revision = v["revision"].as_str().ok_or_else(|| error(1, REPAIR))?;
            if discovery {
                self.live()?;
                let r = control::remove_discovery(Ok(path.clone()), false, Some(revision));
                if r.problem.is_some() || r.data["acknowledged"] != true {
                    return Err(error(
                        1,
                        "Discovery unconfirmed. The device may remain. Settings and password kept.",
                    ));
                }
                completed.push_str(
                    "Broker acknowledged receipt only. Check the device in Home Assistant. ",
                );
            }
            if data
                && (read(&self.session.join("ready.json"))?["recovery_pending"] != false
                    || super::maintenance::pending(&self.dir)
                    || super::maintenance::data_paths(&self.dir).is_err())
            {
                return Err(error(
                    1,
                    "Cannot safely remove data. Settings and password kept.",
                ));
            }
            if password {
                self.live()?;
                if config::settings::revision(&fs::read_to_string(path).map_err(io_error)?)
                    != revision
                {
                    return Err(error(1, "Settings changed. Settings and password kept."));
                }
                password::clear(v["device"].as_str().unwrap_or_default())?;
                completed.push_str("Password cleared. ");
            }
        }
        if data {
            self.live()?;
            File::create_new(self.session.join("remove-data")).map_err(io_error)?;
            let response = self.session.join("removed.json");
            wait(30, || {
                self.live()?;
                response.try_exists().map_err(io_error)
            })?;
            let v = read(&response)?;
            if v["schema_version"] != 1 || v["exit_code"] != 0 || !v["removed"].is_u64() {
                return Err(error(
                    1,
                    "Settings or state could remain. Check recovery and remaining files.",
                ));
            }
            completed.push_str("Settings and state removed. ");
        }
        Ok(())
    }
    fn remove(
        &self,
        choices: [bool; 3],
        owned: Option<&str>,
        changed: &mut bool,
    ) -> Result<Report> {
        self.live()?;
        if let Some(value) = owned {
            startup::replace_registration(Some(value), None)?;
        }
        *changed = true;
        let mut completed = String::new();
        if owned.is_some() {
            completed.push_str("Sign-in entry removed. ");
        }
        let warning = self.optional(choices, &mut completed).err();
        if let Some(ref p) = warning {
            completed.push_str(&p.1);
            completed.push(' ');
        }
        let removal = PAYLOAD.into_iter().rev().try_for_each(|name| {
            self.live()?;
            let path = self.app.join(name);
            let failed = |_| error(1, format!("Could not remove {name}."));
            #[cfg(all(unix, feature = "sim"))]
            check_sharing(&path).map_err(failed)?;
            files::clear_status(&path).map_err(failed)
        });
        let release = self.release();
        removal
            .and(release)
            .map_err(|p| error(1, format!("{completed}{} {REPAIR}", p.1)))?;
        self.clean();
        clean_locks(&self.dir);
        Ok(Report::new(
            // Even an acknowledged discovery request needs a manual check.
            if warning.is_some() || choices[0] {
                completed
            } else {
                "Done".into()
            },
            json!({"warning":warning.is_some()}),
        ))
    }
    fn clean(&self) {
        let backup = self.session.join("previous");
        for name in PAYLOAD {
            let _ = fs::remove_file(backup.join(name));
        }
        let _ = fs::remove_dir(backup);
        for name in [
            "plan.json",
            "preview.json",
            "ready.json",
            "state.json",
            "live.lock",
            "release",
            "remove-data",
            "removed.json",
        ] {
            let _ = fs::remove_file(self.session.join(name));
        }
        let _ = fs::remove_dir(&self.session);
    }
}

fn clean_locks(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(n) = name.to_str() else { continue };
        if !matches!(
            n,
            "ui.lock"
                | "ui.show.lock"
                | "restart.lock"
                | "daemon.lock"
                | "daemon.log.lock"
                | "password.lock"
        ) && !n
            .strip_prefix("daemon-status-")
            .and_then(|s| s.strip_suffix(".lock"))
            .is_some_and(|s| s.parse::<u64>().is_ok_and(|id| id.to_string() == s))
        {
            continue;
        }
        let path = entry.path();
        if files::direct(&path).is_ok()
            && let Ok(f) = File::options().read(true).write(true).open(&path)
            && f.try_lock().is_ok()
            && f.metadata().is_ok_and(|m| m.len() == 0)
        {
            let _ = fs::remove_file(path);
        }
    }
}
