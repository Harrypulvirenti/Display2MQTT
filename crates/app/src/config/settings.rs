//! Settings are a lossless view of the fields present in a validated document.
//! Keep the original syntax tree for edits. Never return unvalidated input.
mod fields;
use super::{CHANGED, check_destination, publish, update_value};
use crate::output::{Problem, Report, error};
use display2mqtt_core::{Config, PlanError, ProfileName, ResolvedDisplays, Topology, resolve};
use display2mqtt_mqtt::ClientOptions;
use serde_json::{Value, json};
use std::{
    collections::hash_map::DefaultHasher,
    fs,
    hash::Hasher,
    io::{self, Read},
    path::Path,
};
use toml_edit::{DocumentMut, Item, Key, Table, TableLike, Value as Toml};

pub enum Edit {
    Write,
    Rename(String, String),
    Delete(String),
    Allow(String, bool),
}

struct Failure(&'static str, Problem, Value);
type Result<T> = std::result::Result<T, Failure>;
fn fail(code: &'static str, message: &str) -> Failure {
    Failure(code, error(3, message), json!({}))
}
fn invalid() -> Failure {
    fail(
        "invalid_settings",
        "Invalid configuration. Run config validate.",
    )
}
fn input_error() -> Failure {
    fail(
        "invalid_input",
        "Check the settings request and schema version.",
    )
}
fn changed() -> Failure {
    fail("config_changed", CHANGED)
}
fn storage(e: Problem) -> Failure {
    match e.1.as_str() {
        CHANGED => changed(),
        super::REFUSED => Failure("config_io", e, json!({"reason":"replace_refused"})),
        crate::password::BUSY => Failure("password_busy", e, json!({})),
        crate::password::CLEAR_FAILED => Failure("password_clear_failed", e, json!({})),
        crate::password::RESTORE_FAILED => Failure("password_restore_failed", e, json!({})),
        _ => Failure("config_io", e, json!({})),
    }
}
impl Failure {
    fn report(self) -> Report {
        let mut r = Report::failure(self.1);
        r.data = self.2;
        r.data["code"] = json!(self.0);
        r
    }
}

pub(crate) fn revision(text: &str) -> String {
    let mut hash = DefaultHasher::new();
    hash.write(text.as_bytes());
    format!("{}-{:016x}", text.len(), hash.finish())
}
fn load(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => Err(invalid()),
        Err(_) => Err(fail("config_io", "Cannot read configuration")),
    }
}
// Never forward raw parser diagnostics, including names from invalid input.
fn field_error(field: &str, reason: &str) -> Failure {
    let mut e = invalid();
    e.2 = json!({"field":field,"reason":reason});
    e
}
fn approval_limit() -> Failure {
    let mut e = fail(
        "invalid_settings",
        display2mqtt_core::TOO_MANY_APPROVED_PROFILES,
    );
    e.2 = json!({"field":"profiles","reason":"too_many_approved_profiles"});
    e
}
#[cfg(any(windows, feature = "sim"))]
pub(crate) fn approval_limit_report() -> Report {
    approval_limit().report()
}
fn validation_error(message: &str, text: &str, current: Option<&Config>) -> Failure {
    if message == display2mqtt_core::TOO_MANY_APPROVED_PROFILES {
        return approval_limit();
    }
    if let Some((line, _)) = message
        .strip_prefix("line ")
        .and_then(|s| s.split_once(':'))
        && let Ok(n) = line.parse::<usize>()
    {
        let mut e = invalid();
        e.2 = json!({"line":n,"reason":"invalid_toml"});
        return e;
    }
    let Some((field, help)) = message.rsplit_once(": ") else {
        return match message {
            s if s.starts_with("alias requires") => field_error("displays", "invalid_alias"),
            s if s.starts_with("profile requires") => {
                field_error("profiles", "invalid_profile_name")
            }
            _ => invalid(),
        };
    };
    let reason = match help {
        s if s.starts_with("remove unknown key") => "unknown_field",
        s if s.starts_with("remove this key") => "password_forbidden",
        "choose a unique name" => "duplicate_display_name",
        "set primary = true exactly once" => "invalid_primary",
        s if s.starts_with("desktops overlap") => "overlap",
        "provide at least one output table" => "empty_layout",
        _ => match field.rsplit('.').next().unwrap_or_default() {
            "display_name" => "invalid_display_name",
            "port" => "invalid_port",
            "refresh" => "invalid_refresh",
            "resolution" => "invalid_resolution",
            "host" => "invalid_host",
            "display" | "off" => "invalid_display",
            "position" => "invalid_position",
            "technology" => "invalid_rule",
            _ => "invalid_field",
        },
    };
    let path = text
        .parse::<DocumentMut>()
        .ok()
        .and_then(|doc| to_json(doc.as_item()).ok())
        .map(|root| fields::safe_path(&root, field, current))
        .unwrap_or_else(|| "settings".into());
    field_error(&path, reason)
}
fn parse(text: &str, current: Option<&Config>) -> Result<Config> {
    let cfg = Config::parse(text).map_err(|e| validation_error(&e.0, text, current))?;
    if let Some(m) = &cfg.mqtt {
        ClientOptions::validate_settings(m).map_err(|why| match why {
            "invalid MQTT device id" => field_error("mqtt.device_id", "invalid_device_id"),
            "invalid MQTT topic prefix" => field_error("mqtt", "invalid_topic_prefix"),
            "birth topic overlaps another MQTT topic" => {
                field_error("mqtt.discovery.birth_topic", "topic_overlap")
            }
            "MQTT username exceeds 65535 bytes" => field_error("mqtt.username", "too_long"),
            _ => field_error("mqtt", "invalid_topic"),
        })?;
    }
    Ok(cfg)
}

pub fn conflict() -> Report {
    changed().report()
}

pub fn aliases(path: &Path, t: &Topology) -> std::result::Result<ResolvedDisplays, &'static str> {
    let text = load(path).map_err(|e| e.0)?.ok_or("config_missing")?;
    let cfg = Config::parse(&text).map_err(|_| "invalid_settings")?;
    resolve(&cfg, t).map_err(|e| match e {
        PlanError::Ambiguous { .. } => "display_ambiguous",
        PlanError::DoubleMatch(..) => "display_double_match",
        _ => "resolution_failed",
    })
}

fn document(doc: &DocumentMut, cfg: &Config) -> Result<Value> {
    let displays: Vec<_> = cfg.displays.keys().map(|k| k.as_str()).collect();
    let profiles: Vec<_> = cfg.profiles.keys().map(|k| k.as_str()).collect();
    let settings = to_json(doc.as_item())?;
    Ok(
        json!({"settings":settings,"display_order":displays,"profile_order":profiles,"revision":null}),
    )
}

// Keep the exact file revision for optimistic writes. The daemon also
// compares settings in declaration order, excluding presentation alone.
pub(crate) fn runtime_revision(text: &str, cfg: &Config) -> Option<String> {
    let doc = text.parse::<DocumentMut>().ok()?;
    let mut data = document(&doc, cfg).ok()?;
    if let Some(profiles) = data["settings"]
        .get_mut("profiles")
        .and_then(Value::as_object_mut)
    {
        for profile in profiles.values_mut() {
            profile.as_object_mut()?.remove("display_name");
        }
    }
    Some(revision(&data.to_string()))
}

pub(super) fn preview(doc: &DocumentMut, cfg: &Config) -> Report {
    match document(doc, cfg) {
        Ok(data) => Report::new("Preview only. No configuration saved.", data),
        Err(e) => e.report(),
    }
}

pub fn read(path: &Path) -> Report {
    inspect(path).unwrap_or_else(Failure::report)
}
fn inspect(path: &Path) -> Result<Report> {
    let Some(text) = load(path)? else {
        return Ok(Report::new(
            "No configuration yet",
            json!({"revision":null,"settings":null,"effective_mqtt":null,"display_order":[],"profile_order":[],"password_stored":null}),
        ));
    };
    let cfg = parse(&text, None)?;
    let doc = text.parse::<DocumentMut>().map_err(|_| invalid())?;
    let mut data = document(&doc, &cfg)?;
    data["revision"] = json!(revision(&text));
    data["effective_mqtt"] = if let Some(m) = &cfg.mqtt {
        data["runtime_revision"] = json!(runtime_revision(&text, &cfg));
        let topics = ClientOptions::validate_settings(m).map_err(|_| invalid())?;
        json!({"host":m.host,"device_id":m.device_id,"port":m.port,"tls":m.tls,
            "username":m.username,"topic_prefix":m.topic_prefix,"allow_restore":m.allow_restore,
            "max_command_age_s":m.max_command_age_s,"discovery":{"enabled":m.discovery.enabled,
            "prefix":m.discovery.prefix,"birth_topic":topics.birth}})
    } else {
        Value::Null
    };
    let stored = cfg.mqtt.as_ref().and_then(|m| {
        #[cfg(feature = "sim")]
        let dir = crate::sim::open(false, false).ok()?.dir;
        #[cfg(not(feature = "sim"))]
        let dir = std::path::PathBuf::new();
        crate::password::stored(&dir, &m.device_id).ok()
    });
    data["password_stored"] = json!(stored);
    Ok(Report::new(
        format!(
            "{} displays, {} profiles. MQTT {}.",
            cfg.displays.len(),
            cfg.profiles.len(),
            if cfg.mqtt.is_some() {
                "configured"
            } else {
                "not configured"
            }
        ),
        data,
    ))
}

pub fn edit(path: &Path, edit: Edit) -> Report {
    save(path, edit).unwrap_or_else(Failure::report)
}
// After serde_json validates the grammar, each colon outside a string
// represents exactly one object member. A duplicate (even escaped) makes
// the parsed tree smaller because Value keeps only the last occurrence.
fn duplicate_keys(bytes: &[u8], value: &Value) -> bool {
    fn members(v: &Value) -> usize {
        match v {
            Value::Object(o) => o.len() + o.values().map(members).sum::<usize>(),
            Value::Array(a) => a.iter().map(members).sum(),
            _ => 0,
        }
    }
    let mut quoted = false;
    let mut count = 0;
    let mut bytes = bytes.iter();
    while let Some(&b) = bytes.next() {
        match b {
            b'\\' if quoted => {
                bytes.next();
            }
            b'"' => quoted = !quoted,
            b':' if !quoted => count += 1,
            _ => {}
        }
    }
    count != members(value)
}
// Reject JSON-only values before TOML conversion loses the location.
// Build a path only for the first error, never including its value.
fn unsupported_value(v: &Value) -> Option<String> {
    match v {
        Value::Null => Some(String::new()),
        Value::Number(n) if !n.is_i64() => Some(String::new()),
        Value::Object(o) => o
            .iter()
            .find_map(|(k, v)| unsupported_value(v).map(|p| format!(".{k}{p}"))),
        Value::Array(a) => a
            .iter()
            .enumerate()
            .find_map(|(i, v)| unsupported_value(v).map(|p| format!("[{i}]{p}"))),
        _ => None,
    }
}
fn request(write: bool) -> Result<Value> {
    const LIMIT: u64 = 4 * 1024 * 1024;
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| input_error())?;
    if bytes.len() as u64 > LIMIT {
        return Err(input_error());
    }
    let req: Value = serde_json::from_slice(&bytes).map_err(|_| input_error())?;
    if duplicate_keys(&bytes, &req)
        || req["schema_version"] != 1
        || req.get("clear_password").is_some_and(|v| !v.is_boolean())
        || req.get("exit_code").is_some_and(|v| v != 0)
        || !matches!(req.get("revision"), Some(Value::Null | Value::String(_)))
        || req
            .get("confirm_mqtt_change")
            .is_some_and(|v| !v.is_boolean())
        || req.as_object().ok_or_else(input_error)?.keys().any(|k| {
            !matches!(
                k.as_str(),
                "schema_version" | "revision" | "confirm_mqtt_change"
            ) && !(write
                && matches!(
                    k.as_str(),
                    "settings" | "display_order" | "profile_order" | "exit_code" | "clear_password"
                ))
        })
    {
        return Err(input_error());
    }
    for field in ["display_order", "profile_order"] {
        if let Some(order) = req.get(field) {
            let mut seen = std::collections::BTreeSet::new();
            for key in order.as_array().ok_or_else(input_error)? {
                if !seen.insert(key.as_str().ok_or_else(input_error)?) {
                    return Err(input_error());
                }
            }
        }
    }
    if write && !req["settings"].is_object() {
        return Err(input_error());
    }
    Ok(req)
}
// Compare parsed settings so spelling, comments and implicit defaults
// cannot change the decision. Both on and off rules identify hardware.
fn mqtt_change(before: &Config, after: &Config) -> bool {
    // A stored approval becomes usable only with a broker. Keep protecting
    // edits to the approved layout even while it is local-only.
    let active = |c: &Config| c.mqtt.is_some() && c.profiles.values().any(|p| p.unattended);
    if active(before) != active(after) {
        return true;
    }
    let restore = |c: &Config| c.mqtt.as_ref().is_some_and(|m| m.allow_restore);
    if !restore(before) && restore(after) {
        return true;
    }
    if after
        .profiles
        .iter()
        .any(|(name, p)| p.unattended && !before.profiles.get(name).is_some_and(|p| p.unattended))
    {
        return true;
    }
    before
        .profiles
        .iter()
        .filter(|(_, p)| p.unattended)
        .any(|(name, p)| {
            let Some(q) = after.profiles.get(name) else {
                return true;
            };
            !q.unattended
                || p.other_displays != q.other_displays
                || p.off.len() != q.off.len()
                || p.off.iter().any(|a| !q.off.contains(a))
                || p.on.len() != q.on.len()
                || p.on.iter().zip(&q.on).any(|(a, b)| {
                    a.display != b.display
                        || a.primary != b.primary
                        || a.mode != b.mode
                        || a.position != b.position
                        || a.timing != b.timing
                })
                || p.on.iter().map(|o| &o.display).chain(&p.off).any(|alias| {
                    let a = &before.displays[alias];
                    let b = &after.displays[alias];
                    a.technology != b.technology
                        || a.hardware_id != b.hardware_id
                        || a.connector_instance != b.connector_instance
                        || a.device_path != b.device_path
                })
        })
}

fn checked_source(path: &Path, token: &Value) -> Result<(Option<fs::Metadata>, Option<String>)> {
    let meta = check_destination(path).map_err(storage)?;
    let original = load(path)?;
    if json!(original.as_deref().map(revision)) != *token {
        return Err(changed());
    }
    Ok((meta, original))
}

pub fn apply_config(path: &Path, token: &str) -> std::result::Result<Config, Report> {
    match load(path) {
        Ok(Some(text)) if revision(&text) == token => {
            Config::parse(&text).map_err(|e| Report::failure(super::invalid(e)))
        }
        Err(e) if e.0 == "config_io" => Err(e.report()),
        // Missing or no longer UTF-8 cannot match a config read revision.
        _ => Err(conflict()),
    }
}

pub fn credential_config(path: &Path, token: &str) -> std::result::Result<Config, Report> {
    checked_source(path, &json!(token))
        .and_then(|(_, source)| parse(&source.ok_or_else(changed)?, None))
        .map_err(Failure::report)
}

// Never hold the writer reservation across a prompt. Recheck after acquiring
// it so an application writer cannot publish between the check and storage.
pub fn with_revision(
    path: &Path,
    token: &str,
    change: impl FnOnce() -> std::result::Result<Report, Problem>,
) -> std::result::Result<Report, Problem> {
    let Some(meta) = check_destination(path)? else {
        return Ok(conflict());
    };
    let (tmp, file) = super::reserve(path, |tmp| super::create_private(tmp, path, Some(&meta)))?;
    let result = match checked_source(path, &json!(token)) {
        Ok(_) => change(),
        Err(e) => Ok(e.report()),
    };
    drop(file);
    if fs::remove_file(tmp).is_err() {
        crate::output::diagnostic(
            "Cannot remove the settings reservation. Check the settings folder.",
        )
    }
    result
}

fn save(path: &Path, edit: Edit) -> Result<Report> {
    let req = request(matches!(edit, Edit::Write))?;
    let (meta, original) = checked_source(path, &req["revision"])?;
    let source = original.as_deref().unwrap_or("[displays]\n");
    let before = parse(source, None)?;
    if matches!(edit, Edit::Write)
        && let Some(path) = unsupported_value(&req["settings"])
    {
        let path = fields::safe_path(
            &req["settings"],
            path.strip_prefix('.').unwrap_or(&path),
            Some(&before),
        );
        return Err(field_error(&path, "invalid_value"));
    }
    let mut doc = source.parse::<DocumentMut>().map_err(|_| invalid())?;
    let mut removed = false;
    // Rendering a parsed document can add a final newline. A no-op keeps
    // every original byte, even with mixed line endings.
    let unchanged = match &edit {
        Edit::Write => to_json(doc.as_item())? == req["settings"],
        Edit::Allow(name, enabled) => before
            .profiles
            .get(name.as_str())
            .is_some_and(|p| p.unattended == *enabled),
        _ => false,
    };
    let mut answer = if matches!(edit, Edit::Write) {
        merge(
            doc.as_table_mut(),
            &req["settings"],
            Some(&req),
            &mut removed,
        )?;
        json!({})
    } else {
        profile(&mut doc, &before, &edit, &mut removed)?
    };
    let text = if unchanged {
        source.to_owned()
    } else {
        super::render(&doc, source)
    };
    let after = parse(&text, Some(&before))?;
    if matches!(edit, Edit::Write)
        && to_json(
            text.parse::<DocumentMut>()
                .map_err(|_| invalid())?
                .as_item(),
        )? != req["settings"]
    {
        return Err(invalid());
    }
    if !matches!(edit, Edit::Allow(..))
        && req["confirm_mqtt_change"] != true
        && mqtt_change(&before, &after)
    {
        return Err(fail(
            "profile_mqtt_enabled",
            "Confirm the change to MQTT-approved profiles.",
        ));
    }
    let changed = original.as_deref() != Some(&text);
    let mut warnings = Vec::new();
    if removed {
        warnings.push("Review comments on removed entries.");
    }
    let mut clear = Vec::new();
    let new_connection = after.mqtt.as_ref().is_some_and(|new| {
        before.mqtt.as_ref().is_none_or(|old| {
            old.host != new.host
                || old.port != new.port
                || old.tls != new.tls
                || old.username != new.username
                || old.device_id != new.device_id
        })
    });
    if new_connection || req["clear_password"] == true {
        for mqtt in before.mqtt.iter().chain(&after.mqtt) {
            let id = mqtt.device_id.as_str();
            if !clear.contains(&id) {
                clear.push(id);
            }
        }
    }
    let mut password_cleared = false;
    if changed || !clear.is_empty() {
        let published = publish(
            path,
            original.as_deref(),
            meta.as_ref(),
            text.as_bytes(),
            true,
            &clear,
        )
        .map_err(storage)?;
        password_cleared = published.password_cleared;
        if !published.verified {
            crate::output::diagnostic(super::UNVERIFIED);
            warnings.push(super::UNVERIFIED);
        }
    }
    if matches!(edit, Edit::Write) {
        answer["changed"] = json!(changed);
        answer["password_cleared"] = json!(password_cleared);
    }
    answer["revision"] = json!(revision(&text));
    let names_only = changed
        && matches!(edit, Edit::Write)
        && runtime_revision(source, &before)
            .is_some_and(|old| Some(old) == runtime_revision(&text, &after));
    answer["restart_required"] = json!((changed && !names_only) || password_cleared);
    answer["warnings"] = json!(warnings);
    Ok(Report::new(
        if names_only && !password_cleared {
            "Configuration saved."
        } else if changed {
            "Configuration saved. Restart the daemon if running."
        } else if password_cleared {
            "Password cleared. Restart the daemon if running."
        } else {
            "Configuration unchanged."
        },
        answer,
    ))
}

fn profile(doc: &mut DocumentMut, cfg: &Config, edit: &Edit, removed: &mut bool) -> Result<Value> {
    let name = match edit {
        Edit::Rename(n, _) | Edit::Delete(n) | Edit::Allow(n, _) => n,
        Edit::Write => unreachable!(),
    };
    let p = cfg
        .profiles
        .get(name.as_str())
        .ok_or_else(|| fail("unknown_profile", "Unknown profile."))?;
    let entries = doc["profiles"].as_table_like_mut().ok_or_else(invalid)?;
    match edit {
        Edit::Rename(_, new) => {
            ProfileName::new(new).map_err(|_| field_error("profiles", "invalid_profile_name"))?;
            if entries.contains_key(new) {
                return Err(fail("profile_exists", "Profile already exists."));
            }
            // Reinsert formatted entries in order, preserving inline and dotted keys too.
            let keys: Vec<_> = entries
                .iter()
                .map(|(k, _)| entries.key(k).unwrap().clone())
                .collect();
            for key in keys {
                let item = entries.remove(key.get()).unwrap();
                let mut next = key.clone();
                if key.get() == name {
                    next = Key::new(new);
                    *next.leaf_decor_mut() = key.leaf_decor().clone();
                    *next.dotted_decor_mut() = key.dotted_decor().clone();
                }
                entries.entry_format(&next).or_insert(item);
            }
            Ok(json!({"profile":new,"previous_profile":name,"unattended":p.unattended}))
        }
        Edit::Delete(_) => {
            entries.remove(name);
            *removed = true;
            Ok(json!({"deleted_profile":name}))
        }
        Edit::Allow(_, enabled) => {
            if p.unattended != *enabled {
                let table = entries
                    .get_mut(name)
                    .and_then(Item::as_table_like_mut)
                    .ok_or_else(invalid)?;
                if let Some(old) = table.get_mut("unattended").and_then(Item::as_value_mut) {
                    update_value(old, &Toml::from(*enabled));
                } else {
                    table.insert("unattended", toml_edit::value(*enabled));
                }
            }
            Ok(json!({"profile":name,"unattended":enabled}))
        }
        Edit::Write => unreachable!(),
    }
}

fn to_json(item: &Item) -> Result<Value> {
    match item {
        Item::Table(t) => object(t),
        Item::ArrayOfTables(a) => a.iter().map(|t| object(t)).collect(),
        Item::Value(v) => scalar(v),
        Item::None => Err(invalid()),
    }
}
fn object(t: &dyn TableLike) -> Result<Value> {
    let mut out = json!({});
    for (key, item) in t.iter() {
        out[key] = to_json(item)?;
    }
    Ok(out)
}
fn scalar(v: &Toml) -> Result<Value> {
    match v {
        Toml::String(s) => Ok(json!(s.value())),
        Toml::Boolean(b) => Ok(json!(b.value())),
        Toml::Integer(n) => Ok(json!(n.value())),
        Toml::InlineTable(t) => object(t),
        Toml::Array(a) => a.iter().map(scalar).collect(),
        _ => Err(invalid()),
    }
}
fn inline(v: &Value) -> Result<Toml> {
    Ok(match v {
        Value::String(s) => Toml::from(s.as_str()),
        Value::Bool(b) => Toml::from(*b),
        Value::Number(n) => Toml::from(n.as_i64().ok_or_else(invalid)?),
        Value::Array(a) => Toml::Array(a.iter().map(inline).collect::<Result<_>>()?),
        Value::Object(o) => {
            let mut t = toml_edit::InlineTable::new();
            for (key, v) in o {
                t.insert(key, inline(v)?);
            }
            Toml::InlineTable(t)
        }
        Value::Null => return Err(invalid()),
    })
}

pub(super) fn capture_inline(
    rows: &mut toml_edit::Array,
    on: toml_edit::ArrayOfTables,
) -> std::result::Result<(), Problem> {
    // Capture already warns about removed entries.
    let mut removed = false;
    to_json(&Item::ArrayOfTables(on))
        .and_then(|v| inline_rows(rows, &v, &mut removed))
        .map_err(|e| e.1)
}

// toml_edit attaches a comment after a comma to the *next* prefix,
// or to the closing bracket. Separate it before moving the original rows.
fn inline_rows(rows: &mut toml_edit::Array, desired: &Value, removed: &mut bool) -> Result<()> {
    fn split(prefix: &str) -> (&str, &str) {
        if let Some((line, _)) = prefix.split_once('\n')
            && line.contains('#')
        {
            return prefix.split_at(line.len());
        }
        ("", prefix)
    }
    let mut previous = std::collections::BTreeMap::new();
    for (i, row) in rows.iter().enumerate() {
        let alias = row
            .as_inline_table()
            .and_then(|t| t.get("display"))
            .and_then(Toml::as_str)
            .ok_or_else(invalid)?;
        let next = rows
            .get(i + 1)
            .and_then(|r| r.decor().prefix())
            .unwrap_or(rows.trailing());
        let trailing = split(next.as_str().unwrap_or_default()).0;
        previous.insert(alias.to_owned(), (row.clone(), i, trailing.to_owned()));
    }
    let tail = split(rows.trailing().as_str().unwrap_or_default())
        .1
        .to_owned();
    rows.clear();
    let mut carry = String::new();
    for row in desired.as_array().ok_or_else(invalid)? {
        // Leave missing or malformed aliases to whole-document validation,
        // which can report the row without echoing any untrusted keys.
        let (mut value, index, trailing) = row["display"]
            .as_str()
            .and_then(|alias| previous.remove(alias))
            .unwrap_or_else(|| {
                (
                    Toml::InlineTable(toml_edit::InlineTable::new()),
                    0,
                    String::new(),
                )
            });
        let prefix = value
            .decor()
            .prefix()
            .and_then(|d| d.as_str())
            .unwrap_or("");
        let prefix = if index == 0 { prefix } else { split(prefix).1 };
        if !carry.is_empty() && !prefix.starts_with('\n') {
            carry.push('\n');
        }
        carry.push_str(prefix);
        value.decor_mut().set_prefix(carry);
        merge(
            value.as_inline_table_mut().ok_or_else(invalid)?,
            row,
            None,
            removed,
        )?;
        rows.push_formatted(value);
        carry = trailing;
    }
    if !carry.is_empty() {
        rows.set_trailing_comma(true);
        if !tail.starts_with('\n') {
            carry.push('\n');
        }
    }
    rows.set_trailing(format!("{carry}{tail}"));
    *removed |= !previous.is_empty();
    Ok(())
}

// Existing entries keep their positions. The optional name lists order new entries.
fn merge(
    table: &mut dyn TableLike,
    desired: &Value,
    request: Option<&Value>,
    removed: &mut bool,
) -> Result<()> {
    let fields = desired.as_object().ok_or_else(invalid)?;
    let deleted: Vec<_> = table
        .iter()
        .filter(|(k, _)| !fields.contains_key(*k))
        .map(|(k, _)| k.to_owned())
        .collect();
    for key in deleted {
        table.remove(&key);
        *removed = true;
    }
    let mut keys: Vec<_> = fields.keys().collect();
    if let Some(order) = request.and_then(Value::as_array) {
        let positions: std::collections::BTreeMap<_, _> = order
            .iter()
            .enumerate()
            .map(|(i, k)| (k.as_str().unwrap(), i))
            .collect();
        keys.sort_by_key(|k| positions.get(k.as_str()).copied().unwrap_or(usize::MAX));
    }
    for k in keys {
        let v = &fields[k];
        let order = request.and_then(|r| match k.as_str() {
            "displays" => r.get("display_order"),
            "profiles" => r.get("profile_order"),
            _ => None,
        });
        if let Some(old) = table.get_mut(k) {
            if to_json(old)? == *v {
                continue;
            }
            if v.as_object().is_some_and(|o| o.is_empty())
                && let Some(t) = old.as_table_mut()
            {
                // An implicit parent vanishes when its last child is deleted.
                t.set_implicit(false);
                t.set_dotted(false);
            }
            if let Some(t) = old.as_table_like_mut() {
                merge(t, v, order, removed)?;
            } else if k == "on"
                && let Some(rows) = old.as_array_mut()
            {
                inline_rows(rows, v, removed)?;
            } else if let Some(rows) = old.as_array_of_tables_mut() {
                let values = v.as_array().ok_or_else(invalid)?;
                let mut previous: Vec<_> = std::mem::take(rows).into_iter().collect();
                let positions: Vec<_> = previous.iter().map(Table::position).collect();
                for (i, row) in values.iter().enumerate() {
                    let pos = previous.iter().position(|t| {
                        t.get("display").and_then(Item::as_str) == row["display"].as_str()
                    });
                    let mut t = pos.map(|i| previous.remove(i)).unwrap_or_default();
                    merge(&mut t, row, None, removed)?;
                    // toml_edit sorts headers by their original document positions.
                    // Move a captured timing with its row, even across a reorder.
                    let position = positions.get(i).copied().flatten();
                    if t.position() != position {
                        t.set_position(position);
                        if let Some(timing) = t.get_mut("timing").and_then(Item::as_table_mut) {
                            timing.set_position(position);
                        }
                    }
                    rows.push(t);
                }
                *removed |= !previous.is_empty();
            } else {
                let target = old.as_value_mut().ok_or_else(invalid)?;
                *removed |= target
                    .as_array()
                    .is_some_and(|a| v.as_array().is_some_and(|b| b.len() < a.len()));
                update_value(target, &inline(v)?);
            }
        } else if v.is_object() {
            let mut t = Table::new();
            merge(&mut t, v, order, removed)?;
            table.insert(k, Item::Table(t));
        } else {
            table.insert(k, Item::Value(inline(v)?));
        }
    }
    Ok(())
}

pub fn test_mqtt() -> Report {
    probe().unwrap_or_else(Failure::report)
}
fn probe() -> Result<Report> {
    use crate::password;
    use std::io::IsTerminal;
    const MAX: usize = 4 * 1024 * 1024;
    let bad = || fail("invalid_input", "Invalid broker test input.");
    // Keep both lines in a single bounded, wiped buffer. Never forward a
    // JSON parser error, even if a secret was pasted into the first line.
    if io::stdin().is_terminal() {
        return Err(bad());
    }
    const LIMIT: usize = MAX + crate::password::MAX + 4; // LF, CRLF and an overflow byte
    let mut input = zeroize::Zeroizing::new(Vec::with_capacity(LIMIT));
    io::stdin()
        .lock()
        .take(LIMIT as u64)
        .read_to_end(&mut input)
        .map_err(|_| bad())?;
    if input.len() == LIMIT {
        return Err(bad());
    }
    let mut lines = input.splitn(2, |b| *b == b'\n');
    let bytes = lines.next().ok_or_else(bad)?;
    if bytes.len() > MAX {
        return Err(bad());
    }
    let req: Value = serde_json::from_slice(bytes).map_err(|_| bad())?;
    if duplicate_keys(bytes, &req)
        || req["schema_version"] != 1
        || !req["mqtt"].is_object()
        || req.as_object().is_none_or(|o| o.len() != 2)
    {
        return Err(bad());
    }
    let mut doc = DocumentMut::new();
    doc["displays"] = Item::Table(Table::new());
    doc["mqtt"] = Item::Value(inline(&req["mqtt"])?);
    let m = parse(&doc.to_string(), None)?.mqtt.ok_or_else(invalid)?;
    let password = match lines.next().filter(|l| !l.is_empty()) {
        Some(line) => {
            let line = line
                .strip_suffix(b"\n")
                .map_or(line, |l| l.strip_suffix(b"\r").unwrap_or(l));
            if m.username.is_none() {
                return Err(field_error("mqtt.username", "invalid_value"));
            }
            Some(
                password::valid(line)
                    .map_err(|_| fail("invalid_password", "Invalid password input."))?
                    .to_owned(),
            )
        }
        None if m.username.is_some() => {
            let unavailable = || {
                Failure(
                    "password_unavailable",
                    error(1, "Cannot read the stored password."),
                    json!({}),
                )
            };
            let rt = crate::runtime::open(false, false).map_err(|_| unavailable())?;
            Some(
                password::load(&rt.dir, &m.device_id)
                    .map_err(|_| unavailable())?
                    .ok_or_else(|| fail("password_missing", "Enter or store an MQTT password."))?,
            )
        }
        None => None,
    };
    password::warn_transport(&m);
    display2mqtt_mqtt::test_broker(
        &m,
        ClientOptions {
            password,
            ..Default::default()
        },
    )
    .map_err(|code| {
        let message = match code {
            "broker_unreachable" => "Cannot reach the MQTT broker.",
            "tls_failed" => "Cannot verify the TLS connection.",
            "client_id_refused" => "The broker refused the client ID.",
            "broker_unavailable" => "The MQTT broker is unavailable.",
            "login_refused" => "The broker refused the login.",
            "subscription_refused" => "The broker refused a required subscription.",
            "broker_timeout" => "The broker did not respond in time.",
            _ => "Unexpected MQTT broker response.",
        };
        Failure(code, error(1, message), json!({}))
    })?;
    Ok(Report::new(
        "MQTT login and subscriptions accepted. Message delivery was not tested. Publish permission is unverified.",
        json!({"reachable":true,"tls":if m.tls{"verified"}else{"disabled"},"login":true,"subscribe":true,"publish":"unverified"}),
    ))
}
