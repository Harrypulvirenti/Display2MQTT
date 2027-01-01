//! Translate diagnostic paths into the small vocabulary the window uses.
//! An unvalidated key can contain dots, brackets or private data. Follow
//! the actual object keys before interpreting separators in a core error.
use super::{Config, Value};

pub(super) fn safe_path(root: &Value, mut raw: &str, current: Option<&Config>) -> String {
    let mut node = root;
    let mut parent = "settings";
    let mut out = String::new();
    while !raw.is_empty() {
        if let Some(items) = node.as_array() {
            let Some((index, rest)) = raw.strip_prefix('[').and_then(|s| s.split_once(']')) else {
                break;
            };
            let Some(i) = index.parse::<usize>().ok().filter(|i| *i < items.len()) else {
                break;
            };
            out.push_str(&format!("[{i}]"));
            node = &items[i];
            raw = rest.strip_prefix('.').unwrap_or(rest);
            continue;
        }
        let Some(object) = node.as_object() else {
            break;
        };
        // A missing required field may be absent from the object.
        let key = object
            .keys()
            .map(String::as_str)
            .filter(|k| {
                !k.is_empty()
                    && raw
                        .strip_prefix(k)
                        .is_some_and(|s| s.is_empty() || s.starts_with(['.', '[']))
            })
            .max_by_key(|k| k.len())
            .unwrap_or(raw);
        let (label, next) = match (parent, key) {
            ("displays", name) => {
                let known = current.is_some_and(|c| c.displays.contains_key(name));
                (if known { name } else { "*" }, "rule")
            }
            ("profiles", name) => {
                let known = current.is_some_and(|c| c.profiles.contains_key(name));
                (if known { name } else { "*" }, "profile")
            }
            (_, "password") => ("password", "password"),
            ("settings", "displays" | "profiles" | "mqtt")
            | ("rule", "technology" | "hardware_id" | "connector_instance" | "device_path")
            | ("profile", "display_name" | "on" | "off" | "unattended" | "other_displays")
            | ("on", "display" | "primary" | "resolution" | "refresh" | "position" | "timing")
            | ("timing", "resolution" | "refresh" | "value")
            | (
                "mqtt",
                "host" | "port" | "tls" | "username" | "device_id" | "topic_prefix"
                | "allow_restore" | "max_command_age_s" | "discovery",
            )
            | ("discovery", "enabled" | "prefix" | "birth_topic") => (key, key),
            _ => break,
        };
        if !out.is_empty() {
            out.push('.');
        }
        out.push_str(label);
        if key == "password" {
            break;
        }
        parent = next;
        let Some(child) = object.get(key) else { break };
        node = child;
        raw = &raw[key.len()..];
        raw = raw.strip_prefix('.').unwrap_or(raw);
    }
    if out.is_empty() {
        "settings".into()
    } else {
        out
    }
}
