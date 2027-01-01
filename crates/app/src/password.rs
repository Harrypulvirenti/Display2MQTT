//! Only validated MQTT device IDs reach the store. Keep secrets out of reports.
use crate::output::{Problem, Report, error};
use display2mqtt_core::MqttSettings;
use serde_json::json;
use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

// CRED_MAX_CREDENTIAL_BLOB_SIZE in bytes, plus room for CRLF during input.
pub const MAX: usize = 2560;

pub fn valid(bytes: &[u8]) -> io::Result<&str> {
    if bytes.is_empty() || bytes.len() > MAX || bytes.iter().any(|b| matches!(b, 0 | b'\r' | b'\n'))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    std::str::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidData.into())
}

pub fn stored(dir: &Path, id: &str) -> Result<bool, Problem> {
    let mut buffer = Zeroizing::new(vec![0; MAX + 1]);
    let Some(n) =
        store::read(dir, id, &mut buffer).map_err(|_| error(1, "Cannot read MQTT password"))?
    else {
        return Ok(false);
    };
    valid(&buffer[..n]).map_err(|_| {
        error(
            3,
            "Invalid stored MQTT password. Run display2mqtt config set-password.",
        )
    })?;
    Ok(true)
}

pub fn load(dir: &Path, id: &str) -> io::Result<Option<String>> {
    let mut buffer = Zeroizing::new(vec![0; MAX + 1]);
    let Some(n) = store::read(dir, id, &mut buffer)? else {
        return Ok(None);
    };
    // The MQTT client takes ownership of this String.
    Ok(Some(valid(&buffer[..n])?.to_owned()))
}

// Match the MQTT client's local exceptions without resolving names or reading credentials.
pub fn warn_transport(mqtt: &MqttSettings) {
    if mqtt.username.is_some()
        && !mqtt.tls
        && !mqtt.host.eq_ignore_ascii_case("localhost")
        && !mqtt
            .host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
    {
        crate::output::diagnostic(
            "Warning: This configuration sends the MQTT password without TLS. Enable TLS to protect it.",
        );
    }
}

pub const BUSY: &str =
    "Another program is changing a saved password. Wait a few seconds and try again.";

// Credentials are shared across settings paths. Take this lock only after
// any input and settings reservation. Closing the handle releases it.
fn lock() -> Result<(PathBuf, File), Problem> {
    let dir = crate::runtime::open(true, false)?.dir;
    let unavailable = || {
        error(
            1,
            "Cannot lock the password store. Check the data folder permissions.",
        )
    };
    let file = crate::daemon::files::lock_file(&dir, "password.lock").map_err(|_| unavailable())?;
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok((dir, file)),
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < Duration::from_secs(3) => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(std::fs::TryLockError::WouldBlock) => return Err(error(9, BUSY)),
            Err(std::fs::TryLockError::Error(_)) => return Err(unavailable()),
        }
    }
}

pub fn set(mqtt: &MqttSettings, path: &Path, token: &str) -> Result<Report, Problem> {
    let id = &mqtt.device_id;
    if mqtt.username.as_deref().is_none_or(str::is_empty) {
        return Err(error(3, "Set mqtt.username first"));
    }

    warn_transport(mqtt);
    let mut bytes = Zeroizing::new(vec![0; MAX + 2]);
    let invalid = || {
        error(
            3,
            "Enter one nonempty line of UTF-8 text, at most 2560 bytes",
        )
    };
    let n = input(&mut bytes).map_err(|e| match e.kind() {
        io::ErrorKind::Interrupted => error(1, "Password entry cancelled"),
        io::ErrorKind::InvalidData => invalid(),
        _ => error(1, "Cannot read MQTT password"),
    })?;
    let line = bytes[..n]
        .strip_suffix(b"\n")
        .map_or(&bytes[..n], |s| s.strip_suffix(b"\r").unwrap_or(s));
    let value = valid(line).map_err(|_| invalid())?;
    // The pipe or console can remain open while the settings change.
    let write = || {
        let (dir, _lock) = lock()?;
        store::write(&dir, id, value.as_bytes())
            .map_err(|_| error(1, "Cannot store MQTT password"))?;
        Ok(changed(id, true))
    };
    crate::config::settings::with_revision(path, token, write)
}

pub fn clear(id: &str) -> Result<Report, Problem> {
    if !(1..=64).contains(&id.len())
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
    {
        return Err(error(3, "Invalid MQTT device id"));
    }
    let (dir, _lock) = lock()?;
    store::clear(&dir, id).map_err(|_| error(1, "Cannot clear MQTT password"))?;
    Ok(changed(id, false))
}

fn changed(id: &str, set: bool) -> Report {
    let action = if set { "stored" } else { "cleared" };
    Report::new(
        format!("MQTT password {action} for {id}. Restart the daemon if it is running."),
        json!({"device_id":id,"password_stored":set,"restart_required":true}),
    )
}

#[cfg(windows)]
fn input(bytes: &mut [u8]) -> io::Result<usize> {
    display2mqtt_windows::credentials::input(bytes, || crate::output::diagnostic("MQTT password:"))
}

#[cfg(not(windows))]
fn input(bytes: &mut [u8]) -> io::Result<usize> {
    use std::io::{IsTerminal, Read};
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    #[cfg(unix)]
    let mut stdin = {
        use std::os::fd::AsFd;
        std::fs::File::from(stdin.as_fd().try_clone_to_owned()?)
    };
    #[cfg(not(unix))]
    let mut stdin = stdin.lock();
    for i in 0..bytes.len() {
        if stdin.read(&mut bytes[i..=i])? == 0 {
            return Ok(i);
        }
        if bytes[i] == b'\n' {
            return Ok(i + 1);
        }
    }
    Ok(bytes.len())
}

#[cfg(feature = "sim")]
mod store {
    use super::*;
    use std::{
        fs,
        io::{Read, Write},
        path::PathBuf,
    };
    // Plaintext fixtures only. Never use a real password with the simulator.
    fn path(dir: &Path, id: &str) -> io::Result<PathBuf> {
        let path = dir.join(format!("test-password-{id}"));
        crate::daemon::files::direct(&path)?;
        Ok(path)
    }
    pub fn read(dir: &Path, id: &str, buf: &mut [u8]) -> io::Result<Option<usize>> {
        if std::env::var("DISPLAY2MQTT_SIM_FAULT").as_deref() == Ok("fail-password-read") {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut file = match fs::File::open(path(dir, id)?) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut n = 0;
        while n < buf.len() {
            let count = file.read(&mut buf[n..])?;
            if count == 0 {
                break;
            }
            n += count;
        }
        Ok(Some(n))
    }
    pub fn write(dir: &Path, id: &str, bytes: &[u8]) -> io::Result<()> {
        if std::env::var("DISPLAY2MQTT_SIM_FAULT").as_deref() == Ok("fail-restore") && id == "pc" {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let path = path(dir, id)?;
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = crate::daemon::files::private()
            .create_new(true)
            .open(&tmp)?;
        let result = file.write_all(bytes).and_then(|_| file.sync_all());
        drop(file);
        result
            .and_then(|_| fs::rename(&tmp, path))
            .inspect_err(|_| {
                let _ = fs::remove_file(tmp);
            })
    }
    pub fn clear(dir: &Path, id: &str) -> io::Result<()> {
        if std::env::var("DISPLAY2MQTT_SIM_FAULT").as_deref() == Ok("fail-second-clear")
            && id == "next"
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        match fs::remove_file(path(dir, id)?) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

#[cfg(not(feature = "sim"))]
mod store {
    use super::*;
    #[cfg(windows)]
    use display2mqtt_windows::credentials;
    pub fn read(_: &Path, _id: &str, _buf: &mut [u8]) -> io::Result<Option<usize>> {
        #[cfg(windows)]
        return credentials::read(_id, _buf);
        #[cfg(not(windows))]
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn write(_: &Path, _id: &str, _bytes: &[u8]) -> io::Result<()> {
        #[cfg(windows)]
        return credentials::write(_id, _bytes);
        #[cfg(not(windows))]
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn clear(_: &Path, _id: &str) -> io::Result<()> {
        #[cfg(windows)]
        return credentials::clear(_id);
        #[cfg(not(windows))]
        Err(io::ErrorKind::Unsupported.into())
    }
}

pub const CLEAR_FAILED: &str = "Settings unchanged. Cannot read or clear the saved password.";
pub const RESTORE_FAILED: &str =
    "Settings unchanged. Could not restore a saved password. Enter it again.";

// An unusable entry still needs clearing, but has no bytes to restore.
type Backup = Option<Zeroizing<Vec<u8>>>;
#[derive(Default)]
pub struct Cleared<'a> {
    dir: PathBuf,
    _lock: Option<File>,
    entries: Vec<(&'a str, Backup)>,
}

impl std::fmt::Debug for Cleared<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cleared([redacted])")
    }
}

#[test]
fn cleared_debug_omits_password_bytes() {
    let saved = Cleared {
        _lock: None,
        dir: Default::default(),
        entries: vec![("pc", Some(Zeroizing::new(b"synthetic-marker".to_vec())))],
    };
    assert!(format!("{saved:?}") == "Cleared([redacted])");
}

impl<'a> Cleared<'a> {
    pub fn removed(&self) -> bool {
        !self.entries.is_empty()
    }

    pub fn reserve(
        ids: &[&'a str],
        recheck: impl FnOnce() -> Result<(), Problem>,
    ) -> Result<Self, Problem> {
        if ids.is_empty() {
            return Ok(Self::default());
        }
        let (dir, guard) = lock()?;
        // A stale request must not even read the winning writer's password.
        recheck()?;
        let mut entries = Vec::new();
        for &id in ids {
            let mut bytes = Zeroizing::new(vec![0; MAX + 1]);
            let backup = match store::read(&dir, id, &mut bytes) {
                Ok(None) => continue,
                Ok(Some(n @ 1..=MAX)) => {
                    bytes.truncate(n);
                    Some(bytes)
                }
                Ok(Some(_)) => None,
                // The Windows wrapper reports invalid blob sizes itself.
                // Preserve genuine OS errors even if their kind is InvalidData.
                Err(e) if e.kind() == io::ErrorKind::InvalidData && e.raw_os_error().is_none() => {
                    None
                }
                Err(_) => return Err(error(3, CLEAR_FAILED)),
            };
            entries.push((id, backup));
        }
        Ok(Self {
            dir,
            _lock: Some(guard),
            entries,
        })
    }

    pub fn clear(&mut self) -> Result<(), Problem> {
        for (index, (id, _)) in self.entries.iter().enumerate() {
            if store::clear(&self.dir, id).is_err() {
                self.entries.truncate(index);
                self.restore()?;
                return Err(error(3, CLEAR_FAILED));
            }
        }
        Ok(())
    }

    pub fn restore(&self) -> Result<(), Problem> {
        let mut failed = false;
        for (id, backup) in &self.entries {
            let Some(bytes) = backup else { continue };
            // An external credential editor does not take our lock.
            let mut current = Zeroizing::new(vec![0; MAX + 1]);
            failed |= !matches!(store::read(&self.dir, id, &mut current), Ok(None))
                || store::write(&self.dir, id, bytes).is_err();
        }
        if failed {
            Err(error(3, RESTORE_FAILED))
        } else {
            Ok(())
        }
    }
}
