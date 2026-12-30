use crate::Action;
use display2mqtt_core::{Config, PlanError, ProfileName, SessionState, Technology, Topology};
use serde::Serialize;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct State {
    schema_version: u8,
    pub device_id: String,
    pub profile: Option<String>,
    pub transitioning: bool,
    pub active_display_count: usize,
    pub primary_display: Option<String>,
    pub displays: Vec<DisplayState>,
    pub unknown_active_displays: usize,
    pub last_request_id: Option<String>,
    pub ts: u64,
}
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct DisplayState {
    pub id: String,
    pub technology: Option<Technology>,
    pub available: bool,
    pub active: bool,
    pub primary: bool,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub refresh_hz: Option<f64>,
    pub refresh: Option<String>,
    pub hdr_enabled: Option<bool>,
}
impl State {
    pub fn observed(
        c: &Config,
        t: &Topology,
        last: Option<&ProfileName>,
        transitioning: bool,
        last_request_id: Option<&str>,
        ts: u64,
    ) -> Result<Self, PlanError> {
        let mqtt = c
            .mqtt
            .as_ref()
            .ok_or(PlanError::Invalid("missing MQTT settings"))?;
        let resolved = display2mqtt_core::resolve(c, t)?;
        let displays: Vec<_> = c
            .displays
            .keys()
            .map(|alias| {
                let output = resolved
                    .get(alias)
                    .and_then(|key| t.outputs.iter().find(|o| o.key == *key));
                let active = output.and_then(|o| o.active.as_ref());
                let mode = active.map(|a| a.mode);
                DisplayState {
                    id: alias.as_str().into(),
                    technology: output.map(|o| o.identity.technology),
                    available: output.is_some(),
                    active: active.is_some(),
                    primary: active.is_some_and(|a| a.primary),
                    width: mode.map(|m| m.resolution.width),
                    height: mode.map(|m| m.resolution.height),
                    refresh: mode.map(|m| m.refresh.to_string()),
                    refresh_hz: mode.map(|m| {
                        let r = m.refresh;
                        (f64::from(r.numerator()) * 1000.0 / f64::from(r.denominator())).round()
                            / 1000.0
                    }),
                    hdr_enabled: output
                        .filter(|_| active.is_some())
                        .and_then(|o| o.hdr_enabled),
                }
            })
            .collect();
        let active_display_count = t.active().count();
        Ok(Self {
            schema_version: 1,
            device_id: mqtt.device_id.clone(),
            profile: display2mqtt_core::active_profile(c, t, last).map(|p| p.as_str().into()),
            transitioning,
            active_display_count,
            primary_display: displays.iter().find(|d| d.primary).map(|d| d.id.clone()),
            unknown_active_displays: active_display_count
                - displays.iter().filter(|d| d.active).count(),
            displays,
            last_request_id: last_request_id.map(str::to_owned),
            ts,
        })
    }
    pub fn changed_since(&self, previous: &Self) -> bool {
        self.device_id != previous.device_id
            || self.profile != previous.profile
            || self.transitioning != previous.transitioning
            || self.active_display_count != previous.active_display_count
            || self.primary_display != previous.primary_display
            || self.displays != previous.displays
            || self.unknown_active_displays != previous.unknown_active_displays
            || self.last_request_id != previous.last_request_id
    }
}
#[derive(Serialize)]
pub struct Diagnostics<'a> {
    schema_version: u8,
    version: String,
    session: &'static str,
    profiles: Vec<&'a str>,
    allow_restore: bool,
    discovery: bool,
    last_transition_ms: Option<u64>,
    last_error: Option<ErrorCode>,
    last_error_ts: Option<u64>,
    ts: u64,
}
impl<'a> Diagnostics<'a> {
    pub fn new(
        config: &'a Config,
        version: &str,
        session: SessionState,
        last_transition_ms: Option<u64>,
        error: Option<(ErrorCode, u64)>,
        ts: u64,
    ) -> Self {
        Self {
            schema_version: 1,
            version: version.into(),
            session: match session {
                SessionState::Console => "console",
                SessionState::Remote => "remote",
                SessionState::Disconnected => "disconnected",
                SessionState::Unknown => "unknown",
            },
            profiles: crate::command::approved_profiles(config),
            allow_restore: config.mqtt.as_ref().is_some_and(|m| m.allow_restore),
            discovery: config.mqtt.as_ref().is_some_and(|m| m.discovery.enabled),
            last_transition_ms,
            last_error: error.map(|e| e.0),
            last_error_ts: error.map(|e| e.1),
            ts,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidCommand,
    PayloadTooLarge,
    RetainedCommand,
    Stale,
    UnknownProfile,
    ProfileNotAllowed,
    ActionNotAllowed,
    Superseded,
    Cancelled,
    DisplayMissing,
    DisplayAmbiguous,
    UnexpectedDisplay,
    SessionUnavailable,
    ValidationFailed,
    RolledBack,
    RecoveryFailed,
    Busy,
    Internal,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommandError {
    pub code: ErrorCode,
    pub message: &'static str,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommandResult {
    pub(crate) schema_version: u8,
    pub request_id: Option<String>,
    pub action: Option<Action>,
    pub success: bool,
    pub changed: bool,
    pub requested_profile: Option<String>,
    pub actual_profile: Option<String>,
    pub duration_ms: u64,
    pub error: Option<CommandError>,
    pub ts: u64,
}
impl From<ErrorCode> for CommandError {
    fn from(code: ErrorCode) -> Self {
        use ErrorCode::*;
        let message = match code {
            InvalidCommand => "Invalid command",
            PayloadTooLarge => "Payload exceeds the topic limit",
            RetainedCommand => "Retained commands are refused",
            Stale => "Command is too old",
            UnknownProfile => "Unknown profile",
            ProfileNotAllowed => "Profile is not approved for unattended use",
            ActionNotAllowed => "Action is disabled",
            Cancelled => "Cancelled before execution",
            Superseded => "Replaced by a newer request",
            DisplayMissing => "A required display is missing",
            DisplayAmbiguous => "Display identity is ambiguous",
            UnexpectedDisplay => "Unexpected active display",
            SessionUnavailable => "Interactive console unavailable",
            ValidationFailed => "Display configuration refused",
            RolledBack => "Previous configuration restored after failure",
            RecoveryFailed => "Recovery failed after display change",
            Busy => "Display lock busy",
            Internal => "Internal error",
        };
        Self { code, message }
    }
}
