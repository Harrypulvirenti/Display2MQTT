use crate::Topics;
use display2mqtt_core::Config;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Persist these keys and platforms after publishing the final message.
pub type ComponentList = BTreeMap<String, String>;
pub struct Discovery {
    /// In publish order, including a removal update only when needed.
    pub messages: Vec<Value>,
    pub components: ComponentList,
}

fn sensor(topic: &str, template: &str) -> Value {
    json!({"platform":"sensor","state_topic":topic,"value_template":template})
}
fn diagnostic(mut entity: Value, enabled: bool) -> Value {
    entity["entity_category"] = json!("diagnostic");
    entity["enabled_by_default"] = json!(enabled);
    entity
}

// Both MQTT select and sensor clear their state on "None". An empty
// select payload would leave the last option displayed.
const PROFILE: &str = "{{ value_json.profile if value_json.profile is not none else 'None' }}";
const RESOLUTION: &str = "{{ (d.width ~ 'x' ~ d.height) if d and d.active else 'None' }}";
const RATE: &str = "{{ d.refresh_hz if d and d.active else 'None' }}";

impl Discovery {
    pub fn build(c: &Config, previous: &ComponentList) -> Result<Self, &'static str> {
        let m = c.mqtt.as_ref().ok_or("missing MQTT settings")?;
        let t = Topics::new(m)?;
        let device = format!("display2mqtt_{}", m.device_id);
        let mut entries = json!({});
        let mut components = ComponentList::new();
        let mut add = |key: &str, mut entity: Value| {
            entity["name"] = json!(key.replace('_', " "));
            entity["unique_id"] = json!(format!("display2mqtt:{}:{key}", m.device_id));
            entity["availability_topic"] = json!(t.availability);
            entity["qos"] = json!(1);
            components.insert(
                key.to_owned(),
                entity["platform"]
                    .as_str()
                    .expect("entity platform")
                    .to_owned(),
            );
            entries[key] = entity;
        };
        let approved: Vec<_> = c
            .profiles
            .iter()
            .filter(|(_, p)| p.unattended)
            .map(|(n, _)| n.as_str())
            .collect();
        if !approved.is_empty() {
            // A locally applied private profile is valid for the sensor but
            // cannot be the current option of this select.
            let template = format!(
                "{{{{ value_json.profile if value_json.profile in {} else 'None' }}}}",
                json!(approved)
            );
            add(
                "profile",
                json!({"platform":"select","options":approved,"optimistic":false,
                "command_topic":t.profile_set,"retain":false,"state_topic":t.state,"value_template":template}),
            );
        }
        for (key, action, category) in [
            ("refresh", "status", "diagnostic"),
            ("restore", "restore", "config"),
        ] {
            if action == "restore" && !m.allow_restore {
                continue;
            }
            // Home Assistant renders command_template on each press.
            let template = json!({
                "action": action,
                "request_id": "ha-{{ now().strftime('%Y%m%d%H%M%S%f') }}-{{ range(10000) | random }}"
            }).to_string();
            add(
                key,
                json!({"platform":"button","entity_category":category,"command_topic":t.command,
                "command_template":template,"retain":false}),
            );
        }
        add("current_profile", sensor(&t.state, PROFILE));
        add(
            "active_displays",
            sensor(&t.state, "{{ value_json.active_display_count }}"),
        );
        add(
            "primary_display",
            sensor(&t.state, "{{ value_json.primary_display }}"),
        );
        let primary =
            "{% set d = value_json.displays | selectattr('primary') | first | default(none) %}";
        add(
            "resolution",
            sensor(&t.state, &format!("{primary}{RESOLUTION}")),
        );
        add(
            "refresh_rate",
            sensor(&t.state, &format!("{primary}{RATE}")),
        );
        for (key, field) in [
            ("transition_ms", "last_transition_ms"),
            ("version", "version"),
            ("last_error", "last_error"),
        ] {
            let template = format!("{{{{ value_json.{field} }}}}");
            add(
                key,
                diagnostic(sensor(&t.diagnostics, &template), key == "last_error"),
            );
        }
        for alias in c.displays.keys() {
            let name = alias.as_str();
            let select = format!(
                "{{% set d = value_json.displays | selectattr('id','eq','{name}') | first | default(none) %}}"
            );
            add(
                &format!("{name}_active"),
                json!({"platform":"binary_sensor","state_topic":t.state,
                "value_template":format!("{select}{{{{ 'ON' if d and d.active else 'OFF' }}}}")}),
            );
            for (suffix, template) in [
                ("available", "{{ d.available if d else 'None' }}"),
                ("primary", "{{ d.primary if d else 'None' }}"),
                ("resolution", RESOLUTION),
                ("refresh_rate", RATE),
                ("technology", "{{ d.technology if d else 'None' }}"),
                ("hdr", "{{ d.hdr_enabled if d else 'None' }}"),
            ] {
                add(
                    &format!("{name}_{suffix}"),
                    diagnostic(sensor(&t.state, &format!("{select}{template}")), false),
                );
            }
        }
        let current = json!({"device":{"identifiers":[device],"name":m.device_id},
            "origin":{"name":"Display2MQTT","sw_version":env!("CARGO_PKG_VERSION")},"components":entries});
        let mut removal = None;
        for (key, platform) in previous {
            if !components.contains_key(key) {
                let update = removal.get_or_insert_with(|| current.clone());
                update["components"][key] = json!({"platform":platform});
            }
        }
        // Include the longest fixed header, topic length and QoS 1 packet ID.
        if let Some(update) = &removal
            && serde_json::to_vec(update)
                .map_err(|_| "MQTT serialization failed")?
                .len()
                + t.discovery.len()
                + 9
                > crate::client::MAX_OUTGOING
        {
            log::warn!(target: "display2mqtt_mqtt::discovery", "discovery update too large");
            removal = None;
        }
        let messages = removal.into_iter().chain([current]).collect();
        Ok(Self {
            messages,
            components,
        })
    }
}
