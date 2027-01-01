use crate::adapter::*;
use serde_json::Value;
use std::path::{Path, PathBuf};

// Keep the complete CLI response, including omitted defaults and exact timing.
// Never derive Debug or pass the private document wholesale to Slint.
#[derive(Clone, Default)]
pub enum Settings {
    #[default]
    Unavailable,
    Missing,
    Loaded(std::sync::Arc<Value>),
    Invalid,
}
#[derive(Clone, Default)]
pub struct Snapshot {
    pub running: Option<bool>,
    pub connected: bool,
    pub runtime_revision: Option<String>,
    pub config_revision: Option<String>,
    pub started: bool,
    pub registered: Option<bool>,
    pub path: Option<PathBuf>,
    pub details: Vec<String>,
    pub profiles: Vec<String>,
    pub current: Option<String>,
    pub settings: Settings,
    pub mqtt: bool,
    pub displays: Vec<Value>,
    pub warning: &'static str,
    pub verified: bool,
}
fn absolute(v: &Value) -> Option<PathBuf> {
    v.as_str().map(PathBuf::from).filter(|p| p.is_absolute())
}
pub fn technology(d: &Value) -> &'static str {
    match d["technology"].as_str() {
        Some("displayport") => "DisplayPort",
        Some("hdmi") => "HDMI",
        Some("dvi") => "DVI",
        Some("vga") => "VGA",
        Some("internal") => crate::text::INTERNAL,
        _ => crate::text::DISPLAY,
    }
}
pub fn hz(n: u64, d: u64) -> String {
    if d == 0 {
        return crate::text::RATE_UNKNOWN.into();
    }
    format!(
        "{} Hz",
        format!("{:.3}", n as f64 / d as f64)
            .trim_end_matches('0')
            .trim_end_matches('.')
    )
}
fn detail(settings: &Value, name: &str) -> String {
    let on = settings["profiles"][name]["on"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let displays = &settings["displays"];
    match on {
        [] => crate::text::SAVED_LAYOUT.into(),
        [one] => {
            let tech = technology(&displays[one["display"].as_str().unwrap_or_default()]);
            let refresh = one["refresh"].as_str().unwrap_or_default();
            let (n, d) = refresh.split_once('/').unwrap_or((refresh, "1"));
            match (n.parse(), d.parse()) {
                (Ok(n), Ok(d)) => format!("{tech}, {}", hz(n, d)),
                _ => tech.into(),
            }
        }
        _ if displays.as_object().is_some_and(|all| {
            all.len() == on.len()
                && all
                    .keys()
                    .all(|alias| on.iter().any(|o| o["display"] == alias.as_str()))
        }) =>
        {
            crate::text::ALL_DISPLAYS_ON.into()
        }
        _ => crate::text::active_count(on.len()),
    }
}
pub fn missing_password(doc: &Value) -> bool {
    doc["password_stored"] == false
        && doc["effective_mqtt"]["username"]
            .as_str()
            .is_some_and(|user| !user.is_empty())
}

pub fn shown<'a>(doc: &'a Value, key: &'a str) -> &'a str {
    doc["settings"]["profiles"][key]["display_name"]
        .as_str()
        .unwrap_or(key)
}
impl Snapshot {
    pub fn label<'a>(&'a self, key: &'a str) -> &'a str {
        match &self.settings {
            Settings::Loaded(doc) => shown(doc, key),
            _ => key,
        }
    }
    pub fn needs_restart(&self) -> bool {
        let Settings::Loaded(doc) = &self.settings else {
            return false;
        };
        self.started
            && self.config_revision.as_deref() != doc["revision"].as_str()
            && self
                .runtime_revision
                .as_deref()
                .is_none_or(|r| Some(r) != doc["runtime_revision"].as_str())
    }
    fn check_connection(&mut self) {
        self.connected &= matches!(self.settings, Settings::Loaded(_)) && !self.needs_restart();
    }
    fn daemon(&mut self, v: &Value) -> Response<()> {
        let running = v["running"].as_bool().ok_or(INVALID)?;
        let started = v["started"].as_bool();
        let connected = v["connected"].as_bool().ok_or(INVALID)?;
        if connected && (!running || started != Some(true)) {
            return Err(INVALID);
        }
        self.running = Some(running);
        self.connected = connected;
        self.runtime_revision = v["runtime_revision"].as_str().map(String::from);
        self.config_revision = v["config_revision"].as_str().map(String::from);
        self.started = started == Some(true);
        if running {
            self.path = absolute(&v["config_path"]);
            if self.path.is_none() {
                self.warning = crate::text::WAITING_STATUS;
            }
            if let Some(e) = v["last_error"].as_str() {
                self.warning = match e {
                    "login_refused" => crate::text::LOGIN_REFUSED,
                    "tls_failed" => crate::text::TLS_FAILED,
                    _ => crate::text::DAEMON_PROBLEM,
                };
            }
        }
        Ok(())
    }
    fn settings(&mut self, v: &Value) -> Response<()> {
        let settings = v.get("settings").ok_or(INVALID)?;
        let names = v["profile_order"].as_array().ok_or(INVALID)?;
        let order = v["display_order"].as_array().ok_or(INVALID)?;
        let stored = v.get("password_stored").ok_or(INVALID)?;
        let effective = v.get("effective_mqtt").ok_or(INVALID)?;
        let revision = v.get("revision").ok_or(INVALID)?;
        let document = if settings.is_null() {
            if !revision.is_null()
                || !names.is_empty()
                || !order.is_empty()
                || !stored.is_null()
                || !effective.is_null()
            {
                return Err(INVALID);
            }
            Settings::Missing
        } else {
            if !settings.is_object()
                || revision.as_str().is_none_or(str::is_empty)
                || !(stored.is_null() || stored.is_boolean())
                || !(effective.is_null() || effective.is_object())
                || settings["mqtt"].is_object() != effective.is_object()
            {
                return Err(INVALID);
            }
            for (key, list) in [("profiles", names), ("displays", order)] {
                let mut seen = std::collections::HashSet::new();
                let entries = settings.get(key);
                if entries.is_some_and(|v| !v.is_object())
                    || entries.and_then(Value::as_object).map_or(0, |m| m.len()) != list.len()
                    || list.iter().any(|n| {
                        n.as_str()
                            .is_none_or(|n| !seen.insert(n) || !settings[key][n].is_object())
                    })
                {
                    return Err(INVALID);
                }
            }
            Settings::Loaded(std::sync::Arc::new(v.clone()))
        };
        self.profiles = names
            .iter()
            .map(|name| {
                name.as_str()
                    .filter(|n| !n.is_empty() && n.len() <= 64 && !n.contains(char::is_control))
                    .map(String::from)
                    .ok_or(INVALID)
            })
            .collect::<Response<_>>()?;
        self.settings = document;
        self.mqtt = effective.is_object();
        self.details = self
            .profiles
            .iter()
            .map(|name| detail(settings, name))
            .collect();
        Ok(())
    }
}
pub fn read(
    exe: Response<PathBuf>,
    dir: Option<&Path>,
    previous: Option<&Snapshot>,
    full: bool,
) -> Snapshot {
    let mut s = Snapshot::default();
    let result = exe.and_then(|exe| refresh(&exe, dir, previous, full, &mut s));
    if let Err(e) = result {
        s.warning = e
    }
    s
}
fn refresh(
    exe: &Path,
    dir: Option<&Path>,
    previous: Option<&Snapshot>,
    full: bool,
    s: &mut Snapshot,
) -> Response<()> {
    version(exe)?;
    s.verified = true;
    let get = |p: Option<&Path>, args: &[&str]| {
        run(command(exe, p, args), 4194304, 10, Deadline::ReadOnly)
    };
    reconcile(dir, previous, full, s, get)
}
fn reconcile(
    dir: Option<&Path>,
    previous: Option<&Snapshot>,
    full: bool,
    s: &mut Snapshot,
    get: impl Fn(Option<&Path>, &[&str]) -> Response<Value>,
) -> Response<()> {
    let daemon = get(None, &["daemon", "status"]);
    if daemon
        .as_ref()
        .ok()
        .and_then(|v| s.daemon(v).ok())
        .is_none()
    {
        s.warning = crate::text::STATUS_FAILED;
    }
    if !full
        && s.running == Some(true)
        && s.started
        && let Some(old) = previous
        && old.verified
        && old.running == s.running
        && old.config_revision == s.config_revision
        && old.runtime_revision == s.runtime_revision
        && old.path == s.path
        && old.warning == s.warning
    {
        let (connected, started) = (s.connected, s.started);
        *s = old.clone();
        s.connected = connected;
        s.check_connection();
        s.started = started;
        if let Ok(d) = daemon {
            s.current = d["profile"].as_str().map(String::from);
        }
        return Ok(());
    }
    if let Ok(start) = get(None, &["startup", "status"]) {
        s.registered = start["registered"].as_bool();
        let registered = absolute(&start["config_path"]);
        if s.running == Some(false) {
            s.path = dir.and_then(hint).or(registered.clone());
        }
        if start["moved"] == true {
            s.warning = crate::text::LAUNCHER_MOVED
        } else if registered.is_some() && registered != s.path {
            s.warning = crate::text::PATH_CONFLICT
        } else if start["last_failure"].is_string() {
            s.warning = crate::text::LAST_START_FAILED
        }
    } else {
        s.warning = crate::text::STARTUP_FAILED;
    }
    if s.running == Some(false) && s.path.is_none() {
        s.path = dir.and_then(hint).or_else(|| {
            get(None, &["config", "path"])
                .ok()
                .and_then(|v| absolute(&v["path"]))
        });
    }
    if let Some(path) = s.path.as_deref() {
        let cfg = get(Some(path), &["config", "read"]);
        if cfg.is_ok()
            && path.is_file()
            && let Some(dir) = dir
            && hint(dir).as_deref() != Some(path)
            && save_hint(dir, path).is_err()
        {
            s.warning = crate::text::HINT_FAILED;
        }
        if cfg.as_ref().err() == Some(&crate::text::INVALID_SETTINGS) {
            s.settings = Settings::Invalid;
        }
        if let Err(e) = cfg.and_then(|v| s.settings(&v)) {
            s.warning = e
        }
    }
    s.check_connection();
    let status = match get(s.path.as_deref(), &["status"]) {
        Err(_) if !s.warning.is_empty() => return Ok(()),
        result => result?,
    };
    s.current = status["profile"].as_str().map(String::from);
    s.displays = status["displays"].as_array().ok_or(INVALID)?.clone();
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stopped_reconciliation_reads_current_layout() {
        let old = Snapshot {
            running: Some(false),
            verified: true,
            current: Some("Old".into()),
            ..Default::default()
        };
        let mut s = Snapshot::default();
        reconcile(None, Some(&old), false, &mut s, |_, args| {
            Ok(match args {
                ["daemon", "status"] => serde_json::json!({"running":false,"connected":false}),
                ["status"] => serde_json::json!({"profile":"New","displays":[]}),
                _ => Value::Null,
            })
        })
        .unwrap();
        assert_eq!(s.current.as_deref(), Some("New"));
    }
    #[test]
    fn daemon_wins_and_unknown_is_not_stopped() {
        let default = std::env::current_dir().unwrap();
        let active = default.join("running.toml");
        let mut s = Snapshot::default();
        let daemon = serde_json::json!({"running":true,"connected":true,"started":true,"config_path":active,"last_error":null});
        s.daemon(&daemon).unwrap();
        assert_eq!(s.path, Some(active));
        assert_eq!(s.running, Some(true));
        assert!(s.connected);
        assert!(Snapshot::default().daemon(&Value::Null).is_err());
        assert_eq!(Snapshot::default().running, None);
    }
    #[test]
    fn settings_and_layout_use_cli_shapes() {
        let data: Value =
            serde_json::from_str(include_str!("../../app/tests/fixtures/settings.json")).unwrap();
        let mut s = Snapshot::default();
        s.settings(&data["read"]).unwrap();
        assert_eq!(s.details, ["HDMI, 59.94 Hz", "DisplayPort, 60 Hz"]);
        assert_eq!(
            s.profiles[0],
            data["read"]["profile_order"][0].as_str().unwrap()
        );
        s.settings(&data["missing"]).unwrap();
        assert!(s.profiles.is_empty() && matches!(s.settings, Settings::Missing));
        assert!(s.settings(&data["invalid"]).is_err());
        assert!(
            s.settings(&serde_json::json!({"settings":null,"profile_order":["Bad"]}))
                .is_err()
        );
    }
}

#[test]
fn missing_is_not_invalid() {
    let mut snapshot = Snapshot::default();
    assert!(
        snapshot
            .settings(&serde_json::json!({"settings":null,"profile_order":[]}))
            .is_err()
    );
}
#[test]
fn legacy_settings_open_without_rewrite() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../app/tests/fixtures/settings.json")).unwrap();
    let mut snapshot = Snapshot::default();
    snapshot.settings(&fixture["read"]).unwrap();
    assert!(matches!(&snapshot.settings, Settings::Loaded(v) if **v == fixture["read"]));
    let mut changed = fixture["read"].clone();
    changed["revision"] = "comment edit".into();
    let mut other = Snapshot::default();
    other.settings(&changed).unwrap();
    changed["revision"] = Value::Null;
    assert!(other.settings(&changed).is_err());
}

#[test]
fn rejected_profile_never_installs_a_document() {
    let mut snapshot = Snapshot::default();
    let mut fixture: Value =
        serde_json::from_str(include_str!("../../app/tests/fixtures/settings.json")).unwrap();
    let doc = &mut fixture["read"];
    doc["profile_order"] = serde_json::json!([""]);
    doc["settings"]["profiles"] = serde_json::json!({"":{}});
    assert!(snapshot.settings(doc).is_err());
    assert!(matches!(snapshot.settings, Settings::Unavailable));
}

#[test]
fn connection_requires_loaded_revision() {
    for revision in [
        Value::Null,
        serde_json::json!("old"),
        serde_json::json!("opaque"),
    ] {
        let mut s = Snapshot::default();
        reconcile(None,None,true,&mut s,|_,args| Ok(match args {
            ["daemon","status"]=>serde_json::json!({"config_path":std::env::current_dir().unwrap(),"config_revision":revision,"running":true,"connected":true,"started":true}),
            ["config","read"]=>serde_json::from_str::<Value>(include_str!("../../app/tests/fixtures/settings.json")).unwrap()["read"].clone(),
            ["status"]=>serde_json::json!({"displays":[]}),
            _=>Value::Null,
        })).unwrap();
        assert_eq!(s.connected, revision == "opaque");
        assert_eq!(s.needs_restart(), revision != "opaque");
    }
}

#[test]
fn readable_change_needs_no_restart() {
    let mut s = Snapshot::default();
    let mut doc =
        serde_json::from_str::<Value>(include_str!("../../app/tests/fixtures/settings.json"))
            .unwrap()["read"]
            .clone();
    doc["runtime_revision"] = serde_json::json!("same");
    for token in ["same", "different"] {
        reconcile(None, None, true, &mut s, |_, args| {
            Ok(match args {
                ["daemon", "status"] => serde_json::json!({
                    "config_path":std::env::current_dir().unwrap(),"config_revision":"old",
                    "runtime_revision":token,"running":true,"connected":true,"started":true
                }),
                ["config", "read"] => doc.clone(),
                ["status"] => serde_json::json!({"displays":[]}),
                _ => Value::Null,
            })
        })
        .unwrap();
        assert_eq!(s.needs_restart(), token != "same");
        assert_eq!(s.connected, token == "same");
    }
}
