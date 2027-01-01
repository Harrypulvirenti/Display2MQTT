use crate::*;
use indexmap::IndexMap;
use serde::{Deserialize, de::DeserializeOwned};
use std::{borrow::Borrow, collections::HashSet, fmt};
use toml::{Table, Value};

macro_rules! name {
    ($t:ident, $valid:expr, $message:literal) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $t(String);
        impl $t {
            pub fn new(s: &str) -> Result<Self, ConfigError> {
                if !(1..=64).contains(&s.len()) || !($valid)(s) {
                    return Err(ConfigError($message.into()));
                }
                Ok(Self(s.into()))
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
        impl Borrow<str> for $t {
            fn borrow(&self) -> &str {
                self.as_str()
            }
        }
    };
}
name!(
    Alias,
    |s: &str| s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
    "alias requires 1-64 ASCII letters, digits, underscores or hyphens"
);
name!(
    ProfileName,
    |s: &str| s.trim() == s && !s.chars().any(char::is_control),
    "profile requires 1-64 bytes without controls or surrounding whitespace"
);

fn valid_display_name(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.trim() == s
        && !s.contains("  ")
        && s.chars().all(|c| {
            // Some invisible fillers and combining marks are alphabetic. Rust
            // escapes these even when is_alphanumeric accepts them.
            " -_.,()+'/&".contains(c) || c.is_alphanumeric() && c.escape_debug().next() == Some(c)
        })
}

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayRule {
    pub technology: Option<Technology>,
    pub hardware_id: Option<String>,
    pub connector_instance: Option<u32>,
    pub device_path: Option<String>,
}
impl std::fmt::Debug for DisplayRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DisplayRule")
            .field("technology", &self.technology)
            .field("hardware_id", &self.hardware_id)
            .field("connector_instance", &self.connector_instance)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum OtherDisplays {
    #[default]
    Refuse,
    Keep,
    Off,
}
#[derive(Debug, Clone)]
pub struct ProfileOutput {
    pub display: Alias,
    pub primary: bool,
    pub mode: DisplayMode,
    pub position: Option<Position>,
    pub timing: Option<(DisplayMode, Timing)>,
}
#[derive(Debug, Clone)]
pub struct Profile {
    pub display_name: Option<String>,
    pub on: Vec<ProfileOutput>,
    pub off: Vec<Alias>,
    pub unattended: bool,
    pub other_displays: OtherDisplays,
}
#[derive(Debug, Clone)]
pub struct Config {
    pub displays: IndexMap<Alias, DisplayRule>,
    pub profiles: IndexMap<ProfileName, Profile>,
    pub mqtt: Option<MqttSettings>,
}
#[derive(Debug, Clone)]
pub struct MqttSettings {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub username: Option<String>,
    pub device_id: String,
    pub topic_prefix: String,
    pub allow_restore: bool,
    pub max_command_age_s: u64,
    pub discovery: DiscoverySettings,
}
#[derive(Debug, Clone)]
pub struct DiscoverySettings {
    pub enabled: bool,
    pub prefix: String,
    pub birth_topic: Option<String>,
}

#[derive(Debug)]
pub struct ConfigError(pub String);
impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ConfigError {}

// Never forward a parser diagnostic. It can contain the entire input line.
struct Section<'a> {
    path: String,
    table: &'a Table,
}
impl<'a> Section<'a> {
    fn error(&self, key: &str, help: &str) -> ConfigError {
        ConfigError(format!("{}{key}: {help}", self.path))
    }
    fn check(&self, keys: &[&str]) -> Result<(), ConfigError> {
        if self.table.contains_key("password") {
            return Err(self.error(
                "password",
                "remove this key and use Windows Credential Manager",
            ));
        }
        for k in self.table.keys() {
            if !keys.contains(&k.as_str()) {
                return Err(
                    self.error(k, &format!("remove unknown key or use {}", keys.join(", ")))
                );
            }
        }
        Ok(())
    }
    fn optional<T: DeserializeOwned>(
        &self,
        key: &str,
        help: &str,
    ) -> Result<Option<T>, ConfigError> {
        self.table
            .get(key)
            .map(|v| v.clone().try_into().map_err(|_| self.error(key, help)))
            .transpose()
    }
    fn get<T: DeserializeOwned>(&self, key: &str, help: &str) -> Result<T, ConfigError> {
        self.optional(key, help)?
            .ok_or_else(|| self.error(key, help))
    }
    fn text(&self, key: &str) -> Result<String, ConfigError> {
        let s: String = self.get(key, "provide a quoted string")?;
        if s.trim().is_empty() {
            return Err(self.error(key, "provide a nonempty string"));
        }
        Ok(s)
    }
    fn flag(&self, key: &str) -> Result<bool, ConfigError> {
        Ok(self.optional(key, "use true or false")?.unwrap_or(false))
    }
    fn child(&self, key: &str) -> Result<Section<'a>, ConfigError> {
        let table = self
            .table
            .get(key)
            .and_then(Value::as_table)
            .ok_or_else(|| self.error(key, "provide a table"))?;
        Ok(Section {
            path: format!("{}{key}.", self.path),
            table,
        })
    }
    fn mode(&self) -> Result<DisplayMode, ConfigError> {
        let res = self.text("resolution")?;
        let dimension = |s: &str| {
            s.parse::<u32>()
                .ok()
                .filter(|n| *n > 0 && s.bytes().all(|b| b.is_ascii_digit()))
        };
        let resolution = res
            .split_once('x')
            .and_then(|(w, h)| {
                Some(Resolution {
                    width: dimension(w)?,
                    height: dimension(h)?,
                })
            })
            .ok_or_else(|| self.error("resolution", "use positive WIDTHxHEIGHT, e.g. 1920x1080"))?;
        let refresh = self.text("refresh")?.parse().map_err(|_| {
            self.error(
                "refresh",
                "use a positive rate such as 144, 59.94 or 60000/1001",
            )
        })?;
        Ok(DisplayMode {
            resolution,
            refresh,
        })
    }
    fn output(&self) -> Result<ProfileOutput, ConfigError> {
        self.check(&[
            "display",
            "primary",
            "resolution",
            "refresh",
            "position",
            "timing",
        ])?;
        let timing = if self.table.contains_key("timing") {
            let t = self.child("timing")?;
            t.check(&["resolution", "refresh", "value"])?;
            Some((
                t.mode()?,
                t.get("value", "use the versioned value from capture")?,
            ))
        } else {
            None
        };
        Ok(ProfileOutput {
            display: Alias::new(&self.text("display")?)?,
            primary: self.flag("primary")?,
            mode: self.mode()?,
            position: self
                .optional::<[i32; 2]>("position", "use [x, y]")?
                .map(|[x, y]| Position { x, y }),
            timing,
        })
    }
    fn profile(&self, displays: &IndexMap<Alias, DisplayRule>) -> Result<Profile, ConfigError> {
        self.check(&["on", "off", "unattended", "other_displays", "display_name"])?;
        let display_name = self.optional::<String>("display_name", "use a readable name")?;
        if display_name
            .as_deref()
            .is_some_and(|s| !valid_display_name(s))
        {
            return Err(self.error(
                "display_name",
                "use 1-64 bytes with single internal spaces and permitted characters",
            ));
        }
        let entries = self
            .table
            .get("on")
            .and_then(Value::as_array)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| self.error("on", "provide at least one output table"))?;
        let mut seen = HashSet::new();
        let mut on = vec![];
        for (i, v) in entries.iter().enumerate() {
            let entry = Section {
                path: format!("{}on[{i}].", self.path),
                table: v
                    .as_table()
                    .ok_or_else(|| self.error("on", "use an array of tables"))?,
            };
            let output = entry.output()?;
            if !displays.contains_key(&output.display) || !seen.insert(output.display.clone()) {
                return Err(entry.error("display", "use an existing alias exactly once"));
            }
            on.push(output);
        }
        let mut off = vec![];
        for s in self
            .optional::<Vec<String>>("off", "use an array of aliases")?
            .unwrap_or_default()
        {
            let alias = Alias::new(&s)?;
            if !displays.contains_key(&alias) || !seen.insert(alias.clone()) {
                return Err(self.error("off", "use configured aliases once, excluding those in on"));
            }
            off.push(alias);
        }
        let profile = Profile {
            display_name,
            on,
            off,
            unattended: self.flag("unattended")?,
            other_displays: self
                .optional("other_displays", "use refuse, keep or off")?
                .unwrap_or_default(),
        };
        profile.layout().map_err(|e| self.error("on", e))?;
        Ok(profile)
    }
    fn mqtt(&self) -> Result<MqttSettings, ConfigError> {
        self.check(&[
            "host",
            "port",
            "tls",
            "username",
            "device_id",
            "topic_prefix",
            "allow_restore",
            "max_command_age_s",
            "discovery",
        ])?;
        let empty = Table::new();
        let d = if self.table.contains_key("discovery") {
            self.child("discovery")?
        } else {
            Section {
                path: "mqtt.discovery.".into(),
                table: &empty,
            }
        };
        d.check(&["enabled", "prefix", "birth_topic"])?;
        let prefix = d
            .optional("prefix", "use a string")?
            .unwrap_or_else(|| "homeassistant".to_owned());
        let discovery = DiscoverySettings {
            enabled: d.flag("enabled")?,
            birth_topic: d.optional("birth_topic", "use a string")?,
            prefix,
        };
        let tls = self.flag("tls")?;
        let port =
            self.optional("port", "use 1 to 65535")?
                .unwrap_or(if tls { 8883 } else { 1883 });
        if port == 0 {
            return Err(self.error("port", "use 1 to 65535"));
        }
        let host = self.text("host")?;
        if !valid_host(&host) {
            return Err(self.error("host", "use only a host name, IPv4 or IPv6 address"));
        }
        let username = self.optional("username", "use a string")?;
        if username.as_deref() == Some("") {
            return Err(self.error(
                "username",
                "enter a user name or omit it for anonymous access",
            ));
        }
        Ok(MqttSettings {
            host,
            port,
            tls,
            username,
            device_id: self.text("device_id")?,
            topic_prefix: self
                .optional("topic_prefix", "use a string")?
                .unwrap_or_else(|| "display2mqtt".into()),
            allow_restore: self.flag("allow_restore")?,
            max_command_age_s: self
                .optional("max_command_age_s", "use nonnegative seconds")?
                .unwrap_or(30),
            discovery,
        })
    }
}
fn valid_host(host: &str) -> bool {
    if host.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    let name = host.strip_suffix('.').unwrap_or(host);
    if name.len() > 253
        || (name.contains('.') && name.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
    {
        return false;
    }
    name.split('.').all(|label| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

pub const TOO_MANY_APPROVED_PROFILES: &str =
    "Approve at most 128 profiles for MQTT. Set unattended = false on the others.";

impl Config {
    pub fn parse(input: &str) -> Result<Self, ConfigError> {
        let table = toml::from_str::<Table>(input).map_err(|e| {
            let offset = e.span().map_or(0, |s| s.start);
            let line = input.bytes().take(offset).filter(|b| *b == b'\n').count() + 1;
            ConfigError(format!("line {line}: check TOML syntax and duplicate keys"))
        })?;
        let root = Section {
            path: String::new(),
            table: &table,
        };
        root.check(&["displays", "profiles", "mqtt"])?;
        let mqtt = if table.contains_key("mqtt") {
            Some(root.child("mqtt")?.mqtt()?)
        } else {
            None
        };
        let mut displays = IndexMap::new();
        let rules = root.child("displays")?;
        for key in rules.table.keys() {
            let r = rules.child(key)?;
            r.check(&[
                "technology",
                "hardware_id",
                "connector_instance",
                "device_path",
            ])?;
            let rule = DisplayRule {
                technology: r.optional(
                    "technology",
                    "use displayport, hdmi, dvi, vga, internal, other or unknown",
                )?,
                hardware_id: r.optional("hardware_id", "use a string")?,
                connector_instance: r
                    .optional("connector_instance", "use a nonnegative integer")?,
                device_path: r.optional("device_path", "use a string")?,
            };
            if rule.technology.is_none()
                && rule.hardware_id.is_none()
                && rule.connector_instance.is_none()
                && rule.device_path.is_none()
            {
                return Err(r.error("technology", "specify at least one matching field"));
            }
            displays.insert(Alias::new(key)?, rule);
        }
        let mut profiles = IndexMap::new();
        if table.contains_key("profiles") {
            let entries = root.child("profiles")?;
            // Reserve every key, including legacy keys differing only in case.
            let mut owners = std::collections::HashMap::new();
            for key in entries.table.keys() {
                owners
                    .entry(key.to_lowercase())
                    .and_modify(|owner| *owner = None)
                    .or_insert(Some(key));
            }
            for key in entries.table.keys() {
                let profile = entries.child(key)?.profile(&displays)?;
                if let Some(label) = &profile.display_name
                    && owners
                        .insert(label.to_lowercase(), Some(key))
                        .is_some_and(|owner| owner != Some(key))
                {
                    return Err(entries
                        .child(key)?
                        .error("display_name", "choose a unique name"));
                }
                profiles.insert(ProfileName::new(key)?, profile);
            }
        }
        if profiles.values().filter(|p| p.unattended).count() > 128 {
            return Err(ConfigError(TOO_MANY_APPROVED_PROFILES.into()));
        }
        Ok(Self {
            displays,
            profiles,
            mqtt,
        })
    }
}

impl Profile {
    pub(crate) fn layout(&self) -> Result<Vec<Position>, &'static str> {
        let mut x = 0i64;
        let mut positions = vec![];
        let mut primary = None;
        for out in &self.on {
            let p = match out.position {
                Some(p) => p,
                None => Position {
                    x: x.try_into().map_err(|_| "set position within range")?,
                    y: 0,
                },
            };
            x = i64::from(p.x) + i64::from(out.mode.resolution.width);
            for (prev, pos) in self.on.iter().zip(&positions) {
                if overlaps(p, out.mode.resolution, *pos, prev.mode.resolution) {
                    return Err("desktops overlap, set position explicitly");
                }
            }
            if out.primary && primary.replace(p).is_some() {
                return Err("set primary = true exactly once");
            }
            positions.push(p);
        }
        let origin = primary.ok_or("set primary = true exactly once")?;
        if positions
            .iter()
            .any(|p| p.x.checked_sub(origin.x).is_none() || p.y.checked_sub(origin.y).is_none())
        {
            return Err("set position within range relative to the primary");
        }
        Ok(positions)
    }
}
