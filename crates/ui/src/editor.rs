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
    Clear,
    ClearDestination,
    Publish,
    Store,
}
pub struct Editor {
    doc: Value,
    pub path: std::path::PathBuf,
    pub mode: &'static str,
    name: String,
    original: String,
    port: String,
    secret: Input,
    password: Password,
    probe: Probe,
    probe_error: &'static str,
    pub conflict: bool,
    step: Step,
    permissions_edited: bool,
    approved: bool,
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
            doc["settings"]["mqtt"] = json!({"host":"homeassistant.local","device_id":device,"tls":true,"discovery":{"enabled":true}});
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
            secret: Zeroizing::new(Vec::with_capacity(PASSWORD_LIMIT)),
            password: Password::Keep,
            probe: Probe::Fresh,
            probe_error: "",
            conflict: false,
            step: Step::Editing,
            permissions_edited: false,
            approved: false,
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
        self.conflict = reason == CONFLICT;
        self.message = if self.conflict {
            if (self.step == Step::ClearDestination && !self.first)
                || (matches!(self.step, Step::Publish | Step::Store) && self.identity_changed())
            {
                CLEARED_CONFLICT
            } else {
                CONFLICT
            }
        } else if self.step == Step::ClearDestination {
            if self.first {
                CLEAR_RETRY
            } else {
                DESTINATION_RETRY
            }
        } else if self.step == Step::Publish {
            CLEARED_RETRY
        } else if self.step == Step::Clear {
            CLEAR_RETRY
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
        let stored = if m["device_id"] != self.doc["effective_mqtt"]["device_id"] {
            None
        } else {
            self.doc["password_stored"].as_bool()
        };
        let password = match self.password {
            _ if self.step == Step::Publish
                || (self.step == Step::Store && self.identity_changed()) =>
            {
                NOT_STORED
            }
            _ if self.retry_start && self.password == Password::Replace => STORED,
            _ if self.retry_start && self.password == Password::Remove => NOT_STORED,
            Password::Remove => REMOVE_ON_SAVE,
            Password::Replace if self.secret.is_empty() => TYPE_PASSWORD,
            Password::Replace => ENTERED,
            Password::Keep if self.first => OPTIONAL,
            Password::Keep if !self.dirty && crate::status::missing_password(&self.doc) => {
                MISSING_PASSWORD
            }
            Password::Keep => match stored {
                Some(true) => STORED,
                Some(false) => NOT_STORED,
                None => STORAGE_UNKNOWN,
            },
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
            let names = self.first_grants().collect::<Vec<_>>();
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
            ("device", m["device_id"].as_str().unwrap_or_default()),
            ("user", m["username"].as_str().unwrap_or_default()),
            ("password-state", password),
            ("edit-name", &self.name),
            ("original", &self.original),
        ] {
            if w.get_property(k)? != text(v) {
                w.set_property(k, text(v))?
            }
        }
        for (k, v) in [
            ("editing", true),
            ("encrypted", self.tls()),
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
    pub fn captured(&mut self, doc: &Value) -> Response<()> {
        if !doc["settings"]["profiles"][&self.name].is_object()
            || doc["revision"].as_str().is_none_or(str::is_empty)
        {
            return Err(CONFLICT);
        }
        self.doc["revision"] = doc["revision"].clone();
        Ok(())
    }
    pub fn revision(&self) -> &Value {
        &self.doc["revision"]
    }
    fn tls(&self) -> bool {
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
        let drop_secret = !self.secret.is_empty()
            && match id {
                "port" => self.port != value,
                "host" | "user" | "device" => {
                    let key = match id {
                        "user" => "username",
                        "device" => "device_id",
                        _ => "host",
                    };
                    self.doc["settings"]["mqtt"][key]
                        .as_str()
                        .unwrap_or_default()
                        != value
                }
                _ => false,
            };
        let mqtt = &mut self.doc["settings"]["mqtt"];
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
                self.name = value.into();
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
            "discovery" => {
                mqtt["discovery"]["enabled"] = json!(mqtt["discovery"]["enabled"] != true)
            }
            "host" => mqtt["host"] = json!(value),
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
            "plain" if tls && self.probe == Probe::Failed => {
                mqtt["tls"] = json!(false);
                if mqtt.get("port").is_none() {
                    self.port = "1883".into()
                }
            }
            "encrypt" if !tls => {
                mqtt["tls"] = json!(true);
                if mqtt.get("port").is_none() {
                    self.port = "8883".into()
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
            || self.port.parse::<u64>().ok() != previous["port"].as_u64()
    }
    fn credential(
        &mut self,
        call: &mut impl FnMut(&[&str], Input) -> Response<Value>,
    ) -> Response<()> {
        let set = self.step == Step::Store;
        let m = if self.step != Step::Clear {
            &self.doc["settings"]["mqtt"]
        } else {
            &self.doc["effective_mqtt"]
        };
        let device = m["device_id"].as_str().ok_or(INVALID)?;
        let revision = self.revision().as_str().ok_or(INVALID)?;
        let mut b = Zeroizing::new(Vec::with_capacity(self.secret.len() + 1));
        if set {
            b.extend_from_slice(&self.secret);
            b.push(b'\n')
        }
        let option = format!("--device-id={device}");
        let mut args = vec![
            "config",
            if set {
                "set-password"
            } else {
                "clear-password"
            },
            &option,
        ];
        // The destination ID is not in the file yet. The CLI only accepts
        // its explicit ID without a revision until the write succeeds.
        if self.step != Step::ClearDestination {
            args.extend(["--revision", revision]);
        }
        let reply = call(&args, b)?;
        if reply.get("code").is_some() {
            return self.reply(reply).map(|_| ());
        }
        if reply["device_id"] != device
            || reply["password_stored"] != set
            || reply["restart_required"] != true
        {
            return Err(INVALID);
        }
        self.doc["password_stored"] = json!(set);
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
        let previous = &self.doc["effective_mqtt"];
        if self.password == Password::Replace {
            if !m["username"].is_string() {
                return Err(CHECK_USER);
            }
            if self.secret.is_empty() {
                return Err(PASSWORD_REQUIRED);
            }
        } else if m["username"].is_string()
            && (self.password == Password::Remove
                || self.identity_changed()
                || self.tls() != (previous["tls"] == true))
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
            "config_io" => CONFIG_IO,
            "profile_exists" => NAME_TAKEN,
            "invalid_password" => PASSWORD_BAD,
            "password_missing" | "password_unavailable" => PASSWORD_REQUIRED,
            "invalid_settings" => match v["reason"].as_str() {
                Some("invalid_device_id") => DEVICE_HELP,
                Some("invalid_profile_name") => CHECK_NAME,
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
        if self.conflict {
            return Err(CONFLICT);
        }
        if (self.step != Step::Editing) != (id == "retry") || self.confirm != (id == "confirm") {
            return Err(INVALID);
        }
        self.message = "";
        if self.mode == "capture" && self.doc["settings"]["profiles"].get(&self.name).is_some() {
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
            self.approved = self.confirm;
            self.confirm = false;
            if clear {
                self.step = if self.first {
                    Step::ClearDestination
                } else {
                    Step::Clear
                }
            }
        }
        if self.step == Step::Clear {
            self.credential(&mut call)?;
            self.step = if self.doc["effective_mqtt"]["device_id"]
                != self.doc["settings"]["mqtt"]["device_id"]
            {
                Step::ClearDestination
            } else {
                Step::Publish
            };
        }
        if self.step == Step::ClearDestination {
            self.credential(&mut call)?;
            self.step = Step::Publish;
        }
        if self.step != Step::Store {
            let mut request = json!({"schema_version":1,"revision":self.doc["revision"]});
            if self.approved {
                request["confirm_mqtt_change"] = json!(true);
            }
            if !home && self.mode != "init" && self.name.trim().is_empty() {
                return Err(CHECK_NAME);
            }
            let reply = match self.mode {
                "capture" => call(&["profiles", "capture", "--", &self.name], Input::default()),
                "delete" => call(
                    &["profiles", "delete", "--", &self.original],
                    line(&request, &[]),
                ),
                "rename" => call(
                    &["profiles", "rename", "--", &self.original, &self.name],
                    line(&request, &[]),
                ),
                "home" | "init" => {
                    for key in ["display_order", "profile_order", "settings"] {
                        request[key] = self.doc[key].clone()
                    }
                    call(&["config", "write"], line(&request, &[]))
                }
                _ => return Err(INVALID),
            }?;
            let v = self.reply(reply)?;
            self.warning = v["warnings"].as_array().is_some_and(|a| !a.is_empty())
                || v["previously_allowed"] == true;
            if self.mode == "capture" {
                if v["profile"] != self.name {
                    return Err(INVALID);
                }
                return Ok(true);
            }
            if !v["revision"].is_string() {
                return Err(INVALID);
            }
            self.doc["revision"] = v["revision"].clone();
            let changed = v["restart_required"].as_bool().ok_or(INVALID)?;
            self.restart |= changed;
            if home && v["changed"].as_bool() != Some(changed) {
                return Err(INVALID);
            }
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
    fn profile_commands_use_revision_and_end_options() {
        let mut e = form();
        e.edit("rename", "Zoo");
        e.edit("name", "-Office");
        assert_eq!(
            e.run("save", |args, b| {
                assert_eq!(args, ["profiles", "rename", "--", "Zoo", "-Office"]);
                assert_eq!(
                    serde_json::from_slice::<Value>(&b).unwrap()["revision"],
                    "opaque"
                );
                Ok(saved())
            }),
            Ok(true)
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
            if calls == 2 {
                let v: Value = serde_json::from_slice(&b).unwrap();
                assert!(v["settings"]["mqtt"].get("username").is_none());
                return Ok(saved());
            }
            assert_eq!(
                args,
                [
                    "config",
                    "clear-password",
                    "--device-id=pc",
                    "--revision",
                    "opaque"
                ]
            );
            assert!(b.is_empty());
            Ok(json!({"password_stored":false,"device_id":"pc","restart_required":true}))
        });
        assert_eq!((result, calls), (Ok(true), 2));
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
    fn clear_before_publish_and_retry_after_each_failure() {
        let mut e = form();
        e.doc["password_stored"] = json!(true);
        e.edit("host", "new.example");
        e.edit("replace", "");
        e.edit("key", "fixture");
        assert_eq!(e.run("test", |_, _| Ok(ok())), Ok(false));
        let mut sequence = Vec::new();
        let mut call = |args: &[&str], input: Input| {
            sequence.push(args[1].to_owned());
            match sequence.len() {
                1 => {
                    assert_eq!(
                        args,
                        [
                            "config",
                            "clear-password",
                            "--device-id=pc",
                            "--revision",
                            "opaque"
                        ]
                    );
                    assert!(input.is_empty());
                    Ok(json!({"device_id":"pc","password_stored":false,"restart_required":true}))
                }
                2 => Err(INVALID),
                3 => Ok(saved()),
                4 => Err(INVALID),
                5 => {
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
                    Ok(json!({"device_id":"pc","password_stored":true,"restart_required":true}))
                }
                _ => panic!(),
            }
        };
        for action in ["save", "retry"] {
            let reason = e.run(action, &mut call).unwrap_err();
            e.failed(reason);
            assert!(e.message.contains("No password"));
        }
        assert_eq!(e.run("retry", &mut call), Ok(true));
        assert_eq!(
            sequence,
            [
                "clear-password",
                "write",
                "write",
                "set-password",
                "set-password"
            ]
        );
    }

    #[test]
    fn rename_clears_both_credentials_before_write_and_retries_only_the_new_id() {
        let mut e = form();
        e.edit("device", "--help");
        e.edit("replace", "");
        e.edit("key", "fixture");
        assert_eq!(e.run("test", |_, _| Ok(ok())), Ok(false));
        let mut calls = 0;
        let mut call = |args: &[&str], input: Input| {
            calls += 1;
            match calls {
                1 => {
                    assert_eq!(
                        args,
                        [
                            "config",
                            "clear-password",
                            "--device-id=pc",
                            "--revision",
                            "opaque"
                        ]
                    );
                    Ok(json!({"device_id":"pc","password_stored":false,"restart_required":true}))
                }
                2 | 3 => {
                    assert_eq!(args, ["config", "clear-password", "--device-id=--help"]);
                    assert!(input.is_empty());
                    if calls == 2 {
                        return Err(INVALID);
                    }
                    Ok(
                        json!({"device_id":"--help","password_stored":false,"restart_required":true}),
                    )
                }
                4 => {
                    assert_eq!(args, ["config", "write"]);
                    Ok(saved())
                }
                5 => {
                    assert_eq!(
                        args,
                        [
                            "config",
                            "set-password",
                            "--device-id=--help",
                            "--revision",
                            "new"
                        ]
                    );
                    Ok(json!({"device_id":"--help","password_stored":true,"restart_required":true}))
                }
                _ => panic!(),
            }
        };
        let err = e.run("save", &mut call).unwrap_err();
        e.failed(err);
        assert!(e.message.contains("removed"));
        assert_eq!(e.run("retry", &mut call), Ok(true));
        assert_eq!(calls, 5);
    }

    #[test]
    fn first_broker_clears_destination_before_publish() {
        let mut e = form();
        e.first = true;
        e.doc["settings"]["profiles"]["Zoo"]["unattended"] = json!(false);
        e.doc["effective_mqtt"] = Value::Null;
        e.edit("user", "");
        e.run("test", |_, _| Ok(ok())).unwrap();
        let mut calls = 0;
        let mut call = |args: &[&str], _: Input| {
            calls += 1;
            match calls {
                1 | 2 => {
                    assert_eq!(args, ["config", "clear-password", "--device-id=pc"]);
                    if calls == 1 {
                        return Err(INVALID);
                    }
                    Ok(json!({"device_id":"pc","password_stored":false,"restart_required":true}))
                }
                3 => {
                    assert_eq!(args, ["config", "write"]);
                    Ok(saved())
                }
                _ => panic!(),
            }
        };
        let reason = e.run("save", &mut call).unwrap_err();
        e.failed(reason);
        assert_eq!(e.message, CLEAR_RETRY);
        // A revision check can refuse a retry before any credential was removed.
        e.failed(CONFLICT);
        assert_eq!(e.message, CONFLICT);
        e.failed(reason);
        assert_eq!(e.run("retry", &mut call), Ok(true));
        assert_eq!(calls, 3);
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
