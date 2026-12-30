use crate::RefreshRate;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Technology {
    DisplayPort,
    Hdmi,
    Dvi,
    Vga,
    Internal,
    Other,
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputIdentity {
    pub technology: Technology,
    pub hardware_id: Option<String>,
    pub friendly_name: Option<String>,
    pub device_path: Option<String>,
    pub adapter_path: Option<String>,
    pub connector_instance: Option<u32>,
}
impl std::fmt::Debug for OutputIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutputIdentity")
            .field("technology", &self.technology)
            .field("hardware_id", &self.hardware_id)
            .field("friendly_name", &self.friendly_name)
            .field("connector_instance", &self.connector_instance)
            .finish_non_exhaustive()
    }
}

/// Valid for one enumeration only. Backend code alone interprets the pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OutputKey(i64, u32);
impl OutputKey {
    pub fn new(adapter: i64, target: u32) -> Self {
        Self(adapter, target)
    }
    pub fn backend_parts(self) -> (i64, u32) {
        (self.0, self.1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolution {
    pub width: u32,
    pub height: u32,
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    pub x: i32,
    pub y: i32,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayMode {
    pub resolution: Resolution,
    pub refresh: RefreshRate,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rotation {
    #[default]
    Identity,
    Clockwise90,
    Clockwise180,
    Clockwise270,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scaling {
    #[default]
    Preferred,
    Identity,
    Centered,
    Stretched,
    AspectRatio,
    /// Driver-defined. The private parameters are unavailable.
    Custom,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PixelFormat {
    Indexed8,
    Rgb16,
    Rgb24,
    #[default]
    Rgb32,
    Other,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preferences {
    pub rotation: Rotation,
    pub scaling: Scaling,
    pub pixel_format: PixelFormat,
}

/// Backend-defined payload with a version prefix, e.g. v1:...
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Timing(String);
impl Timing {
    const CUSTOM: &'static str = "v2:custom:";

    pub fn custom_scaling(&self) -> bool {
        self.0.starts_with(Self::CUSTOM)
    }

    fn for_snapshot(mut self) -> Self {
        if self.custom_scaling() {
            self.0.replace_range(..Self::CUSTOM.len(), "v1:");
        }
        self
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl TryFrom<String> for Timing {
    type Error = &'static str;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        if s.split_once(':').is_some_and(|(v, data)| {
            !data.is_empty()
                && v.strip_prefix('v')
                    .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|n| n.parse::<u32>().ok())
                    .is_some_and(|n| n > 0)
        }) {
            Ok(Self(s))
        } else {
            Err("use a versioned capture such as v1:payload")
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "StoredState", from = "StoredState")]
pub struct ActiveState {
    pub mode: DisplayMode,
    pub position: Position,
    pub primary: bool,
    /// Live outputs always report Some. A plan for an inactive output can
    /// leave this unknown so the backend uses its capture or driver defaults.
    pub preferences: Option<Preferences>,
    pub timing: Option<Timing>,
}
impl ActiveState {
    /// Only a profile carries scaling evidence in the timing itself.
    pub fn profile_timing(&self) -> Option<Timing> {
        let mut timing = self.timing.clone()?;
        if self.reports_custom() && timing.0.starts_with("v1:") {
            timing.0.replace_range(.."v1:".len(), Timing::CUSTOM);
        }
        Some(timing)
    }

    pub fn reports_custom(&self) -> bool {
        self.preferences
            .is_some_and(|p| p.scaling == Scaling::Custom)
    }
}

// Older guards ignore extra ActiveState fields, but quarantine unknown enum
// variants and cannot apply a v2 timing. A warning hint must never change
// the timing or make an otherwise usable recovery record unreadable.
#[derive(Serialize, Deserialize)]
struct StoredState {
    mode: DisplayMode,
    position: Position,
    primary: bool,
    preferences: Option<Preferences>,
    timing: Option<Timing>,
    #[serde(
        default,
        deserialize_with = "scaling_hint",
        skip_serializing_if = "std::ops::Not::not"
    )]
    custom_scaling: bool,
}

fn scaling_hint<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    // Skip arbitrary JSON without trying to represent a number or a nested
    // structure that an older reader would simply ignore.
    Ok(Box::<serde_json::value::RawValue>::deserialize(d)?.get() == "true")
}

impl From<ActiveState> for StoredState {
    fn from(mut a: ActiveState) -> Self {
        let custom_scaling = a.reports_custom();
        if let Some(p) = &mut a.preferences
            && custom_scaling
        {
            p.scaling = Scaling::Preferred;
        }
        Self {
            mode: a.mode,
            position: a.position,
            primary: a.primary,
            preferences: a.preferences,
            timing: a.timing.map(Timing::for_snapshot),
            custom_scaling,
        }
    }
}

impl From<StoredState> for ActiveState {
    fn from(mut a: StoredState) -> Self {
        if a.custom_scaling
            && let Some(p) = &mut a.preferences
            && p.scaling == Scaling::Preferred
        {
            p.scaling = Scaling::Custom;
        }
        Self {
            mode: a.mode,
            position: a.position,
            primary: a.primary,
            preferences: a.preferences,
            timing: a.timing.map(Timing::for_snapshot),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub key: OutputKey,
    pub identity: OutputIdentity,
    pub active: Option<ActiveState>,
    pub hdr_enabled: Option<bool>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Topology {
    pub outputs: Vec<Output>,
}
impl Topology {
    pub fn active(&self) -> impl Iterator<Item = (&Output, &ActiveState)> + Clone {
        self.outputs
            .iter()
            .filter_map(|o| Some((o, o.active.as_ref()?)))
    }
    pub fn has_clone(&self) -> bool {
        let mut active = self.active();
        while let Some((_, a)) = active.next() {
            if active
                .clone()
                .any(|(_, b)| a.position == b.position && a.mode.resolution == b.mode.resolution)
            {
                return true;
            }
        }
        false
    }
}

pub(crate) fn overlaps(a: Position, ar: Resolution, b: Position, br: Resolution) -> bool {
    let x = i64::from(b.x) - i64::from(a.x);
    let y = i64::from(b.y) - i64::from(a.y);
    x < i64::from(ar.width)
        && x > -i64::from(br.width)
        && y < i64::from(ar.height)
        && y > -i64::from(br.height)
}
