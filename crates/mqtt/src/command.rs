use crate::{CommandResult, ErrorCode};
use display2mqtt_core::{Config, Profile};
use serde::{
    Deserialize, Serialize,
    de::{MapAccess, Visitor},
};
use serde_json::value::RawValue;
use std::{collections::BTreeSet, fmt};

fn approved(profile: &Profile) -> bool {
    profile.unattended
}

pub(crate) fn approved_profiles(config: &Config) -> Vec<&str> {
    config
        .profiles
        .iter()
        .filter(|(_, profile)| approved(profile))
        .map(|(name, _)| name.as_str())
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Apply,
    Restore,
    Status,
}
#[derive(Debug, Clone, Copy)]
pub enum Input {
    Json,
    Profile,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub action: Action,
    pub request_id: String,
    pub profile: Option<String>,
    pub issued_at: Option<u64>,
}

// Keep correlation separate from validation. Invalid fields must not cause
// an otherwise usable request_id to disappear from a rejection.
#[derive(Default)]
pub(crate) struct Envelope {
    pub id: Option<String>,
    pub action: Option<Action>,
    profile: Option<String>,
    issued_at: Option<u64>,
    invalid: bool,
}

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

// Deserialize a map directly. A JSON Value alone loses duplicate keys,
// including conflicting IDs that could accidentally replay an old result.
impl<'de> Deserialize<'de> for Envelope {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Object;
        impl<'de> Visitor<'de> for Object {
            type Value = Envelope;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("command object")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Envelope, M::Error> {
                let mut e = Envelope::default();
                let mut seen = BTreeSet::new();
                // Borrow each bounded JSON fragment. A bad scalar or a deep
                // container must not prevent reading the next field.
                while let Some((key, raw)) = map.next_entry::<String, &RawValue>()? {
                    if !seen.insert(key.clone()) {
                        e.invalid = true;
                        match key.as_str() {
                            "request_id" => e.id = None,
                            "action" => e.action = None,
                            _ => {}
                        }
                        continue;
                    }
                    let text = || serde_json::from_str::<String>(raw.get()).ok();
                    match key.as_str() {
                        "request_id" => e.id = text().filter(|s| valid_id(s)),
                        "action" => {
                            e.action = match text().as_deref() {
                                Some("apply") => Some(Action::Apply),
                                Some("restore") => Some(Action::Restore),
                                Some("status") => Some(Action::Status),
                                _ => None,
                            }
                        }
                        "profile" => {
                            e.profile = text();
                            e.invalid |= e.profile.is_none();
                        }
                        "issued_at" => {
                            e.issued_at = serde_json::from_str(raw.get()).ok();
                            e.invalid |= e.issued_at.is_none();
                        }
                        _ => e.invalid = true,
                    }
                }
                Ok(e)
            }
        }
        d.deserialize_map(Object)
    }
}

impl Envelope {
    pub fn parse(input: Input, bytes: &[u8], generate: &mut impl FnMut() -> String) -> Self {
        if matches!(input, Input::Profile) {
            return Self {
                id: Some(generate()).filter(|s| valid_id(s)),
                action: Some(Action::Apply),
                profile: std::str::from_utf8(bytes).ok().map(str::to_owned),
                ..Self::default()
            };
        }
        serde_json::from_slice(bytes).unwrap_or_default()
    }

    pub fn validate(&self, c: &Config, now: u64) -> Result<Command, ErrorCode> {
        use ErrorCode::*;
        let action = self.action.ok_or(InvalidCommand)?;
        let id = self.id.as_ref().ok_or(InvalidCommand)?;
        if self.invalid
            || (action == Action::Apply) != self.profile.is_some()
            || self.profile.as_deref() == Some("")
        {
            return Err(InvalidCommand);
        }
        let m = c.mqtt.as_ref().ok_or(Internal)?;
        let cmd = Command {
            action,
            request_id: id.clone(),
            profile: self.profile.clone(),
            issued_at: self.issued_at,
        };
        if cmd.stale(now, m.max_command_age_s) {
            return Err(Stale);
        }
        if action == Action::Restore && !m.allow_restore {
            return Err(ActionNotAllowed);
        }
        if let Some(name) = &self.profile
            && !approved(c.profiles.get(name.as_str()).ok_or(UnknownProfile)?)
        {
            return Err(ProfileNotAllowed);
        }
        Ok(cmd)
    }

    pub fn reject(self, code: ErrorCode, actual: Option<&str>, ts: u64) -> CommandResult {
        CommandResult {
            schema_version: 1,
            request_id: self.id,
            action: self.action,
            success: false,
            changed: false,
            requested_profile: None,
            actual_profile: actual.map(str::to_owned),
            duration_ms: 0,
            error: Some(code.into()),
            ts,
        }
    }
}
impl Command {
    pub(crate) fn stale(&self, now: u64, max_age_s: u64) -> bool {
        self.issued_at
            .is_some_and(|ts| now.saturating_sub(ts) > max_age_s.saturating_mul(1000))
    }

    pub(crate) fn result(
        &self,
        outcome: Result<bool, ErrorCode>,
        actual: Option<&str>,
        duration_ms: u64,
        ts: u64,
    ) -> CommandResult {
        CommandResult {
            schema_version: 1,
            request_id: Some(self.request_id.clone()),
            action: Some(self.action),
            success: outcome.is_ok(),
            changed: outcome.unwrap_or(false),
            requested_profile: self.profile.clone(),
            actual_profile: actual.map(str::to_owned),
            duration_ms,
            error: outcome.err().map(Into::into),
            ts,
        }
    }
}
