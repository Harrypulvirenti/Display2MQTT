use crate::*;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fmt};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    UnknownProfile,
    Missing(Alias),
    Ambiguous {
        alias: Alias,
        candidates: Vec<OutputKey>,
        field: &'static str,
    },
    DoubleMatch(Alias, Alias),
    Unexpected(OutputKey),
    Clone,
    Invalid(&'static str),
    SnapshotUnidentified,
    SnapshotMissing,
    SnapshotAmbiguous,
}
impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownProfile => f.write_str("unknown profile"),
            Self::Missing(a) => write!(f, "missing display {}", a.as_str()),
            Self::Ambiguous {
                alias,
                candidates,
                field,
            } => write!(
                f,
                "ambiguous display {}: {candidates:?}, check {field}",
                alias.as_str()
            ),
            Self::DoubleMatch(a, b) => {
                write!(f, "{} and {} match the same output", a.as_str(), b.as_str())
            }
            Self::Unexpected(k) => write!(f, "unexpected active output {k:?}"),
            Self::Clone => {
                f.write_str("cloned displays are unsupported, extend the desktop and set position")
            }
            Self::Invalid(s) => f.write_str(s),
            Self::SnapshotUnidentified => {
                f.write_str("cannot restore a display identified only by technology")
            }
            Self::SnapshotMissing => f.write_str("saved display missing"),
            Self::SnapshotAmbiguous => {
                f.write_str("The display cannot be told apart from another output.")
            }
        }
    }
}
impl std::error::Error for PlanError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedOutput {
    pub key: OutputKey,
    pub identity: OutputIdentity,
    pub state: ActiveState,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    outputs: Vec<PlannedOutput>,
    known: Vec<OutputIdentity>,
}
impl Plan {
    pub(crate) fn lost_custom(&self, after: &Topology) -> bool {
        self.outputs
            .iter()
            .any(|o| lost_custom(&o.identity, &o.state, after))
    }

    pub fn outputs(&self) -> &[PlannedOutput] {
        &self.outputs
    }
    pub fn new(outputs: Vec<PlannedOutput>, source: &Topology) -> Result<Self, PlanError> {
        let known = source.outputs.iter().map(|o| o.identity.clone()).collect();
        Self::with_known(outputs, source, known)
    }

    // Resolving a snapshot may update keys, but must never expand the set
    // of displays that a restore is allowed to switch off.
    fn with_known(
        outputs: Vec<PlannedOutput>,
        source: &Topology,
        known: Vec<OutputIdentity>,
    ) -> Result<Self, PlanError> {
        check_source(source)?;
        let mut keys = HashSet::new();
        if outputs.iter().any(|o| !keys.insert(o.key)) {
            return Err(PlanError::Invalid("duplicate output key"));
        }
        check_layout(&outputs.iter().map(|o| &o.state).collect::<Vec<_>>())?;
        let plan = Self { outputs, known };
        plan.check_current(source)
            .map_err(|_| PlanError::Invalid("plan does not match the source topology"))?;
        Ok(plan)
    }

    /// Check the live read immediately before apply. Desired keys cannot be
    /// rebound here because the backend will use those exact keys.
    pub fn check_current(&self, live: &Topology) -> Result<(), BackendErrorKind> {
        let changed = BackendErrorKind::TopologyChanged;
        check_source(live).map_err(|_| changed)?;
        check_known(self.known.iter(), live).map_err(|_| changed)?;
        for wanted in &self.outputs {
            let current = rebind(&wanted.identity, live).map_err(|_| changed)?;
            if current.key != wanted.key {
                return Err(changed);
            }
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanDecision {
    NoChange,
    Apply(Plan),
}

impl DisplayRule {
    fn matches(&self, id: &OutputIdentity) -> bool {
        self.technology.is_none_or(|v| id.technology == v)
            && self
                .hardware_id
                .as_ref()
                .is_none_or(|v| id.hardware_id.as_ref() == Some(v))
            && self
                .connector_instance
                .is_none_or(|v| id.connector_instance == Some(v))
            && self
                .device_path
                .as_ref()
                .is_none_or(|v| id.device_path.as_ref() == Some(v))
    }
}
pub type ResolvedDisplays = IndexMap<Alias, OutputKey>;
/// Absent aliases have no entry. Only the profile knows which ones are required.
pub fn resolve(config: &Config, t: &Topology) -> Result<ResolvedDisplays, PlanError> {
    let mut resolved = IndexMap::new();
    for (alias, rule) in &config.displays {
        let matches: Vec<_> = t
            .outputs
            .iter()
            .filter(|o| rule.matches(&o.identity))
            .collect();
        match matches.as_slice() {
            [] => continue,
            [o] => {
                if let Some((first, _)) = resolved.iter().find(|(_, k)| **k == o.key) {
                    return Err(PlanError::DoubleMatch(Alias::clone(first), alias.clone()));
                }
                resolved.insert(alias.clone(), o.key);
            }
            _ => {
                let unique = |field: fn(&OutputIdentity) -> Option<String>| {
                    let values: HashSet<_> =
                        matches.iter().filter_map(|o| field(&o.identity)).collect();
                    values.len() == matches.len()
                };
                let field = if unique(|i| Some(format!("{:?}", i.technology))) {
                    "technology"
                } else if unique(|i| i.hardware_id.clone()) {
                    "hardware_id"
                } else if unique(|i| i.connector_instance.map(|v| v.to_string())) {
                    "connector_instance"
                } else if unique(|i| i.device_path.clone()) {
                    "device_path"
                } else {
                    "no distinguishing field"
                };
                return Err(PlanError::Ambiguous {
                    alias: alias.clone(),
                    candidates: matches.iter().map(|o| o.key).collect(),
                    field,
                });
            }
        }
    }
    Ok(resolved)
}
pub(crate) fn check_layout(states: &[&ActiveState]) -> Result<(), PlanError> {
    if states.is_empty() {
        return Err(PlanError::Invalid("activate at least one display"));
    }
    if states.iter().filter(|a| a.primary).count() != 1 {
        return Err(PlanError::Invalid("choose exactly one primary"));
    }
    for (i, a) in states.iter().enumerate() {
        if a.primary && a.position != Position::default() {
            return Err(PlanError::Invalid("set primary position to [0, 0]"));
        }
        if a.mode.resolution.width == 0 || a.mode.resolution.height == 0 {
            return Err(PlanError::Invalid("choose a positive resolution"));
        }
        for b in &states[..i] {
            if a.position == b.position && a.mode.resolution == b.mode.resolution {
                return Err(PlanError::Clone);
            }
            if overlaps(a.position, a.mode.resolution, b.position, b.mode.resolution) {
                return Err(PlanError::Invalid(
                    "desktops overlap, set position explicitly",
                ));
            }
        }
    }
    Ok(())
}

fn check_source(t: &Topology) -> Result<(), PlanError> {
    if t.has_clone() {
        return Err(PlanError::Clone);
    }
    let mut keys = HashSet::new();
    if !t.outputs.iter().all(|o| keys.insert(o.key)) {
        return Err(PlanError::Invalid("duplicate topology key"));
    }
    Ok(())
}

pub fn plan(c: &Config, name: &ProfileName, t: &Topology) -> Result<PlanDecision, PlanError> {
    let plan = profile_plan(c, name, t)?;
    Ok(if compare(&plan, t).is_ok() {
        PlanDecision::NoChange
    } else {
        PlanDecision::Apply(plan)
    })
}

pub(crate) fn profile_plan(
    c: &Config,
    name: &ProfileName,
    t: &Topology,
) -> Result<Plan, PlanError> {
    check_source(t)?;
    let profile = c.profiles.get(name).ok_or(PlanError::UnknownProfile)?;
    let resolved = resolve(c, t)?;
    let positions = profile.layout().map_err(PlanError::Invalid)?;
    let mut outputs = vec![];
    let mut origin = Position::default();
    let mut kept_origin = Position::default();
    for (entry, position) in profile.on.iter().zip(positions) {
        let o = t
            .outputs
            .iter()
            .find(|o| Some(&o.key) == resolved.get(&entry.display))
            .ok_or_else(|| PlanError::Missing(entry.display.clone()))?;
        if entry.primary {
            origin = position;
            kept_origin = o.active.as_ref().map(|a| a.position).unwrap_or_default();
        }
        let state = ActiveState {
            mode: entry.mode,
            position,
            primary: entry.primary,
            preferences: o.active.as_ref().and_then(|a| a.preferences),
            timing: entry
                .timing
                .as_ref()
                .filter(|(mode, _)| *mode == entry.mode)
                .map(|(_, v)| v.clone()),
        };
        outputs.push(PlannedOutput {
            key: o.key,
            identity: o.identity.clone(),
            state,
        });
    }
    let named = outputs.len();
    for (o, a) in t.active() {
        if outputs.iter().any(|v| v.key == o.key)
            || profile
                .off
                .iter()
                .any(|alias| resolved.get(alias) == Some(&o.key))
        {
            continue;
        }
        match profile.other_displays {
            OtherDisplays::Refuse => return Err(PlanError::Unexpected(o.key)),
            OtherDisplays::Off => continue,
            OtherDisplays::Keep => {
                let mut state = a.clone();
                state.primary = false;
                outputs.push(PlannedOutput {
                    key: o.key,
                    identity: o.identity.clone(),
                    state,
                });
            }
        }
    }
    let translate_output = |o: &mut PlannedOutput, origin: Position| -> Result<(), PlanError> {
        let p = &mut o.state.position;
        let translate = |x: i32, base: i32| {
            x.checked_sub(base)
                .ok_or(PlanError::Invalid("set position within range"))
        };
        p.x = translate(p.x, origin.x)?;
        p.y = translate(p.y, origin.y)?;
        Ok(())
    };
    let (named_outputs, kept_outputs) = outputs.split_at_mut(named);
    for o in named_outputs.iter_mut() {
        translate_output(o, origin)?;
    }
    for o in kept_outputs {
        translate_output(o, kept_origin)?;
        let a = &o.state;
        if named_outputs.iter().any(|v| {
            let b = &v.state;
            overlaps(a.position, a.mode.resolution, b.position, b.mode.resolution)
        }) {
            return Err(PlanError::Invalid(
                "kept desktop overlaps a named desktop, name it in 'on' and set position",
            ));
        }
    }
    Plan::new(outputs, t)
}

pub fn active_profile(c: &Config, t: &Topology, last: Option<&ProfileName>) -> Option<ProfileName> {
    let matches = |n: &ProfileName| plan(c, n, t) == Ok(PlanDecision::NoChange);
    last.filter(|n| matches(n))
        .or_else(|| c.profiles.keys().filter(|n| matches(n)).min())
        .cloned()
}

fn identified(id: &OutputIdentity) -> bool {
    id.device_path.is_some() || id.hardware_id.is_some() || id.connector_instance.is_some()
}

// Saved identities are stricter than profile rules. Losing a path must
// never weaken a saved match to a same-model comparison.
fn saved_matches(saved: &OutputIdentity, current: &OutputIdentity) -> bool {
    if !identified(saved) || !identified(current) {
        return false;
    }
    if let Some(path) = &saved.device_path {
        return current.device_path.as_ref() == Some(path);
    }
    saved.technology == current.technology
        && saved.hardware_id == current.hardware_id
        && saved.connector_instance == current.connector_instance
        && saved.adapter_path == current.adapter_path
}
fn rebind<'a>(id: &OutputIdentity, t: &'a Topology) -> Result<&'a Output, PlanError> {
    let mut matches = t.outputs.iter().filter(|o| saved_matches(id, &o.identity));
    let first = matches.next().ok_or(PlanError::SnapshotMissing)?;
    if matches.next().is_some() {
        return Err(PlanError::SnapshotAmbiguous);
    }
    // Check contradictory fields only after ruling out duplicate paths.
    if !readback_agrees(id, &first.identity) {
        return Err(PlanError::SnapshotMissing);
    }
    Ok(first)
}

// One saved identity must never authorize switching off two lookalikes.
fn check_known<'a>(
    known: impl Iterator<Item = &'a OutputIdentity> + Clone,
    t: &Topology,
) -> Result<(), PlanError> {
    for (o, _) in t.active() {
        let mut matches = known.clone().filter(|id| saved_matches(id, &o.identity));
        let id = matches.next().ok_or(PlanError::Unexpected(o.key))?;
        if matches.next().is_some() {
            return Err(PlanError::SnapshotAmbiguous);
        }
        rebind(id, t)?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mismatch {
    Missing(OutputKey),
    Ambiguous(OutputKey),
    Unexpected(OutputKey),
    Primary(OutputKey),
    Resolution(OutputKey),
    Refresh(OutputKey),
    Position(OutputKey),
    Rotation(OutputKey),
}

// Activation may reveal new fields. All previously known identity fields must agree.
fn readback_agrees(saved: &OutputIdentity, current: &OutputIdentity) -> bool {
    fn agrees<T: Eq>(before: &Option<T>, after: &Option<T>) -> bool {
        before.is_none() || before == after
    }
    (saved.technology == Technology::Unknown || saved.technology == current.technology)
        && agrees(&saved.hardware_id, &current.hardware_id)
        && agrees(&saved.connector_instance, &current.connector_instance)
        && agrees(&saved.adapter_path, &current.adapter_path)
}

fn readback_output<'a>(wanted: &PlannedOutput, t: &'a Topology) -> Result<&'a Output, PlanError> {
    let saved = &wanted.identity;
    // A saved path takes precedence even if another output now owns the old key.
    if saved.device_path.is_none()
        && let Some(o) = t.outputs.iter().find(|o| o.key == wanted.key)
        && readback_agrees(saved, &o.identity)
    {
        return Ok(o);
    }
    rebind(saved, t)
}

pub fn compare(plan: &Plan, t: &Topology) -> Result<(), Vec<Mismatch>> {
    let mut keys = HashSet::new();
    if let Some(o) = t.outputs.iter().find(|o| !keys.insert(o.key)) {
        return Err(vec![Mismatch::Ambiguous(o.key)]);
    }
    let mut errors = vec![];
    let mut seen = HashSet::new();
    for v in plan.outputs() {
        let o = match readback_output(v, t) {
            Ok(o) if seen.insert(o.key) => o,
            Err(PlanError::SnapshotMissing) => {
                errors.push(Mismatch::Missing(v.key));
                continue;
            }
            _ => {
                errors.push(Mismatch::Ambiguous(v.key));
                continue;
            }
        };
        let Some(a) = &o.active else {
            errors.push(Mismatch::Missing(o.key));
            continue;
        };
        let b = &v.state;
        if a.primary != b.primary {
            errors.push(Mismatch::Primary(o.key))
        }
        if a.mode.resolution != b.mode.resolution {
            errors.push(Mismatch::Resolution(o.key))
        }
        if !a.mode.refresh.matches(b.mode.refresh) {
            errors.push(Mismatch::Refresh(o.key))
        }
        if let Some(expected) = b.preferences
            && a.preferences.map(|p| p.rotation) != Some(expected.rotation)
        {
            errors.push(Mismatch::Rotation(o.key))
        }
        if a.position != b.position {
            errors.push(Mismatch::Position(o.key))
        }
    }
    for (o, _) in t.active() {
        if !seen.contains(&o.key) {
            errors.push(Mismatch::Unexpected(o.key))
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnapshotState {
    Inactive,
    Active(ActiveState),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotOutput {
    pub identity: OutputIdentity,
    pub state: SnapshotState,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub outputs: Vec<SnapshotOutput>,
}
// Scaling is diagnostic only. An intentionally disabled output cannot
// report scaling, and another output's custom setting cannot stand in for it.
fn lost_custom(id: &OutputIdentity, before: &ActiveState, after: &Topology) -> bool {
    (before.reports_custom() || before.timing.as_ref().is_some_and(Timing::custom_scaling))
        && rebind(id, after)
            .ok()
            .and_then(|o| o.active.as_ref())
            .is_some_and(|a| !a.reports_custom())
}

impl Snapshot {
    pub(crate) fn lost_custom(&self, after: &Topology) -> bool {
        self.outputs.iter().any(
            |o| matches!(&o.state, SnapshotState::Active(a) if lost_custom(&o.identity, a, after)),
        )
    }

    // An ordinary profile can predate the last switch away from a custom
    // output. Consult that observation only for outputs that were off.
    pub(crate) fn lost_on_reactivation(&self, before: &Topology, after: &Topology) -> bool {
        self.outputs.iter().any(|o| {
            matches!(&o.state, SnapshotState::Active(a) if lost_custom(&o.identity, a, after))
                && rebind(&o.identity, before).is_ok_and(|prior| prior.active.is_none())
        })
    }

    // Check file contents independently of which hardware is connected now.
    pub(crate) fn valid_layout(&self) -> bool {
        let mut active = Vec::new();
        for output in &self.outputs {
            if !identified(&output.identity) {
                return false;
            }
            if let SnapshotState::Active(state) = &output.state {
                if self
                    .outputs
                    .iter()
                    .filter(|o| saved_matches(&output.identity, &o.identity))
                    .count()
                    != 1
                {
                    return false;
                }
                active.push(state);
            }
        }
        check_layout(&active).is_ok()
    }

    pub(crate) fn has_preferences(&self) -> bool {
        self.outputs.iter().all(|o| match &o.state {
            SnapshotState::Inactive => true,
            SnapshotState::Active(a) => a.preferences.is_some(),
        })
    }

    fn require_preferences(t: &Topology) -> Result<(), PlanError> {
        if t.active().any(|(_, a)| a.preferences.is_none()) {
            return Err(PlanError::Invalid(
                "active output has no reported preferences",
            ));
        }
        Ok(())
    }

    pub fn capture(t: &Topology) -> Result<Self, PlanError> {
        Self::require_preferences(t)?;
        Self::from_layout(t)
    }

    pub(crate) fn from_layout(t: &Topology) -> Result<Self, PlanError> {
        check_source(t)?;
        let snapshot = Self {
            outputs: t
                .outputs
                .iter()
                .map(|o| SnapshotOutput {
                    identity: o.identity.clone(),
                    state: o
                        .active
                        .clone()
                        .map_or(SnapshotState::Inactive, SnapshotState::Active),
                })
                .collect(),
        };
        snapshot.resolve(t)?;
        Ok(snapshot)
    }

    /// Use the same mapping as compare. A pathless output can reveal
    /// identity fields on activation without changing its runtime key.
    pub(crate) fn learn_pending(
        &mut self,
        plan: &Plan,
        verified: &Topology,
        confirm_source: Option<&Topology>,
    ) -> Result<(), PlanError> {
        // Recovery must retain the original valid target if verification fails.
        let mut candidate = self.clone();
        let mut learned = false;
        for output in &mut candidate.outputs {
            if let SnapshotState::Active(state) = &mut output.state
                && let Some(wanted) = plan
                    .outputs()
                    .iter()
                    .find(|p| p.identity == output.identity)
                && let Ok(current) = readback_output(wanted, verified)
            {
                if state.preferences.is_none() {
                    state.preferences = current.active.as_ref().and_then(|a| a.preferences);
                }
                let id = &mut output.identity;
                if id.device_path.is_none()
                    && id.hardware_id.is_none()
                    && current.identity.hardware_id.is_some()
                    && current.key == wanted.key
                    && confirm_source.is_some_and(|t| {
                        t.outputs
                            .iter()
                            .any(|o| o.key == wanted.key && o.active.is_none())
                    })
                {
                    id.hardware_id.clone_from(&current.identity.hardware_id);
                    id.adapter_path.clone_from(&current.identity.adapter_path);
                    id.technology = current.identity.technology;
                    learned = true;
                }
            }
        }
        // An inactive twin can be absent from this read but still in the snapshot.
        // Falling back to the incomplete identity could let Keep save that twin.
        if learned
            && !(candidate.valid_layout()
                && candidate
                    .resolve(verified)
                    .is_ok_and(|target| compare(&target, verified).is_ok()))
        {
            return Err(PlanError::SnapshotAmbiguous);
        }
        *self = candidate;
        Ok(())
    }

    pub fn resolve(&self, t: &Topology) -> Result<Plan, PlanError> {
        self.bind(t, false)
    }

    /// Save the observed timings, but keep the test's original identity
    /// requirements even if activation exposed an additional device path.
    pub(crate) fn confirmed_plan(&self, t: &Topology) -> Result<Plan, PlanError> {
        Self::require_preferences(t)?;
        self.bind(t, true)
    }

    fn bind(&self, t: &Topology, confirming: bool) -> Result<Plan, PlanError> {
        check_source(t)?;
        let mut outputs = vec![];
        for v in &self.outputs {
            let id = &v.identity;
            if !identified(id) {
                return Err(PlanError::SnapshotUnidentified);
            }
            let SnapshotState::Active(state) = &v.state else {
                continue;
            };
            let o = rebind(id, t)?;
            let (identity, state) = if confirming {
                (id, o.active.as_ref().ok_or(PlanError::SnapshotMissing)?)
            } else {
                (&o.identity, state)
            };
            outputs.push(PlannedOutput {
                key: o.key,
                identity: identity.clone(),
                state: state.clone(),
            });
        }
        let known: Vec<_> = self.outputs.iter().map(|v| v.identity.clone()).collect();
        check_known(known.iter(), t)?;
        Plan::with_known(outputs, t, known)
    }
}
