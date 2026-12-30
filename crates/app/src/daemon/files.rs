//! Runtime::open has already verified the private Windows state directory.
//! Check the additional file names separately so a broken log or discovery
//! cache can never make a display transition fail.
use crate::{
    config::redirected,
    output::{Problem, diagnostic, error},
    runtime::STATE_ADVICE,
};

use display2mqtt_core::MqttSettings;
use display2mqtt_mqtt::{ComponentList, Topics};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(crate) fn direct(path: &Path) -> io::Result<()> {
    for p in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        match p.symlink_metadata() {
            Ok(m) if redirected(&m) || (p == path && !m.is_file()) => {
                return Err(io::Error::other("invalid daemon file"));
            }
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
pub(crate) fn private() -> OpenOptions {
    let mut opts = File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.write(true);
    opts
}
pub(super) fn clear_status(path: &Path) -> io::Result<()> {
    direct(path)?;
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}
pub(super) fn singleton(dir: &Path, pause: impl FnMut(Duration) -> bool) -> Result<File, Problem> {
    let file = super::retry::attempt(|| lock_file(dir, "daemon.lock"), pause)
        .map_err(|_| error(1, STATE_ADVICE))?;
    for attempt in 0..=25 {
        match file.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) if attempt < 25 => {
                if attempt == 0 {
                    event("Waiting for daemon lock", None);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(fs::TryLockError::WouldBlock) => {
                return Err(error(
                    9,
                    "Display2MQTT daemon is already running in this state folder.",
                ));
            }
            Err(fs::TryLockError::Error(_)) => return Err(error(1, STATE_ADVICE)),
        }
    }
    Ok(file)
}

const LIMIT: u64 = 64 * 1024;
// Leave room for a few diagnostics when the rotation lock is unavailable.
const READ_LIMIT: u64 = LIMIT + 4096;
static LOG: OnceLock<PathBuf> = OnceLock::new();
pub(super) fn install(dir: &Path) {
    let _ = LOG.set(dir.join("daemon.log"));
    if log::set_logger(&Warnings).is_ok() {
        log::set_max_level(log::LevelFilter::Warn)
    }
}
// Never forward a library's formatted arguments, even in verbose mode.
struct Warnings;
impl log::Log for Warnings {
    fn enabled(&self, m: &log::Metadata<'_>) -> bool {
        matches!(
            m.target(),
            "display2mqtt_mqtt::client"
                | "display2mqtt_mqtt::agent"
                | "display2mqtt_mqtt::login"
                | "display2mqtt_mqtt::discovery"
        ) && m.level() == log::Level::Warn
    }
    fn log(&self, r: &log::Record<'_>) {
        if !self.enabled(r.metadata()) {
            return;
        }
        if r.target() == "display2mqtt_mqtt::discovery" {
            event(
                "discovery update too large, skipped removed components",
                None,
            )
        } else if r.target() == "display2mqtt_mqtt::login" {
            event("MQTT login refused, check user name and password", None)
        } else if r.args().as_str()
            == Some("MQTT password sent over an unencrypted non-local connection")
        {
            diagnostic("Warning: MQTT password sent over an unencrypted non-local connection");
            event("unencrypted connection", None)
        } else {
            event("MQTT connection failed", None)
        }
    }
    fn flush(&self) {}
}
pub(super) fn event(name: &'static str, elapsed: Option<std::time::Duration>) {
    let Some(path) = LOG.get() else {
        return;
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let line = match elapsed {
        Some(d) => format!("{now} {name} {}ms\n", d.as_millis()),
        None => format!("{now} {name}\n"),
    };
    let _ = append(path, line.as_bytes());
}
// Use a stable file because rotation replaces the log itself. Each writer
// opens its own handle. A stuck writer costs at most ten short retry sleeps.
fn log_lock(path: &Path) -> io::Result<File> {
    let lock = path.with_extension("log.lock");
    direct(&lock)?;
    let file = private().create(true).truncate(false).open(lock)?;
    lock_briefly(&file)?;
    Ok(file)
}

fn lock_briefly(file: &File) -> io::Result<()> {
    for _ in 0..10 {
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(fs::TryLockError::WouldBlock) => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e.into()),
        }
    }
    file.try_lock()?;
    Ok(())
}

fn append(path: &Path, line: &[u8]) -> io::Result<()> {
    let rotation = log_lock(path).ok();
    direct(path)?;
    let mut f = private()
        .read(rotation.is_none())
        .append(true)
        .create(true)
        .open(path)?;
    if rotation.is_none() {
        // The log handle can serialize fallback writers on this file, but
        // cannot protect a rename. Windows needs more than append access
        // for a file lock. Avoid splitting a record across multiple writes.
        lock_briefly(&f)?;
        if f.metadata()?.len().saturating_add(line.len() as u64) > READ_LIMIT {
            return Ok(());
        }
        return match f.write(line)? {
            n if n == line.len() => Ok(()),
            _ => Err(io::Error::other("Incomplete daemon log entry")),
        };
    }
    if f.metadata()?.len().saturating_add(line.len() as u64) > LIMIT {
        drop(f);
        let backup = path.with_extension("log.1");
        direct(&backup)?;
        fs::rename(path, backup)?;
        f = private().create_new(true).open(path)?;
    }
    f.write_all(line)
}

pub(super) const MANUAL: &str = "Verify the old broker and clear its obsolete retained discovery topic by hand. In Home Assistant open Settings > Devices & services > Devices, select the old device and choose Delete from Device info.";

pub(super) struct Entities {
    path: PathBuf,
    record: Value,
    pub pending: Vec<String>,
    enabled: bool,
    intent: Option<Value>,
    dirty: bool,
    warned: bool,
}
impl Entities {
    pub fn open(path: PathBuf, m: &MqttSettings, topics: &Topics) -> (Self, ComponentList) {
        let mut cache = Self {
            path,
            record: json!({"schema_version":1,"topic":topics.discovery,"host":m.host,"port":m.port}),
            pending: Vec::new(),
            enabled: m.discovery.enabled,
            intent: m.discovery.enabled.then(|| {
                json!({"schema_version":1,"host":m.host,"port":m.port,
                "intent":topics.discovery,"components":{},"pending":[]})
            }),
            dirty: true,
            warned: false,
        };
        let previous = match cache.load(m, topics) {
            Ok(list) => list,
            Err(e) => {
                if e.kind() != io::ErrorKind::NotFound {
                    event("entities unreadable", None);
                    cache.manual();
                }
                ComponentList::new()
            }
        };
        (cache, previous)
    }
    pub(super) fn same_broker(data: &Value, m: &MqttSettings) -> bool {
        data["host"] == m.host && data["port"] == m.port
    }
    pub(super) fn record(path: &Path) -> io::Result<Value> {
        direct(path)?;
        let mut bytes = Vec::new();
        const MAX: u64 = 1024 * 1024;
        File::open(path)?.take(MAX + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let data: Value = serde_json::from_slice(&bytes)?;
        let invalid = || io::Error::from(io::ErrorKind::InvalidData);
        let fields = data.as_object().ok_or_else(invalid)?;
        const FIELDS: &[&str] = &[
            "schema_version",
            "host",
            "port",
            "topic",
            "components",
            "pending",
            "intent",
        ];
        if data["schema_version"] != 1 || fields.keys().any(|k| !FIELDS.contains(&k.as_str())) {
            return Err(invalid());
        }
        let components = data["components"].as_object().ok_or_else(invalid)?;
        // More than 290 displays at seven entities each. A small file can
        // otherwise expand to a much larger platform-only update.
        if components.len() > 2048
            || components.iter().any(|(k, p)| {
                k.is_empty()
                    || k.len() > 80
                    || !k
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                    || !matches!(
                        p.as_str(),
                        Some("binary_sensor" | "sensor" | "button" | "select")
                    )
            })
        {
            return Err(invalid());
        }
        let pending = match data.get("pending") {
            Some(v) => v.as_array().ok_or_else(invalid)?.as_slice(),
            None => &[],
        };
        let topic = data.get("topic");
        let intent = data.get("intent");
        if pending.len() > 8
            || topic.is_none() && (intent.is_none() || !components.is_empty())
            || pending
                .iter()
                .chain(topic)
                .chain(intent)
                .any(|v| !v.as_str().is_some_and(Topics::is_discovery))
        {
            return Err(invalid());
        }
        match (data.get("host"), data.get("port")) {
            (None, None) if pending.is_empty() && intent.is_none() => (),
            (Some(Value::String(host)), Some(port))
                if !host.is_empty() && matches!(port.as_u64(), Some(1..=65535)) => {}
            _ => return Err(invalid()),
        }
        Ok(data)
    }

    fn manual(&mut self) {
        if !self.warned {
            event(MANUAL, None);
            self.warned = true;
        }
    }

    fn load(&mut self, m: &MqttSettings, topics: &Topics) -> io::Result<ComponentList> {
        let mut data = Self::record(&self.path)?;
        let same = self.enabled && data["topic"] == topics.discovery;
        if !Self::same_broker(&data, m) {
            if same && data.get("host").is_none() {
                // A legacy list can update components on the same topic only.
                self.intent = None;
                return Ok(serde_json::from_value(data["components"].take())?);
            }
            self.manual();
            return Ok(ComponentList::new());
        }

        if data.get("pending").is_none() {
            data["pending"] = json!([]);
        }
        let mut named = false;
        let mut overflow = false;
        for topic in data["pending"]
            .as_array()
            .expect("validated list")
            .iter()
            .filter(|t| **t != data["topic"] && **t != data["intent"])
            .chain([&data["topic"], &data["intent"]])
            .filter_map(Value::as_str)
        {
            if self.enabled && topic == topics.discovery {
                named = true;
            } else if topic == topics.birth {
                self.manual();
            } else if !self.pending.iter().any(|t| t == topic) {
                if self.pending.len() == 8 {
                    self.pending.remove(0);
                    overflow = true;
                }
                self.pending.push(topic.to_owned());
            }
        }
        if overflow {
            event(
                "Dropped the oldest discovery topic. Verify and clear its retained message by hand, then open Home Assistant > Settings > Devices & services > Devices and delete the old device.",
                None,
            );
        }
        if !self.enabled {
            self.record = data;
            return Ok(ComponentList::new());
        }
        if named {
            self.intent = None;
        } else {
            // On a second interrupted move preserve both earlier destinations
            // in chronological order before replacing the first intent.
            if data.get("intent").is_some() {
                data.as_object_mut().unwrap().remove("topic");
                data["components"] = json!({});
                data["pending"] = json!(self.pending);
            }
            data["intent"] = json!(topics.discovery);
            self.intent = Some(data);
            return Ok(ComponentList::new());
        }
        if same {
            self.record["components"] = data["components"].clone();
            self.record["pending"] = json!(self.pending);
            self.dirty = self.record != data;
            return Ok(serde_json::from_value(data["components"].take())?);
        }
        Ok(ComponentList::new())
    }

    pub fn prepare(&mut self) {
        if let Some(intent) = &self.intent {
            match write_json(&self.path, intent) {
                Ok(()) => self.intent = None,
                Err(_) => self.manual(),
            }
        }
    }

    pub fn save(&mut self, list: &ComponentList) -> io::Result<()> {
        let components = json!(list);
        if !self.dirty && self.record["components"] == components {
            return Ok(());
        }
        self.record["components"] = components;
        self.persist()
    }
    pub fn removed(&mut self) -> io::Result<()> {
        let topic = self.pending.remove(0);
        if !self.enabled {
            if self.pending.is_empty() {
                direct(&self.path)?;
                return fs::remove_file(&self.path);
            }
            if self.record["topic"] == topic {
                self.record.as_object_mut().unwrap().remove("topic");
                self.record["components"] = json!({});
            }
            if self.record["intent"] == topic {
                self.record.as_object_mut().unwrap().remove("intent");
            }
        }
        self.persist()
    }
    fn persist(&mut self) -> io::Result<()> {
        self.record["pending"] = self
            .pending
            .iter()
            .filter(|t| self.record["topic"] != **t && self.record["intent"] != **t)
            .map(|t| json!(t))
            .collect();
        self.dirty = true;
        write_json(&self.path, &self.record)?;
        // A saved acknowledgment supersedes any failed intent write.
        self.intent = None;
        self.dirty = false;
        Ok(())
    }
}

pub(super) fn write_json(path: &Path, data: &Value) -> io::Result<()> {
    direct(path)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let tmp = path.with_extension(format!("{}.{}.tmp", std::process::id(), now.as_nanos()));
    let mut file = private().create_new(true).open(&tmp)?;
    let result = (|| {
        file.write_all(&serde_json::to_vec(&data)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub(super) fn lock_file(dir: &Path, name: &str) -> io::Result<File> {
    let path = dir.join(name);
    direct(&path)?;
    private().create(true).truncate(false).open(path)
}

// The JSON stays readable on Windows. Only its unique companion is
// exclusively locked. Dropping it invalidates even an undeletable snapshot.
pub(super) struct Publication {
    path: PathBuf,
    _lock: File,
}
impl Drop for Publication {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
impl Publication {
    pub fn publish(dir: &Path, snapshot: &mut Value) -> io::Result<Self> {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        let path = dir.join(format!("daemon-status-{id}.lock"));
        let file = private().create_new(true).open(&path)?;
        let publication = Self { path, _lock: file };
        publication._lock.try_lock()?;
        snapshot["publication"] = json!(id);
        write_json(&dir.join("daemon-status.json"), snapshot)?;
        Ok(publication)
    }
}

#[cfg(any(windows, feature = "sim"))]
pub(crate) fn running(dir: &Path) -> Result<bool, Problem> {
    // The private event also covers sign-in retries before the lock can open.
    #[cfg(all(windows, not(feature = "sim")))]
    if display2mqtt_windows::lifecycle::active()
        .map_err(|_| error(1, "Cannot inspect daemon stop event"))?
    {
        return Ok(true);
    }
    if !dir.try_exists().map_err(|_| error(1, STATE_ADVICE))? {
        return Ok(false);
    }
    locked(dir, "daemon.lock")
}
#[cfg(any(windows, feature = "sim"))]
pub(super) fn locked(dir: &Path, name: &str) -> Result<bool, Problem> {
    let path = dir.join(name);
    direct(&path).map_err(|_| error(1, STATE_ADVICE))?;
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(error(1, STATE_ADVICE)),
    };
    // Concurrent readers must never look like the exclusive owner.
    match file.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(_) => Err(error(1, STATE_ADVICE)),
    }
}

// The log is externally editable. Return only known failure descriptions.
const FAILURES: &[&str] = &[
    display2mqtt_core::TOO_MANY_APPROVED_PROFILES,
    "Cannot load daemon configuration. Run config validate.",
    "Missing MQTT settings",
    "No MQTT password stored. Run display2mqtt config set-password.",
    "Invalid MQTT password encoding",
    "Invalid stored MQTT password. Run display2mqtt config set-password.",
    "Cannot install Ctrl+C handler",
    "Cannot start the Windows notification window or stop event.",
    "Windows notification thread failed.",
    "MQTT shutdown or worker failure",
    "Cannot read startup registration",
    "Invalid startup registration. Run startup enable.",
    "Set --config PATH or APPDATA",
    "Invalid MQTT settings. Run doctor.",
    STATE_ADVICE,
];
pub(crate) fn background_busy() {
    event("background start skipped (exit 9)", None);
}

pub(super) fn failure(problem: &Problem) {
    if problem.0 == 9 {
        return;
    }
    let message = FAILURES
        .iter()
        .copied()
        .find(|s| *s == problem.1)
        .unwrap_or("Invalid MQTT settings. Run doctor.");
    if let Some(path) = LOG.get() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let _ = append(path, format!("{now} failed: {message}\n").as_bytes());
    }
}

#[cfg(any(windows, feature = "sim"))]
pub(crate) fn last_failure(dir: &Path) -> Option<(&'static str, String)> {
    // File order also works when multiple launches happen within one second.
    for name in ["daemon.log", "daemon.log.1"] {
        let path = dir.join(name);
        direct(&path).ok()?;
        let file = match File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        let mut text = String::new();
        file.take(READ_LIMIT + 1).read_to_string(&mut text).ok()?;
        if text.len() as u64 > READ_LIMIT {
            return None;
        }
        for line in text.lines().rev() {
            let Some((stamp, message)) = line.split_once(' ') else {
                continue;
            };
            let Ok(seconds) = stamp.parse::<u64>() else {
                continue;
            };
            if message == "MQTT agent running" {
                return None;
            }
            if let Some(reason) = message.strip_prefix("failed: ")
                && let Some(&known) = FAILURES.iter().find(|s| **s == reason)
                && let Some(time) = utc(seconds)
            {
                return Some((known, time));
            }
        }
    }
    None
}

// Unix seconds, Gregorian calendar. Bound work even for a hand-edited log.
#[cfg(any(windows, feature = "sim"))]
fn utc(seconds: u64) -> Option<String> {
    let mut days = seconds / 86400;
    let (hour, minute, second) = (seconds / 3600 % 24, seconds / 60 % 60, seconds % 60);
    for year in 1970..=9999 {
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let length = if leap { 366 } else { 365 };
        if days >= length {
            days -= length;
            continue;
        }
        let feb = if leap { 29 } else { 28 };
        for (index, length) in [31, feb, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
            .into_iter()
            .enumerate()
        {
            if days < length {
                let month = index + 1;
                let day = days + 1;
                return Some(format!(
                    "{year}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC"
                ));
            }
            days -= length;
        }
    }
    None
}
