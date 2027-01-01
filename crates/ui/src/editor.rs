//! One window-local edit against a single CLI revision. The worker owns it while
//! testing or saving, so polling cannot change a request awaiting confirmation.
//! The secret is never part of the JSON document or the Slint property model.
use crate::{
    adapter::{INVALID, Response},
    status::{Settings, Snapshot},
    text::*,
};
use serde_json::{Value, json};
use zeroize::{Zeroize, Zeroizing};
// UTF-8 bytes, matching crates/app/src/password.rs.
const PASSWORD_LIMIT: usize = 2560;
type Input = Zeroizing<Vec<u8>>;

#[derive(Default, PartialEq, Eq)]
enum Probe {
    #[default]
    Fresh,
    Passed,
    Failed,
}
#[derive(PartialEq, Eq)]
enum Password {
    Keep,
    Replace,
    Remove,
}
#[derive(PartialEq, Eq)]
enum Step {
    Editing,
    Store,
}
pub struct Editor {
    doc: Value,
    pub path: std::path::PathBuf,
    pub mode: &'static str,
    name: String,
    original: String,
    port: String,
    choosing_port: bool,
    secret: Input,
    password: Password,
    probe: Probe,
    probe_error: &'static str,
    pub conflict: bool,
    step: Step,
    permissions_edited: bool,
    confirm: bool,
    pub message: &'static str,
    pub dirty: bool,
    connection_edited: bool,
    restart: bool,
    pub warning: bool,
    pub first: bool,
    pub retry_start: bool,
    pub start_attempted: bool,
}
fn suggestion(name: &str) -> String {
    let id: String = name
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(64)
        .collect();
    if id.is_empty() { "my-pc".into() } else { id }
}
fn line(v: &Value, secret: &[u8]) -> Input {
    let mut b = Zeroizing::new(v.to_string().into_bytes());
    b.reserve_exact(secret.len() + 2);
    b.push(b'\n');
    if !secret.is_empty() {
        b.extend_from_slice(secret);
        b.push(b'\n')
    }
    b
}
impl Editor {
    pub fn new(s: &Snapshot) -> Option<Self> {
        let Settings::Loaded(doc) = &s.settings else {
            return None;
        };
        Self::from_doc(s, (**doc).clone(), "home")
    }
    pub fn initial(s: &Snapshot) -> Option<Self> {
        if !matches!(s.settings, Settings::Missing) {
            return None;
        }
        Self::from_doc(s, json!({"revision":null,"outputs":s.displays}), "init")
    }
    pub fn preview(&mut self, doc: Value, list: Value) -> Response<()> {
        let rows = list["displays"].as_array().ok_or(INVALID)?;
        // Match the active outputs shown to the user regardless of enumeration
        // order. The capture rules below may omit a distinguishing connector.
        let mut shown: Vec<_> = self.doc["outputs"]
            .as_array()
            .ok_or(INVALID)?
            .iter()
            .filter(|r| r["active"] == true)
            .collect();
        for row in rows.iter().filter(|r| r["active"] == true) {
            let index = shown
                .iter()
                .position(|old| {
                    ["technology", "hardware_id", "connector_instance"]
                        .iter()
                        .all(|k| old[*k] == row[*k])
                })
                .ok_or(DISPLAYS_CHANGED)?;
            shown.swap_remove(index);
        }
        if !shown.is_empty() {
            return Err(DISPLAYS_CHANGED);
        }
        self.doc = crate::setup::suggestions(doc, rows)?;
        Ok(())
    }
    fn from_doc(s: &Snapshot, mut doc: Value, mode: &'static str) -> Option<Self> {
        if !s.mqtt && mode == "home" {
            let device = suggestion(&std::env::var("COMPUTERNAME").unwrap_or_default());
            doc["settings"]["mqtt"] =
                json!({"host":"homeassistant.local","device_id":device,"tls":true});
        }
        let port = doc["effective_mqtt"]["port"]
            .as_u64()
            .unwrap_or(8883)
            .to_string();
        Some(Self {
            doc,
            path: s.path.clone()?,
            mode,
            name: String::new(),
            original: String::new(),
            port,
            choosing_port: false,
            secret: Zeroizing::new(Vec::with_capacity(PASSWORD_LIMIT)),
            password: Password::Keep,
            probe: Probe::Fresh,
            probe_error: "",
            conflict: false,
            step: Step::Editing,
            permissions_edited: false,
            confirm: false,
            message: "",
            dirty: false,
            connection_edited: !s.mqtt,
            restart: false,
            warning: false,
            first: !s.mqtt,
            retry_start: false,
            start_attempted: false,
        })
    }
    pub fn begin_test(&mut self) {
        self.probe = Probe::Fresh;
        self.probe_error = "";
    }
    pub fn failed_test(&mut self, reason: &'static str) {
        // Local validation and CLI errors also belong beside the button,
        // but only a broker failure enables saving without a successful test.
        self.probe_error = reason;
        self.failed(reason);
    }
    pub fn failed(&mut self, reason: &'static str) {
        self.conflict = matches!(
            reason,
            CONFLICT | CAPTURE_CHANGED | CAPTURE_RELOAD | RESTORE_FAILED
        );
        if self.conflict {
            self.choosing_port = false;
        }
        self.message = if self.conflict {
            reason
        } else if self.step == Step::Store && reason == PASSWORD_BUSY {
            PASSWORD_BUSY_RETRY
        } else if self.step == Step::Store {
            PASSWORD_RETRY
        } else if self.retry_start {
            RESTART_RETRY
        } else {
            reason
        };
    }
    fn first_grants(&self) -> impl Iterator<Item = &str> {
        self.doc["profile_order"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|name| {
                self.first && self.doc["settings"]["profiles"][*name]["unattended"] == true
            })
    }
    pub fn bind(
        &self,
        w: &slint_interpreter::ComponentInstance,
    ) -> Result<(), Box<dyn std::error::Error>> {
        use crate::view::text;
        use slint_interpreter::Value as V;
        let m = &self.doc["settings"]["mqtt"];
        let stored =
            if !self.retry_start && m["device_id"] != self.doc["effective_mqtt"]["device_id"] {
                None
            } else {
                self.doc["password_stored"].as_bool()
            };
        let stored_state = match stored {
            Some(true) => STORED,
            Some(false) => NOT_STORED,
            None => STORAGE_UNKNOWN,
        };
        let password = match self.password {
            _ if self.message == RESTORE_FAILED => STORAGE_UNKNOWN,
            _ if self.retry_start => stored_state,
            Password::Remove => REMOVE_ON_SAVE,
            Password::Replace if self.secret.is_empty() && self.message == PASSWORD_REQUIRED => {
                PASSWORD_CLEARED
            }
            Password::Replace if self.secret.is_empty() => TYPE_PASSWORD,
            Password::Replace => ENTERED,
            Password::Keep
                if self.first || m["device_id"] != self.doc["effective_mqtt"]["device_id"] =>
            {
                NOT_STORED
            }
            Password::Keep if !self.dirty && crate::status::missing_password(&self.doc) => {
                MISSING_PASSWORD
            }
            Password::Keep => stored_state,
        };
        let status = if self.conflict {
            "conflict"
        } else if self.step != Step::Editing || self.retry_start {
            "retry"
        } else if self.confirm {
            "confirm"
        } else if self.probe == Probe::Failed {
            "failed"
        } else {
            "normal"
        };
        let mut message = self.message.to_owned();
        if status == "confirm" && self.mode == "home" {
            let names = self
                .first_grants()
                .map(|key| crate::status::shown(&self.doc, key))
                .collect::<Vec<_>>();
            if !names.is_empty() {
                message = format!("{CONFIRM_GRANTS}\n\n{}", names.join("\n"));
            }
        }
        for (k, v) in [
            ("edit-mode", self.mode),
            ("edit-message", message.as_str()),
            (
                "probe-error",
                if status == "normal" || status == "failed" {
                    self.probe_error
                } else {
                    ""
                },
            ),
            ("edit-state", status),
            ("host", m["host"].as_str().unwrap_or_default()),
            ("port", &self.port),
            (
                "topic-prefix",
                self.doc["effective_mqtt"]["topic_prefix"]
                    .as_str()
                    .unwrap_or("display2mqtt"),
            ),
            ("device", m["device_id"].as_str().unwrap_or_default()),
            ("user", m["username"].as_str().unwrap_or_default()),
            ("password-state", password),
            ("edit-name", &self.name),
            ("original", crate::status::shown(&self.doc, &self.original)),
            ("automation-name", &self.automation_name()),
        ] {
            if w.get_property(k)? != text(v) {
                w.set_property(k, text(v))?
            }
        }
        for (k, v) in [
            ("editing", true),
            ("encrypted", self.tls()),
            ("choosing-port", self.choosing_port),
            (
                "dirty",
                self.dirty || self.first || self.probe == Probe::Failed,
            ),
            ("replacing", self.password == Password::Replace),
            (
                "removable",
                stored == Some(true) && self.password == Password::Keep,
            ),
            ("tested", self.probe == Probe::Passed && !self.conflict),
            ("discovery", m["discovery"]["enabled"] == true),
            ("restore", m["allow_restore"] == true),
            ("changed-broker", self.connection_edited),
        ] {
            w.set_property(k, v.into())?
        }
        let names = self.doc["profile_order"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let allowed = names
            .iter()
            .filter_map(|n| n.as_str())
            .map(|n| V::Bool(self.doc["settings"]["profiles"][n]["unattended"] == true))
            .collect::<Vec<_>>();
        w.set_property(
            "allowed",
            V::Model(slint::ModelRc::new(slint::VecModel::from(allowed))),
        )?;
        Ok(())
    }
    pub fn matches(&self, s: &Snapshot) -> bool {
        s.path.as_ref() == Some(&self.path)
            && matches!(&s.settings, Settings::Loaded(d)
                if d["revision"]==self.doc["revision"]
                    && (self.dirty || self.mode!="home" || d["password_stored"]==self.doc["password_stored"]))
    }
    fn automation_name(&self) -> String {
        if self.mode == "capture" {
            crate::setup::automation_name(&self.doc, &self.name)
        } else {
            self.original.clone()
        }
    }
    pub fn refresh_password(&mut self, s: &Snapshot) {
        if self.mode == "home"
            && s.path.as_ref() == Some(&self.path)
            && let Settings::Loaded(doc) = &s.settings
            && doc["revision"] == self.doc["revision"]
        {
            self.doc["password_stored"] = doc["password_stored"].clone();
        }
    }
    pub fn captured(&self, doc: &Value) -> Response<()> {
        if doc["revision"] != self.doc["revision"] {
            return Err(CAPTURE_CHANGED);
        }
        if doc["settings"]["profiles"][self.automation_name()]["display_name"] != self.name {
            return Err(CAPTURE_RELOAD);
        }
        Ok(())
    }
    pub fn revision(&self) -> &Value {
        &self.doc["revision"]
    }
    pub fn tls(&self) -> bool {
        self.doc["settings"]["mqtt"]["tls"]
            .as_bool()
            .or_else(|| self.doc["effective_mqtt"]["tls"].as_bool())
            .unwrap_or(true)
    }
    pub fn edit(&mut self, id: &str, value: &str) {
        if self.conflict || self.step != Step::Editing || self.retry_start {
            return;
        }
        if self.confirm {
            if id == "cancel" {
                self.confirm = false;
                self.message = self.probe_error
            }
            return;
        }
        let tls = self.tls();
        let usual = if tls { "1883" } else { "8883" };
        let mqtt = &mut self.doc["settings"]["mqtt"];
        if self.choosing_port {
            match id {
                "cancel-port" => {
                    self.choosing_port = false;
                    return;
                }
                "usual" | "keep-port" => self.choosing_port = false,
                _ => return,
            }
        } else {
            match id {
                "plain" if !tls || self.probe != Probe::Failed => return,
                "encrypt" if tls => return,
                "plain" | "encrypt" if mqtt.get("port").is_some() => {
                    self.choosing_port = true;
                    return;
                }
                "usual" | "keep-port" => return,
                "discovery" => {
                    let enabled = value == "mqtt";
                    if (mqtt["discovery"]["enabled"] == true) != enabled {
                        mqtt["discovery"]["enabled"] = json!(enabled);
                        self.dirty = true;
                    }
                    return;
                }
                _ => {}
            }
        }
        if id == "host" && mqtt["host"].as_str().unwrap_or_default() == value {
            return;
        }
        let drop_secret = !self.secret.is_empty()
            && match id {
                "port" => self.port != value,
                "host" | "user" | "device" => {
                    let key = match id {
                        "user" => "username",
                        "device" => "device_id",
                        _ => "host",
                    };
                    mqtt[key].as_str().unwrap_or_default() != value
                }
                _ => false,
            };
        self.message = if matches!(id, "allow" | "restore") {
            self.probe_error
        } else if self.message == PASSWORD_REQUIRED
            && matches!(id, "host" | "port" | "device" | "user")
        {
            PASSWORD_REQUIRED
        } else {
            ""
        };
        match id {
            "capture" | "rename" | "delete" => {
                self.mode = match id {
                    "capture" => "capture",
                    "rename" => "rename",
                    _ => "delete",
                };
                self.original = value.into();
                self.name = match id {
                    "capture" => crate::setup::new_name(&self.doc),
                    "rename" => crate::setup::proposal(&self.doc, value),
                    _ => value.into(),
                };
                self.dirty = true;
                return;
            }
            "name" => {
                self.name = value.into();
                return;
            }
            "allow" => {
                self.permissions_edited = true;
                let p = &mut self.doc["settings"]["profiles"][value];
                if p.is_object() {
                    p["unattended"] = json!(p["unattended"] != true);
                    self.dirty = true;
                }
                return;
            }
            "restore" => {
                self.permissions_edited = true;
                mqtt["allow_restore"] = json!(mqtt["allow_restore"] != true);
                self.dirty = true;
                return;
            }
            "host" => {
                mqtt["host"] = json!(value);
                mqtt["tls"] = json!(true);
                if mqtt.get("port").is_none() {
                    self.port = "8883".into();
                }
            }
            "port" => {
                self.port = value.into();
                mqtt["port"] = json!(value.parse::<u16>().ok());
            }
            "user" => {
                if value.is_empty() {
                    mqtt.as_object_mut().unwrap().remove("username");
                } else {
                    mqtt["username"] = json!(value)
                }
            }
            "device" => mqtt["device_id"] = json!(value),
            "plain" | "encrypt" | "usual" | "keep-port" => {
                mqtt["tls"] = json!(!tls);
                if id == "usual" {
                    mqtt.as_object_mut().unwrap().remove("port");
                }
                if mqtt.get("port").is_none() {
                    self.port = usual.into();
                }
            }
            "replace" | "remove" | "keep" => {
                self.secret.zeroize();
                self.password = match id {
                    "replace" => Password::Replace,
                    "remove" => {
                        self.message = REMOVE_HELP;
                        mqtt.as_object_mut().unwrap().remove("username");
                        Password::Remove
                    }
                    _ => Password::Keep,
                };
            }
            "key" | "paste" if self.password == Password::Replace => {
                if id == "key"
                    && value
                        .chars()
                        .any(|c| c.is_control() || ('\u{e000}'..='\u{f8ff}').contains(&c))
                {
                    return;
                }
                if value.is_empty() {
                    self.message = PASTE_UNAVAILABLE;
                } else if value.contains(['\r', '\n', '\0', '\u{2028}', '\u{2029}', '\u{85}']) {
                    self.message = SINGLE_LINE;
                } else if self.secret.len() + value.len() > PASSWORD_LIMIT {
                    self.secret.zeroize();
                    self.message = PASSWORD_BAD
                } else {
                    self.secret.extend_from_slice(value.as_bytes())
                }
            }
            "back" if self.password == Password::Replace => {
                if let Some((i, _)) = std::str::from_utf8(&self.secret)
                    .unwrap()
                    .char_indices()
                    .next_back()
                {
                    self.secret[i..].zeroize();
                    self.secret.truncate(i)
                }
            }
            _ => return,
        }
        if drop_secret {
            self.secret.zeroize();
            self.message = PASSWORD_REQUIRED;
        }
        self.dirty = true;
        self.connection_edited = true;
        self.probe = Probe::Fresh;
        self.probe_error = "";
    }
    fn identity_changed(&self) -> bool {
        let m = &self.doc["settings"]["mqtt"];
        let previous = &self.doc["effective_mqtt"];
        ["device_id", "host", "username"]
            .iter()
            .any(|k| m[*k] != previous[*k])
            || self.tls() != (previous["tls"] == true)
            || self.port.parse::<u64>().ok() != previous["port"].as_u64()
    }
    fn credential(
        &mut self,
        call: &mut impl FnMut(&[&str], Input) -> Response<Value>,
    ) -> Response<()> {
        let device = self.doc["settings"]["mqtt"]["device_id"]
            .as_str()
            .ok_or(INVALID)?;
        let revision = self.revision().as_str().ok_or(INVALID)?;
        let mut b = Zeroizing::new(Vec::with_capacity(self.secret.len() + 1));
        b.extend_from_slice(&self.secret);
        b.push(b'\n');
        let option = format!("--device-id={device}");
        let reply = call(
            &["config", "set-password", &option, "--revision", revision],
            b,
        )?;
        if reply.get("code").is_some() {
            return self.reply(reply).map(|_| ());
        }
        if reply["device_id"] != device
            || reply["password_stored"] != true
            || reply["restart_required"] != true
        {
            return Err(INVALID);
        }
        self.doc["password_stored"] = json!(true);
        self.restart = true;
        Ok(())
    }
    fn check(&self) -> Response<()> {
        let m = &self.doc["settings"]["mqtt"];
        if m["host"].as_str().is_none_or(|h| h.trim().is_empty()) {
            return Err(CHECK_HOST);
        }
        if self.port.parse::<u16>().unwrap_or_default() == 0 {
            return Err(CHECK_PORT);
        }
        if m["device_id"]
            .as_str()
            .is_none_or(|d| d.is_empty() || suggestion(d) != d)
        {
            return Err(DEVICE_HELP);
        }
        if self.password == Password::Replace {
            if !m["username"].is_string() {
                return Err(CHECK_USER);
            }
            if self.secret.is_empty() {
                return Err(PASSWORD_REQUIRED);
            }
        } else if m["username"].is_string()
            && (self.password == Password::Remove || self.identity_changed())
        {
            return Err(PASSWORD_REQUIRED);
        }
        Ok(())
    }
    fn reply(&mut self, v: Value) -> Response<Value> {
        let Some(code) = v["code"].as_str() else {
            return Ok(v);
        };
        Err(match code {
            "config_changed" | "unknown_profile" => {
                self.conflict = true;
                CONFLICT
            }
            "profile_mqtt_enabled" => {
                self.confirm = true;
                CONFIRM_CHANGE
            }
            "config_io" if v["reason"] == "replace_refused" => REPLACE_REFUSED,
            "config_io" => CONFIG_IO,
            "password_clear_failed" => CLEAR_RETRY,
            "password_busy" => PASSWORD_BUSY,
            "password_restore_failed" => RESTORE_FAILED,
            "profile_exists" => NAME_TAKEN,
            "invalid_password" => PASSWORD_BAD,
            "password_missing" | "password_unavailable" => PASSWORD_REQUIRED,
            "invalid_settings" => match v["reason"].as_str() {
                Some("too_many_approved_profiles") => PROFILE_LIMIT,
                Some("invalid_device_id") => DEVICE_HELP,
                Some("invalid_profile_name" | "invalid_display_name") => CHECK_NAME,
                Some("duplicate_display_name") => NAME_TAKEN,
                Some("invalid_host") => CHECK_HOST,
                _ => CHECK_INPUT,
            },
            "invalid_input" => CHECK_INPUT,
            "tls_failed"
            | "broker_unreachable"
            | "broker_timeout"
            | "broker_unavailable"
            | "login_refused"
            | "subscription_refused"
            | "client_id_refused"
            | "broker_protocol" => {
                self.probe = Probe::Failed;
                self.probe_error = match code {
                    "tls_failed" => TLS_FAILED,
                    "login_refused" => LOGIN_REFUSED,
                    "subscription_refused" => SUBSCRIBE_FAILED,
                    _ => TEST_FAILED,
                };
                self.probe_error
            }
            _ => ACTION_FAILED,
        })
    }
    // A successful test never writes. A successful save returns whether the running program needs a restart.
    pub fn run(
        &mut self,
        id: &str,
        mut call: impl FnMut(&[&str], Input) -> Response<Value>,
    ) -> Response<bool> {
        if self.choosing_port {
            return Err(CHECK_PORT);
        }
        if self.conflict {
            return Err(CONFLICT);
        }
        if (self.step != Step::Editing) != (id == "retry") || self.confirm != (id == "confirm") {
            return Err(INVALID);
        }
        self.message = "";
        if self.mode == "capture" && crate::setup::taken(&self.doc, &self.name) {
            return Err(NAME_TAKEN);
        }
        let home = self.mode == "home";
        if home && self.step == Step::Editing {
            self.check()?;
            if id == "test" {
                self.begin_test();
                let input = line(
                    &json!({"schema_version":1,"mqtt":self.doc["settings"]["mqtt"]}),
                    &self.secret,
                );
                let v = self.reply(call(&["config", "test-mqtt"], input)?)?;
                if v["reachable"] != true
                    || v["subscribe"] != true
                    || v["login"] != true
                    || v["publish"] != "unverified"
                    || v["tls"] != if self.tls() { "verified" } else { "disabled" }
                {
                    return Err(INVALID);
                }
                self.probe = Probe::Passed;
                return Ok(false);
            }
            if self.connection_edited
                && !(self.probe == Probe::Passed
                    || self.probe == Probe::Failed && (id == "anyway" || self.confirm))
            {
                return Err(TEST_FIRST);
            }
        }
        let clear =
            home && (self.first || self.identity_changed() || self.password == Password::Remove);
        // Consent must precede the first irreversible change, even if the
        // subsequent config write would itself have requested confirmation.
        if self.step == Step::Editing
            && clear
            && !self.confirm
            && (self.permissions_edited || self.first_grants().next().is_some())
        {
            self.confirm = true;
            return Err(CONFIRM_CHANGE);
        }
        if self.step == Step::Editing {
            let mut request = json!({"schema_version":1,"revision":self.doc["revision"]});
            if self.confirm {
                request["confirm_mqtt_change"] = json!(true);
                self.confirm = false;
            }
            if clear {
                request["clear_password"] = json!(true);
            }
            if matches!(self.mode, "capture" | "rename") && !crate::setup::valid_name(&self.name) {
                return Err(CHECK_NAME);
            }
            let reply = match self.mode {
                "capture" => call(
                    &[
                        "profiles",
                        "capture",
                        &format!("--display-name={}", self.name),
                        "--",
                        &self.automation_name(),
                    ],
                    Input::default(),
                ),
                "delete" => call(
                    &["profiles", "delete", "--", &self.original],
                    line(&request, &[]),
                ),
                "rename" | "home" | "init" => {
                    for key in ["display_order", "profile_order", "settings"] {
                        request[key] = self.doc[key].clone()
                    }
                    if self.mode == "rename" {
                        // The connection form suggests a broker when none exists.
                        if self.first {
                            request["settings"]
                                .as_object_mut()
                                .ok_or(INVALID)?
                                .remove("mqtt");
                        }
                        request["settings"]["profiles"][&self.original]["display_name"] =
                            json!(self.name);
                    }
                    call(&["config", "write"], line(&request, &[]))
                }
                _ => return Err(INVALID),
            }?;
            let v = self.reply(reply)?;
            self.warning = v["warnings"].as_array().is_some_and(|a| !a.is_empty())
                || v["previously_allowed"] == true;
            if self.mode == "capture" {
                if v["profile"] != self.automation_name()
                    || v["revision"].as_str().is_none_or(str::is_empty)
                {
                    return Err(CAPTURE_RELOAD);
                }
                self.doc["revision"] = v["revision"].clone();
                return Ok(true);
            }
            if !v["revision"].is_string() {
                return Err(INVALID);
            }
            let restart = v["restart_required"].as_bool().ok_or(INVALID)?;
            if home {
                let changed = v["changed"].as_bool().ok_or(INVALID)?;
                // Earlier replies only reported a file change.
                let removed = match v.get("password_cleared") {
                    Some(value) => value.as_bool().ok_or(INVALID)?,
                    None => false,
                };
                if restart != (changed || removed) {
                    return Err(INVALID);
                }
                if clear || removed {
                    self.doc["password_stored"] = json!(false);
                }
            }
            self.doc["revision"] = v["revision"].clone();
            self.restart |= restart || (clear && v.get("password_cleared").is_none());
            self.step = if home && self.password == Password::Replace {
                Step::Store
            } else {
                Step::Editing
            };
        }
        if self.step == Step::Store {
            self.credential(&mut call)?;
            self.secret.zeroize();
            self.step = Step::Editing;
        }
        Ok(self.restart)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn form() -> Editor {
        let mut doc =
            serde_json::from_str::<Value>(include_str!("../../app/tests/fixtures/settings.json"))
                .unwrap()["read"]
                .clone();
        doc["settings"]["mqtt"] = json!({"host":"example","device_id":"pc","username":"user","topic_prefix":"custom","tls":true});
        doc["effective_mqtt"] = doc["settings"]["mqtt"].clone();
        doc["effective_mqtt"]["port"] = json!(8883);
        Editor::new(&Snapshot {
            settings: Settings::Loaded(doc.into()),
            path: Some("example.toml".into()),
            running: Some(true),
            mqtt: true,
            ..Default::default()
        })
        .unwrap()
    }
    fn ok() -> Value {
        json!({"reachable":true,"login":true,"subscribe":true,"tls":"verified","publish":"unverified"})
    }
    fn saved() -> Value {
        json!({"changed":true,"restart_required":true,"revision":"new","warnings":[]})
    }
    #[test]
    fn connection_choice_writes_without_testing_or_credentials() {
        for enabled in [true, false] {
            let mut e = form();
            e.doc["password_stored"] = json!(false);
            e.doc["settings"]["mqtt"]["discovery"] = json!({"enabled":enabled,"prefix":"other"});
            e.edit("discovery", if enabled { "integration" } else { "mqtt" });
            assert_eq!(
                e.run("save", |args, b| {
                    assert_eq!(args, ["config", "write"]);
                    let v: Value = serde_json::from_slice(&b).unwrap();
                    assert!(v.get("clear_password").is_none());
                    assert_eq!(
                        v["settings"]["mqtt"]["discovery"],
                        json!({"enabled":!enabled,"prefix":"other"})
                    );
                    Ok(saved())
                }),
                Ok(true)
            );
        }
    }
    #[test]
    fn connection_choice_preserves_probe_but_cannot_bypass_it() {
        let mut e = form();
        e.edit("port", "8884");
        e.edit("replace", "");
        e.edit("key", "fixture");
        e.edit("discovery", "mqtt");
        assert_eq!(e.run("save", |_, _| panic!()), Err(TEST_FIRST));
        e.run("test", |_, _| Ok(ok())).unwrap();
        e.edit("discovery", "integration");
        assert!(e.probe == Probe::Passed && !e.secret.is_empty());
    }
    #[test]
    fn connection_review_new_address_needs_its_own_failed_encrypted_probe() {
        let mut e = form();
        e.edit("replace", "");
        e.edit("key", "fixture");
        let fail = json!({"code":"tls_failed"});
        assert!(e.run("test", |_, _| Ok(fail.clone())).is_err());
        e.edit("host", "example");
        e.edit("plain", "");
        assert!(!e.tls());
        e.edit("host", "another.example");
        e.edit("key", "fixture");
        e.edit("plain", "");
        assert!(e.tls());
        assert_eq!(e.port, "8883");
        assert!(
            e.run("test", |_, input| {
                let request: Value =
                    serde_json::from_slice(input.split(|b| *b == b'\n').next().unwrap()).unwrap();
                assert_eq!(request["mqtt"]["tls"], true);
                Ok(fail.clone())
            })
            .is_err()
        );
        e.edit("plain", "");
        assert!(!e.tls());
    }
    #[test]
    fn connection_typed_port_requires_a_decision() {
        for port in ["1883", "8883", "8884"] {
            for decision in ["usual", "keep-port"] {
                let mut e = form();
                e.edit("port", port);
                e.edit("replace", "");
                e.edit("key", "fixture");
                let _ = e.run("test", |_, _| Ok(json!({"code":"tls_failed"})));
                e.edit("plain", "");
                assert!(e.tls());
                assert!(e.run("test", |_, _| panic!()).is_err());
                e.edit(decision, "");
                assert!(!e.tls());
                assert_eq!(e.port, if decision == "usual" { "1883" } else { port });
                e.edit("encrypt", "");
                if decision == "keep-port" {
                    assert!(!e.tls());
                    e.edit("usual", "");
                }
                assert!(e.tls());
                assert_eq!(e.port, "8883");
            }
        }
    }
    #[test]
    fn connection_defaults_to_integration() {
        let e = Editor::from_doc(
            &Snapshot {
                path: Some("settings".into()),
                ..Default::default()
            },
            json!({"settings":{}}),
            "home",
        )
        .unwrap();
        assert!(e.tls());
        assert_eq!(e.port, "8883");
        assert_ne!(e.doc["settings"]["mqtt"]["discovery"]["enabled"], true);
    }
    #[test]
    fn probe_is_private_and_edits_invalidate_it() {
        let mut e = form();
        e.edit("replace", "");
        e.edit("key", " fixture ");
        assert!(e.run("save", |_, _| panic!()).is_err());
        let result = e.run("test", |args, b| {
            assert_eq!(args, ["config", "test-mqtt"]);
            let (line, secret) = std::str::from_utf8(&b).unwrap().split_once('\n').unwrap();
            assert!(!line.contains("fixture"));
            assert!(secret == " fixture \n");
            Ok(ok())
        });
        assert!(result.is_ok() && e.probe == Probe::Passed);
        e.edit("host", "new");
        assert!(e.probe == Probe::Fresh);
        assert!(e.run("save", |_, _| panic!()).is_err());
    }
    #[test]
    fn confirm_then_conflict_preserves_experts() {
        let mut e = form();
        e.edit("allow", "Zoo");
        let before = e.doc.clone();
        let _ = e.run("save", |args, b| {
            assert_eq!(args, ["config", "write"]);
            let v: Value = serde_json::from_slice(&b).unwrap();
            assert_eq!(v["settings"]["mqtt"], before["settings"]["mqtt"]);
            assert_eq!(v["display_order"], before["display_order"]);
            assert_eq!(v["settings"]["profiles"]["Zoo"]["unattended"], false);
            assert_eq!(v["revision"], "opaque");
            Ok(json!({"code":"profile_mqtt_enabled"}))
        });
        assert!(e.confirm);
        let _ = e.run("confirm", |_, b| {
            let v: Value = serde_json::from_slice(&b).unwrap();
            assert_eq!(v["confirm_mqtt_change"], true);
            Ok(json!({"code":"config_changed"}))
        });
        assert!(e.conflict);
        assert!(e.run("save", |_, _| panic!()).is_err());
    }
    #[test]
    fn save_anyway_retries_only_password() {
        let mut e = form();
        e.edit("replace", "");
        e.edit("key", "x");
        let _ = e.run("test", |_, _| Ok(json!({"code":"broker_timeout"})));
        assert!(e.probe == Probe::Failed);
        let _ = e.run("anyway", |args, _| match args {
            ["config", "write"] => Ok(saved()),
            [
                "config",
                "set-password",
                "--device-id=pc",
                "--revision",
                "new",
            ] => Err(INVALID),
            _ => panic!(),
        });
        assert!(e.step == Step::Store);
        assert_eq!(
            e.run("retry", |args, b| {
                assert_eq!(
                    args,
                    [
                        "config",
                        "set-password",
                        "--device-id=pc",
                        "--revision",
                        "new"
                    ]
                );
                assert!(b.as_slice() == b"x\n");
                Ok(json!({"password_stored":true,"device_id":"pc","restart_required":true}))
            }),
            Ok(true)
        );
        assert!(e.secret.is_empty());
    }
    #[test]
    fn readable_proposals_and_capture() {
        let mut e = form();
        e.edit("rename", "Zoo");
        assert_eq!(e.name, "HDMI only");
        assert_eq!(crate::status::shown(&e.doc, "Zoo"), "Zoo");
        e.doc["settings"]["displays"]["a"]["technology"] = json!("hdmi");
        e.edit("rename", "Zoo");
        assert_eq!(e.name, "Zoo");
        e.doc["settings"]["profiles"]["Zoo"]["display_name"] = json!("Old");
        e.edit("rename", "Zoo");
        assert_eq!(e.name, "Old");
        e.edit("capture", "");
        assert_eq!(e.name, "My layout");
        e.edit("name", "書斎");
        assert_eq!(e.automation_name(), "layout");
        e.edit("name", "Desk + TV");
        assert_eq!(e.automation_name(), "desk_tv");
        e.edit("name", "a\u{345}");
        assert_eq!(
            e.run("save", |_, _| panic!("invalid name sent")),
            Err(CHECK_NAME)
        );
        e.edit("name", "Zoo +");
        e.run("save", |args, _| {
            assert_eq!(
                args,
                ["profiles", "capture", "--display-name=Zoo +", "--", "zoo_2"]
            );
            Ok(json!({"profile":"zoo_2","revision":"published"}))
        })
        .unwrap();
    }
    #[test]
    fn readable_rename_only_edits_settings() {
        let mut e = form();
        e.edit("rename", "Zoo");
        e.edit("name", "-Office");
        assert_eq!(
            e.run("save", |args, b| {
                assert_eq!(args, ["config", "write"]);
                let request = serde_json::from_slice::<Value>(&b).unwrap();
                assert_eq!(
                    request["settings"]["profiles"]["Zoo"]["display_name"],
                    "-Office"
                );
                assert_eq!(request["settings"]["mqtt"]["device_id"], "pc");
                assert_eq!(
                    serde_json::from_slice::<Value>(&b).unwrap()["revision"],
                    "opaque"
                );
                Ok(json!({"revision":"new","changed":true,"restart_required":false}))
            }),
            Ok(false)
        );
    }
    #[test]
    fn successful_retest_clears_failure_and_preserves_a_custom_port() {
        let mut e = form();
        e.doc["settings"]["mqtt"]["port"] = json!(8883);
        let reason = e
            .run("test", |_, _| Ok(json!({"code":"tls_failed"})))
            .unwrap_err();
        e.failed(reason);
        assert!(e.run("test", |_, _| Ok(ok())).is_ok());
        assert!(e.message.is_empty());
        e.edit("plain", "");
        assert!(e.tls());
    }
    #[test]
    fn stored_password_changes_without_file_edit() {
        let mut e = form();
        let mut d = e.doc.clone();
        d["password_stored"] = json!(true);
        let s = Snapshot {
            settings: Settings::Loaded(d.into()),
            path: Some(e.path.clone()),
            ..Default::default()
        };
        assert!(!e.matches(&s));
        let reason = e
            .run("test", |_, _| Ok(json!({"code":"tls_failed"})))
            .unwrap_err();
        e.failed_test(reason);
        assert!(!e.dirty);
        e.refresh_password(&s);
        assert_eq!(e.doc["password_stored"], true);
        assert!(e.matches(&s));
        assert_eq!(e.probe_error, reason);
        e.edit("host", "another.example");
        assert_eq!(e.run("test", |_, _| panic!()), Err(PASSWORD_REQUIRED));
    }
    #[test]
    fn plaintext_requires_failed_test() {
        let mut e = form();
        e.edit("plain", "");
        assert_eq!(e.doc["settings"]["mqtt"]["tls"], true);
        let _ = e.run("test", |_, _| Ok(json!({"code":"tls_failed"})));
        e.edit("plain", "");
        assert_eq!(e.doc["settings"]["mqtt"]["tls"], false);
        assert!(e.probe == Probe::Fresh);
    }
    #[test]
    fn removal_is_explicit_and_never_uses_another_device() {
        let mut e = form();
        e.edit("remove", "");
        assert_eq!(e.message, REMOVE_HELP);
        let mut calls = 0;
        let _ = e.run("test", |_, _| Ok(ok()));
        let result = e.run("save", |args, b| {
            calls += 1;
            assert_eq!(args, ["config", "write"]);
            let v: Value = serde_json::from_slice(&b).unwrap();
            assert!(v["settings"]["mqtt"].get("username").is_none());
            assert_eq!(v["clear_password"], true);
            Ok(json!({"revision":"opaque","changed":false,"restart_required":true,"password_cleared":true}))
        });
        assert_eq!((result, calls), (Ok(true), 1));
    }

    #[test]
    fn permission_edit_keeps_the_failed_probe_visible() {
        let mut e = form();
        let err = e
            .run("test", |_, _| Ok(json!({"code":"tls_failed"})))
            .unwrap_err();
        e.failed(err);
        e.edit("allow", "Zoo");
        assert_eq!(e.message, TLS_FAILED);
    }
    #[test]
    fn identity_change_drops_typed_secret() {
        for (field, new) in [
            ("host", "new.example"),
            ("device", "study"),
            ("port", "1884"),
            ("user", "other"),
        ] {
            let mut e = form();
            e.edit("replace", "");
            e.edit("key", "fixture");
            e.edit(field, new);
            assert!(e.secret.is_empty(), "{field}");
            assert_eq!(e.message, PASSWORD_REQUIRED);
            e.edit(field, new);
            assert_eq!(e.message, PASSWORD_REQUIRED);
            assert_eq!(e.run("test", |_, _| panic!()), Err(PASSWORD_REQUIRED));
        }
    }
    #[test]
    fn guarded_write_retries_only_set_password() {
        for (field, value, device) in [
            ("host", "new.example", "pc"),
            ("device", "--help", "--help"),
            ("user", "other", "pc"),
        ] {
            let mut e = form();
            e.edit(field, value);
            e.edit("replace", "");
            e.edit("key", "synthetic-marker");
            e.run("test", |_, _| Ok(ok())).unwrap();
            let mut calls = 0;
            let mut call = |args: &[&str], input: Input| {
                calls += 1;
                assert!(!format!("{args:?}").contains("synthetic-marker"));
                if calls == 1 {
                    assert_eq!(args, ["config", "write"]);
                    let request: Value = serde_json::from_slice(&input).unwrap();
                    assert_eq!(request["clear_password"], true);
                    assert!(!format!("{request:?}").contains("synthetic-marker"));
                    return Ok(saved());
                }
                assert_eq!(
                    args,
                    [
                        "config",
                        "set-password",
                        &format!("--device-id={device}"),
                        "--revision",
                        "new"
                    ]
                );
                assert!(input.as_slice() == b"synthetic-marker\n");
                if calls == 2 {
                    return Err(INVALID);
                }
                Ok(json!({"device_id":device,"password_stored":true,"restart_required":true}))
            };
            let reason = e.run("save", &mut call).unwrap_err();
            e.failed(reason);
            assert_eq!(e.message, PASSWORD_RETRY);
            assert_eq!(e.run("retry", &mut call), Ok(true));
            assert_eq!(calls, 3);
            assert!(e.secret.is_empty());
        }
    }
    #[test]
    fn guarded_first_broker_clear_failure() {
        let mut e = form();
        e.first = true;
        e.doc["settings"]["profiles"]["Zoo"]["unattended"] = json!(false);
        e.doc["effective_mqtt"] = Value::Null;
        e.edit("user", "");
        e.run("test", |_, _| Ok(ok())).unwrap();
        let err = e
            .run("save", |args, input| {
                assert_eq!(args, ["config", "write"]);
                assert_eq!(
                    serde_json::from_slice::<Value>(&input).unwrap()["clear_password"],
                    true
                );
                Ok(json!({"code":"password_clear_failed"}))
            })
            .unwrap_err();
        e.failed(err);
        assert_eq!(e.message, CLEAR_RETRY);
        assert_eq!(e.run("save", |_, _| Ok(saved())), Ok(true));
    }
    #[test]
    fn password_busy_explains_wait_and_retry() {
        let mut e = form();
        let err = e.reply(json!({"code":"password_busy"})).unwrap_err();
        e.failed(err);
        assert!(e.message.contains("password") && e.message.contains("Wait"));
    }
    #[test]
    fn guarded_restore_advice() {
        let mut e = form();
        let err = e
            .reply(json!({"code":"password_restore_failed"}))
            .unwrap_err();
        e.failed(err);
        assert!(e.message.contains("Settings unchanged") && e.message.contains("again"));
    }
    #[test]
    fn refused_file_advice() {
        let err = form()
            .reply(json!({"code":"config_io","reason":"replace_refused"}))
            .unwrap_err();
        assert!(err.contains("Close any program using it"));
    }
    #[test]
    fn refused_profile_advice() {
        let err = form()
            .reply(json!({"code":"invalid_settings","reason":"too_many_approved_profiles"}))
            .unwrap_err();
        assert!(err.contains("at most 128 profiles for MQTT"));
    }

    #[test]
    fn paste_preserves_spaces_and_enforces_cli_byte_limit_and_one_line() {
        let mut e = form();
        e.edit("replace", "");
        e.edit("key", " ");
        e.edit("paste", &("é".repeat(1279) + " "));
        assert_eq!(e.secret.len(), 2560);
        assert!(e.secret.starts_with(b" ") && e.secret.ends_with(b" "));
        e.edit("paste", "x");
        assert!(e.secret.is_empty());
        assert_eq!(e.message, PASSWORD_BAD);
        for bad in ["a\nb", "a\rb", "a\r\n", "a\0b"] {
            e.edit("paste", bad);
            assert!(e.secret.is_empty());
            assert!(!e.message.is_empty());
            assert!(!e.message.contains(bad));
            assert_eq!(e.run("test", |_, _| panic!()), Err(PASSWORD_REQUIRED));
        }
    }
}
