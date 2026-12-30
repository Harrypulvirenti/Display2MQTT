//! Setup only owns navigation and the names of newly captured layouts.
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
        let name = if duplicate && matches.next().is_none() {
            row["name"].as_str().unwrap_or("").trim()
        } else if duplicate {
            ""
        } else {
            tech
        };
        let label: String = name.chars().filter(|c| !c.is_control()).collect();
        let label = label.trim();
        let label = &label[..label.floor_char_boundary(64)];
        choices.push((alias.to_owned(), label.trim().to_owned()));
    }
    let mut names = vec![];
    let mut selected = json!({});
    let mut add = |name: &str, mut profile: Value| -> Response<()> {
        if !profile.is_object() {
            return Err(INVALID);
        }
        profile["unattended"] = false.into();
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
    add(title, profiles["current"].take())?;
    if !single {
        for (alias, name) in &choices {
            let label = name.as_str();
            if label.is_empty()
                || label == title
                || choices.iter().filter(|(_, n)| n == label).count() != 1
            {
                continue;
            }
            add(label, profiles[format!("{alias}_only")].take())?;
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
            suggestions(doc, &rows).unwrap()["profile_order"],
            json!(["All displays", "画".repeat(21), "Panel 2"])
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
            json!(["All displays", "DisplayPort", "HDMI"])
        );
        assert_eq!(
            result["settings"]["profiles"]["DisplayPort"],
            doc["settings"]["profiles"]["dp_only"]
        );
        doc["settings"]["displays"]["dp"]["technology"] = json!("hdmi");
        rows[0]["technology"] = json!("hdmi");
        rows.reverse();
        assert_eq!(
            suggestions(doc.clone(), &rows).unwrap()["profile_order"],
            json!(["All displays", "Panel 1", "Panel 2"])
        );
        rows[1]["name"] = rows[0]["name"].clone();
        assert_eq!(
            suggestions(doc.clone(), &rows).unwrap()["profile_order"],
            json!(["All displays"])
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
