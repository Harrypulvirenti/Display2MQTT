use crate::{Startup, config, daemon::files, output::*, password};
#[cfg(not(feature = "sim"))]
use display2mqtt_windows::startup as registry;
use serde_json::json;
use std::path::{Path, PathBuf};

#[cfg(feature = "sim")]
mod registry {
    use std::{fs, io, path::PathBuf};
    fn path() -> io::Result<PathBuf> {
        let path = crate::sim::open(true, false)
            .map_err(|_| io::Error::other("sim"))?
            .dir
            .join("test-run");
        crate::daemon::files::direct(&path)?;
        Ok(path)
    }
    // The simulator has one synthetic launcher and a case-insensitive spelling.
    pub fn same_file(a: &std::path::Path, b: &std::path::Path) -> io::Result<bool> {
        Ok(a.as_os_str().eq_ignore_ascii_case(b.as_os_str()))
    }
    pub fn read() -> io::Result<Option<String>> {
        match fs::read_to_string(path()?) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            r => r.map(Some),
        }
    }
    pub fn write(value: Option<&str>) -> io::Result<()> {
        if let Some(value) = value {
            fs::write(path()?, value)
        } else if read()?.is_some() {
            fs::remove_file(path()?)
        } else {
            Ok(())
        }
    }
}
const LAUNCHER: &str = "display2mqtt-launcher.exe";
pub(crate) fn launcher() -> Result<PathBuf, Problem> {
    if cfg!(feature = "sim") {
        return Ok(Path::new(if cfg!(windows) { r"C:\test" } else { "/test" }).join(LAUNCHER));
    }
    std::env::current_exe()
        .map(|p| p.with_file_name(LAUNCHER))
        .map_err(|_| error(1, "Cannot locate launcher"))
}
pub(crate) fn command(exe: &Path, config: Option<&Path>) -> Result<String, Problem> {
    let quote = |p: &Path| {
        p.to_str()
            .filter(|s| !s.contains(['"', '\0', '\r', '\n']) && !s.ends_with('\\'))
            .map(|s| format!("\"{s}\""))
            .ok_or_else(|| error(3, "Unsupported startup path"))
    };
    let mut value = quote(exe)?;
    if let Some(p) = config {
        value.push_str(&format!(" --config {}", quote(p)?))
    }
    if value.encode_utf16().count() > 260 {
        return Err(error(
            3,
            "Startup command exceeds 260 characters. Use a shorter path.",
        ));
    }
    Ok(value)
}
pub(crate) fn registration() -> Result<Option<String>, Problem> {
    registry::read().map_err(|_| error(1, "Cannot read startup registration"))
}
pub(crate) fn target(value: &str) -> Option<(&str, Option<&str>)> {
    let (exe, rest) = value.strip_prefix('"')?.split_once('"')?;
    if !Path::new(exe).is_absolute() {
        return None;
    }
    if rest.is_empty() {
        return Some((exe, None));
    }
    let path = rest.strip_prefix(" --config \"")?.strip_suffix('"')?;
    (!path.contains('"') && Path::new(path).is_absolute()).then_some((exe, Some(path)))
}
pub fn saved_config() -> Result<Option<PathBuf>, Problem> {
    let Some(value) = registration()? else {
        return Ok(None);
    };
    let (_, config) = target(&value)
        .ok_or_else(|| error(3, "Invalid startup registration. Run startup enable."))?;
    Ok(config.map(PathBuf::from))
}
pub fn run(
    action: Startup,
    path: impl FnOnce() -> Result<PathBuf, Problem>,
    explicit: bool,
) -> Result<Report, Problem> {
    let exe = launcher()?;
    match action {
        Startup::Enable => {
            let path = std::path::absolute(path()?)
                .map_err(|_| error(3, "Cannot resolve configuration path"))?;
            let cfg = config::validated(&path)?;
            let mqtt = cfg
                .mqtt
                .as_ref()
                .ok_or_else(|| error(3, "Missing MQTT settings"))?;
            password::warn_transport(mqtt);
            if mqtt.username.is_some()
                && !password::stored(&crate::runtime::open(false, false)?.dir, &mqtt.device_id)?
            {
                return Err(error(
                    3,
                    "No MQTT password stored. Run display2mqtt config set-password.",
                ));
            }
            if !cfg!(feature = "sim") && !exe.is_file() {
                return Err(error(
                    1,
                    "Keep display2mqtt-launcher.exe beside display2mqtt.exe",
                ));
            }
            let value = command(&exe, explicit.then_some(path.as_path()))?;
            registry::write(Some(&value)).map_err(|_| error(1, "Cannot register startup"))?;
            return Ok(Report::new(
                "Registered for next sign-in. To start now, run display2mqtt-launcher.exe. After changes, run display2mqtt daemon restart.",
                json!({"registered":true}),
            ));
        }
        Startup::Disable => {
            registry::write(None).map_err(|_| error(1, "Cannot remove startup registration"))?
        }
        Startup::Status => (),
    }
    let value = registration()?;
    let registered = value.is_some();
    let parsed = value.as_deref().and_then(target);
    let config = match parsed {
        Some((_, p)) => Some(match p {
            Some(saved) => PathBuf::from(saved),
            None => crate::default_path()?,
        }),
        _ => None,
    };
    let moved = match parsed {
        Some((path, _)) => match registry::same_file(Path::new(path), &exe) {
            Ok(same) => !same,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
            Err(_) => {
                return Err(error(
                    1,
                    "Cannot compare the registered launcher with this installation.",
                ));
            }
        },
        _ => registered,
    };
    let dir = crate::runtime::open(false, false)?.dir;
    let running = files::running(&dir)?;
    let mut r = Report::new(
        format!("Registered: {registered}"),
        json!({"registered":registered,"moved":moved,"running":running}),
    );
    r.data["config_path"] = json!(config);
    if let Some(path) = config {
        r.line(format!("Configuration: {}", path.display()));
    }
    r.line(format!("Moved: {moved}"));
    r.line(format!("Running: {running}"));
    let (reason, time) = files::last_failure(&dir).unzip();
    r.data["last_failure_utc"] = json!(time);
    r.data["last_failure"] = json!(reason);
    if let (Some(reason), Some(time)) = (reason, time) {
        r.line(format!("Last failure ({time}): {reason}"))
    }
    if moved {
        r.line("Launcher moved or missing. Keep both executables together and run startup enable again.")
    }
    if registered {
        r.line("Windows can disable this entry in Settings > Apps > Startup. Display2MQTT cannot see that switch.")
    }
    if running {
        r.line("To stop the running daemon, run display2mqtt daemon stop.")
    }
    Ok(r)
}

#[test]
fn quoted_paths() {
    let value = command(
        Path::new("C:/a b/工具.exe"),
        Some(Path::new("C:/settings 1")),
    )
    .ok()
    .unwrap();
    assert_eq!(value, r#""C:/a b/工具.exe" --config "C:/settings 1""#);
    #[cfg(windows)]
    assert_eq!(
        target(&value),
        Some(("C:/a b/工具.exe", Some("C:/settings 1")))
    );
    assert!(command(Path::new(&"🚀".repeat(130)), None).is_err());
    assert!(command(Path::new("bad\"path"), None).is_err());
}

/// Only a recognised portable move or removal may change this user's Run value.
pub(crate) fn replace_registration(
    expected: Option<&str>,
    new: Option<&str>,
) -> Result<(), Problem> {
    if registration()?.as_deref() != expected {
        return Err(error(
            1,
            "Sign-in changed. Check Startup apps and try again.",
        ));
    }
    registry::write(new).map_err(|_| error(1, "Cannot change sign-in registration."))
}
