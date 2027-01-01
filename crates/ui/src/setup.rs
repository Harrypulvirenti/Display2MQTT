//! Setup navigation and local name proposals.
use crate::{
    adapter::{INVALID, Response},
    status::{self, Settings, Snapshot},
    text::*,
};
use serde_json::{Value, json};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Off,
    Create,
    Displays,
    Profiles,
    Broker,
    Access,
    Startup,
    Ready,
}
impl Stage {
    pub fn id(self) -> &'static str {
        match self {
            Self::Off => "",
            Self::Create | Self::Displays => "displays",
            Self::Profiles => "profiles",
            Self::Broker => "broker",
            Self::Access => "access",
            Self::Startup => "startup",
            Self::Ready => "ready",
        }
    }
    pub fn page(self) -> &'static str {
        match self {
            Self::Profiles => "manage",
            Self::Broker | Self::Access => "home",
            Self::Startup => "startup-page",
            _ => "settings",
        }
    }
}

pub fn shared_count(s: &Snapshot) -> usize {
    let Settings::Loaded(d) = &s.settings else {
        return 0;
    };
    s.profiles
        .iter()
        .filter(|n| d["settings"]["profiles"][*n]["unattended"] == true)
        .count()
}

fn allowed(c: char) -> bool {
    " -_.,()+'/&".contains(c) || c.is_alphanumeric() && c.escape_debug().next() == Some(c)
}

// Give feedback before starting a capture. The CLI validates the final file.
pub fn valid_name(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.trim() == s && !s.contains("  ") && s.chars().all(allowed)
}

pub fn proposal(doc: &Value, key: &str) -> String {
    let settings = &doc["settings"];
    let profile = &settings["profiles"][key];
    if let Some(label) = profile["display_name"].as_str() {
        return label.into();
    }
    let Some(rules) = settings["displays"].as_object() else {
        return key.into();
    };
    let Some(on) = profile["on"].as_array() else {
        return key.into();
    };
    if profile["other_displays"] == "keep" {
        return key.into();
    }
    match on.as_slice() {
        [one] => {
            let tech = status::technology(
                &settings["displays"][one["display"].as_str().unwrap_or_default()],
            );
            if tech != DISPLAY
                && rules
                    .values()
                    .filter(|r| status::technology(r) == tech)
                    .count()
                    == 1
            {
                return only(tech);
            }
        }
        _ if !on.is_empty() && on.len() == rules.len() => return ALL_DISPLAYS.into(),
        _ => (),
    }
    key.into()
}

pub fn taken(doc: &Value, candidate: &str) -> bool {
    let folded = candidate.to_lowercase();
    doc["settings"]["profiles"]
        .as_object()
        .is_some_and(|profiles| {
            profiles.keys().any(|key| {
                key.to_lowercase() == folded || status::shown(doc, key).to_lowercase() == folded
            })
        })
}

pub fn new_name(doc: &Value) -> String {
    (1..)
        .map(layout_name)
        .find(|name| !taken(doc, name))
        .unwrap()
}

pub fn automation_name(doc: &Value, name: &str) -> String {
    let parts = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    let mut base = parts.join("_").to_ascii_lowercase();
    if base.is_empty() {
        base = "layout".into()
    }
    base.truncate(64);
    let mut key = base.clone();
    let mut n = 2;
    while taken(doc, &key) {
        let suffix = format!("_{n}");
        key = format!("{}{suffix}", &base[..base.len().min(64 - suffix.len())]);
        n += 1;
    }
    key
}

// Use the CLI's actual capture and its identities. Never pair two inventories by index.
pub fn suggestions(mut doc: Value, rows: &[Value]) -> Response<Value> {
    if doc.get("revision") != Some(&Value::Null) {
        return Err(CONFLICT);
    }
    let settings = doc["settings"].as_object_mut().ok_or(INVALID)?;
    settings.remove("mqtt");
    let mut profiles = settings.remove("profiles").ok_or(INVALID)?;
    let rules = settings
        .get("displays")
        .and_then(Value::as_object)
        .ok_or(INVALID)?;
    let active = profiles["current"]["on"].as_array().ok_or(INVALID)?;
    if active.is_empty() || active.len() != rows.iter().filter(|r| r["active"] == true).count() {
        return Err(DISPLAYS_CHANGED);
    }
    let mut choices = Vec::new();
    for output in active {
        let alias = output["display"].as_str().ok_or(INVALID)?;
        let rule = rules.get(alias).ok_or(INVALID)?;
        let tech = status::technology(rule);
        let mut matches = rows.iter().filter(|r| {
            r["active"] == true
                && ["technology", "hardware_id", "connector_instance"]
                    .iter()
                    .all(|k| rule[*k].is_null() || rule[*k] == r[*k])
        });
        let row = matches.next().ok_or(DISPLAYS_CHANGED)?;
        let duplicate = rules
            .values()
            .filter(|r| status::technology(r) == tech)
            .count()
            > 1;
        if !duplicate {
            choices.push((alias.to_owned(), only(tech)));
            continue;
        }
        let name = if matches.next().is_none() {
            row["name"].as_str().unwrap_or("").trim()
        } else {
            ""
        };
        let label: String = name.chars().filter(|c| allowed(*c)).collect();
        let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
        let label = &label[..label.floor_char_boundary(64)];
        choices.push((alias.to_owned(), label.trim().to_owned()));
    }
    let mut names = vec![];
    let mut selected = json!({});
    let mut add = |name: &str, label: &str, mut profile: Value| -> Response<()> {
        if !profile.is_object() {
            return Err(INVALID);
        }
        profile["unattended"] = false.into();
        profile["display_name"] = json!(label);
        selected[name] = profile;
        names.push(name.to_owned());
        Ok(())
    };
    let single = choices.len() == 1;
    let title = if single && !choices[0].1.is_empty() {
        &choices[0].1
    } else if single {
        DISPLAY
    } else if choices.len() < rules.len() {
        ACTIVE_DISPLAYS
    } else {
        ALL_DISPLAYS
    };
    add("current", title, profiles["current"].take())?;
    if !single {
        for (alias, name) in &choices {
            let label = name.as_str();
            if label.is_empty()
                || label.to_lowercase() == title.to_lowercase()
                || profiles
                    .as_object()
                    .ok_or(INVALID)?
                    .keys()
                    .any(|k| k.to_lowercase() == label.to_lowercase())
                || choices
                    .iter()
                    .filter(|(_, n)| n.to_lowercase() == label.to_lowercase())
                    .count()
                    != 1
            {
                continue;
            }
            let key = format!("{alias}_only");
            add(&key, label, profiles[&key].take())?;
        }
    }
    settings.insert("profiles".into(), selected);
    doc["profile_order"] = json!(names);
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn unusual_monitor_name_keeps_a_whole_utf8_prefix() {
        let f: Value =
            serde_json::from_str(include_str!("../../app/tests/fixtures/settings.json")).unwrap();
        let mut doc = f["preview"].clone();
        let mut rows = f["displays"]["displays"].as_array().unwrap().clone();
        doc["settings"]["displays"]["dp"]["technology"] = json!("hdmi");
        rows[0]["technology"] = json!("hdmi");
        rows[0]["name"] = json!(format!("\u{0}   {}\n", "画".repeat(32)));
        assert_eq!(
            suggestions(doc, &rows).unwrap()["settings"]["profiles"]["dp_only"]["display_name"],
            json!("画".repeat(21))
        );
    }

    #[test]
    fn only_distinct_active_layouts_keep_capture_timing() {
        let f: Value =
            serde_json::from_str(include_str!("../../app/tests/fixtures/settings.json")).unwrap();
        let mut doc = f["preview"].clone();
        let mut rows = f["displays"]["displays"].as_array().unwrap().clone();
        let result = suggestions(doc.clone(), &rows).unwrap();
        assert_eq!(
            result["profile_order"],
            json!(["current", "dp_only", "hdmi_only"])
        );
        assert_eq!(
            result["settings"]["profiles"]["dp_only"],
            doc["settings"]["profiles"]["dp_only"]
        );
        doc["settings"]["displays"]["dp"]["technology"] = json!("hdmi");
        rows[0]["technology"] = json!("hdmi");
        rows.reverse();
        assert_eq!(
            suggestions(doc.clone(), &rows).unwrap()["settings"]["profiles"]["hdmi_only"]["display_name"],
            json!("Panel 2")
        );
        rows[1]["name"] = rows[0]["name"].clone();
        assert_eq!(
            suggestions(doc.clone(), &rows).unwrap()["profile_order"],
            json!(["current"])
        );
        doc["settings"]["profiles"]["current"] = doc["settings"]["profiles"]["dp_only"].clone();
        doc["settings"]["profiles"]
            .as_object_mut()
            .unwrap()
            .remove("hdmi_only");
        doc["profile_order"] = json!(["current", "dp_only"]);
        rows[0]["active"] = false.into();
        let single = suggestions(doc.clone(), &rows).unwrap();
        assert_eq!(single["profile_order"].as_array().unwrap().len(), 1);
        assert_eq!(single["settings"]["profiles"].as_object().unwrap().len(), 1);
        rows[0]["active"] = true.into();
        assert!(suggestions(doc.clone(), &rows).is_err());
        let mut appeared = f["preview"].clone();
        appeared["revision"] = json!("appeared");
        let original = f["displays"]["displays"].as_array().unwrap();
        assert_eq!(suggestions(appeared, original), Err(CONFLICT));
    }
}
