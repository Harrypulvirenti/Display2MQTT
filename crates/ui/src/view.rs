#[cfg(any(test, all(windows, not(feature = "pictures"))))]
use crate::adapter::Action;
use crate::status::{Settings, Snapshot};
use slint::{ModelRc, SharedString};
use slint_interpreter::{ComponentInstance, Value};

#[cfg(any(test, all(windows, not(feature = "pictures"))))]
pub fn action(s: &Snapshot, id: &str, name: &str) -> Option<Action> {
    match id {
        "extend" => Some(Action::Extend),
        "profile" if s.profiles.iter().any(|p| p == name) => Some(Action::Switch {
            profile: name.into(),
            label: s.label(name).into(),
            revision: revision(s)?.into(),
        }),
        "pause" if s.running == Some(true) => Some(Action::Pause),
        "restart" if s.needs_restart() && s.mqtt => Some(Action::Resume),
        "resume" if s.running == Some(false) && s.mqtt => Some(Action::Resume),
        "startup" if s.registered == Some(true) || s.mqtt && s.registered == Some(false) => {
            Some(Action::Startup(!s.registered?))
        }
        _ => None,
    }
}
fn revision(s: &Snapshot) -> Option<&str> {
    let Settings::Loaded(doc) = &s.settings else {
        return None;
    };
    doc["revision"].as_str().filter(|v| !v.is_empty())
}
pub fn quit_label(s: &Snapshot) -> &'static str {
    match s.running {
        Some(true) => crate::text::QUIT_RUNNING,
        Some(false) => crate::text::QUIT_STOPPED,
        None => crate::text::QUIT_UNKNOWN,
    }
}
pub fn product_icon() -> Result<slint::Image, slint::LoadImageError> {
    thread_local! {
        static ICON: std::cell::OnceCell<slint::Image> = const { std::cell::OnceCell::new() };
    }
    ICON.with(|cache| {
        if let Some(icon) = cache.get() {
            return Ok(icon.clone());
        }
        let icon = slint::Image::load_from_svg_data(include_bytes!("icon.svg"))?;
        Ok(cache.get_or_init(|| icon).clone())
    })
}
fn indicator(s: &Snapshot) -> &'static str {
    if !s.warning.is_empty()
        || matches!(&s.settings, Settings::Loaded(doc) if crate::status::missing_password(doc))
    {
        "attention"
    } else if s.connected {
        "connected"
    } else {
        "offline"
    }
}
pub fn icon(kind: &str) -> Result<slint::Image, slint::LoadImageError> {
    let data: &[u8] = match kind {
        "connected" => include_bytes!("connected.svg"),
        "attention" => include_bytes!("attention.svg"),
        _ => include_bytes!("offline.svg"),
    };
    #[cfg(all(windows, not(feature = "pictures")))]
    if let Ok(Some([bg, fg, ..])) = display2mqtt_windows::contrast_colors() {
        // Only our three tray SVGs use this palette.
        let rgb = |[r, g, b]: [u8; 3]| format!("#{r:02X}{g:02X}{b:02X}");
        let mut svg = String::from_utf8_lossy(data).replace("#0d272d", &rgb(bg));
        for ink in ["#9dbcbd", "#e9f4f3", "#ffb27d", "#7fdcb0"] {
            svg = svg.replace(ink, &rgb(fg));
        }
        return slint::Image::load_from_svg_data(svg.as_bytes());
    }
    slint::Image::load_from_svg_data(data)
}
pub fn text(s: &str) -> Value {
    SharedString::from(s).into()
}
fn row(d: &serde_json::Value) -> Value {
    let m = &d["mode"];
    let rate = match (m["refresh"][0].as_u64(), m["refresh"][1].as_u64()) {
        (Some(n), Some(d)) => crate::status::hz(n, d),
        _ => crate::text::RATE_UNKNOWN.into(),
    };
    let tech = crate::status::technology(d);
    let resolution = format!(
        "{} × {}",
        m["resolution"]["width"], m["resolution"]["height"]
    );
    Value::Struct(
        [
            ("live".into(), (d["active"] == true).into()),
            ("tech".into(), text(tech)),
            (
                "monitor".into(),
                text(d["name"].as_str().unwrap_or_default()),
            ),
            ("rate".into(), text(&rate)),
            ("resolution".into(), text(&resolution)),
            ("main".into(), (d["primary"] == true).into()),
        ]
        .into_iter()
        .collect(),
    )
}
pub fn bind(
    w: &ComponentInstance,
    s: &Snapshot,
    message: &str,
    busy: bool,
    extending: bool,
    maintenance: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    // The existing busy gate covers profiles, daemon and sign-in. Extension
    // deliberately has its own gate so it remains available during a test.
    let running = busy;
    let busy = busy || maintenance.is_some();
    let extending = extending || maintenance.is_some();
    let message = maintenance.unwrap_or(message);
    let preview = w.get_property("outputs").is_ok();
    let connection = if s.connected {
        crate::text::CONNECTED
    } else if s.running == Some(true) && !s.started {
        crate::text::STARTING
    } else if s.running == Some(false) && s.mqtt {
        crate::text::PAUSED
    } else {
        crate::text::OFFLINE
    };
    let msg = if message == crate::text::SAVED_WARNING && !s.warning.is_empty() {
        // The unreadable-settings explanation already needs the full footer.
        if s.warning == crate::text::CONFIG_IO {
            s.warning
        } else {
            &format!("{} {message}", s.warning)
        }
    } else if !message.is_empty() {
        message
    } else if preview && s.needs_restart() && s.mqtt {
        crate::text::RESTART_NEEDED
    } else if !s.warning.is_empty() {
        s.warning
    } else if !s.verified {
        crate::text::CHECKING
    } else if matches!(s.settings, Settings::Missing) {
        crate::text::SETUP_HELP
    } else if s.running == Some(false) && s.mqtt {
        if s.registered == Some(true) {
            crate::text::PAUSED_REGISTERED
        } else {
            crate::text::PAUSED_UNREGISTERED
        }
    } else if !s.mqtt {
        crate::text::NO_BROKER
    } else {
        ""
    };
    let saved;
    let current = match s.current.as_deref().map(|key| s.label(key)) {
        None => crate::text::CUSTOM_LAYOUT,
        Some(label) if label.eq_ignore_ascii_case(crate::text::CUSTOM_LAYOUT) => {
            saved = crate::text::saved_layout(label);
            &saved
        }
        Some(label) => label,
    };
    for (key, val) in [
        ("current", text(current)),
        ("can-switch", revision(s).is_some().into()),
        (
            "current-key",
            text(s.current.as_deref().unwrap_or_default()),
        ),
        (
            "profile-keys",
            Value::Model(ModelRc::new(slint::VecModel::from(
                s.profiles.iter().map(|n| text(n)).collect::<Vec<_>>(),
            ))),
        ),
        ("message", text(msg)),
        ("connection", text(connection)),
        (
            "quit-label",
            if running {
                text(&crate::text::busy_quit(quit_label(s)))
            } else {
                text(quit_label(s))
            },
        ),
        (
            "control",
            text(if s.running == Some(true) {
                crate::text::PAUSE
            } else {
                crate::text::RESUME
            }),
        ),
        (
            "can-control",
            (s.running == Some(true) || s.running == Some(false) && s.mqtt).into(),
        ),
        (
            "can-register",
            (s.registered == Some(true) || s.registered == Some(false) && s.mqtt).into(),
        ),
        ("registered", (s.registered == Some(true)).into()),
        ("busy", busy.into()),
        ("extending", extending.into()),
        (
            "profiles",
            Value::Model(ModelRc::new(slint::VecModel::from(
                s.profiles
                    .iter()
                    .map(|n| text(s.label(n)))
                    .collect::<Vec<_>>(),
            ))),
        ),
        (
            "symbol",
            if preview {
                product_icon()?.into()
            } else {
                icon(indicator(s))?.into()
            },
        ),
    ] {
        w.set_property(key, val)?;
    }
    if preview {
        let side = if w.get_property("compact")? == Value::Bool(true) {
            4
        } else {
            11
        };
        let count = current.chars().count();
        let short = if count > 2 * side + 1 {
            format!(
                "{}…{}",
                current.chars().take(side).collect::<String>(),
                current.chars().skip(count - side).collect::<String>()
            )
        } else {
            current.to_owned()
        };
        w.set_property("short-current", text(&short))?;
        w.set_property(
            "shared-count",
            (crate::setup::shared_count(s) as i32).into(),
        )?;
        w.set_property("has-broker", s.mqtt.into())?;
        w.set_property("paused", (s.running == Some(false) && s.mqtt).into())?;
        w.set_property("can-edit", matches!(s.settings, Settings::Loaded(_)).into())?;
        w.set_property("credit", text(crate::text::CREDIT))?;
        w.set_property(
            "start-state",
            text(match s.registered {
                None => crate::text::SIGN_IN_UNKNOWN,
                Some(true) => crate::text::REGISTERED,
                Some(false) if !s.mqtt => crate::text::SIGN_IN_NEEDS_BROKER,
                Some(false) => crate::text::UNREGISTERED,
            }),
        )?;
        w.set_property(
            "file-state",
            text(match s.settings {
                Settings::Missing => crate::text::SETTINGS_MISSING,
                Settings::Invalid => crate::text::SETTINGS_INVALID,
                Settings::Unavailable => crate::text::SETTINGS_UNAVAILABLE,
                Settings::Loaded(_) if !s.mqtt && w.get_property("page")? == text("home") => {
                    crate::text::NO_BROKER_CONFIGURED
                }
                Settings::Loaded(_) => crate::text::NO_PROFILES,
            }),
        )?;
        let live: Vec<_> = s.displays.iter().filter(|d| d["active"] == true).collect();
        w.set_property("has-active", (!live.is_empty()).into())?;
        w.set_property("all-on", (live.len() == s.displays.len()).into())?;
        let subtitle = match live.as_slice() {
            [] => crate::text::NO_ACTIVE.into(),
            [one] => match crate::status::technology(one) {
                crate::text::DISPLAY => crate::text::ONE_ACTIVE.into(),
                crate::text::INTERNAL => crate::text::BUILT_IN.into(),
                tech => crate::text::output(tech),
            },
            _ => crate::text::outputs(live.len()),
        };
        w.set_property(
            "exit-note",
            text(if running {
                crate::text::QUIT_BUSY
            } else {
                match s.running {
                    Some(true) => crate::text::STILL_RUNNING,
                    Some(false) => crate::text::STOPPED,
                    None => crate::text::STATUS_UNKNOWN,
                }
            }),
        )?;
        w.set_property("has-action", (!message.is_empty()).into())?;
        let mut offsets = vec![Value::Number(0.)];
        let mut bottom = 0;
        for name in &s.profiles {
            bottom += match s.label(name).chars().count() {
                0..=16 => 38,
                17..=32 => 48,
                33..=48 => 66,
                _ => 92,
            };
            offsets.push(Value::Number(bottom.into()));
        }
        w.set_property(
            "offsets",
            Value::Model(ModelRc::new(slint::VecModel::from(offsets))),
        )?;
        w.set_property("row-total", bottom.into())?;
        w.set_property("subtitle", text(&subtitle))?;
        w.set_property("restart-needed", (s.needs_restart() && s.mqtt).into())?;
        w.set_property("connected", s.connected.into())?;
        w.set_property(
            "long-names",
            s.profiles
                .iter()
                .any(|n| s.label(n).chars().count() > 18)
                .into(),
        )?;
        w.set_property(
            "details",
            Value::Model(ModelRc::new(slint::VecModel::from(
                s.details.iter().map(|n| text(n)).collect::<Vec<_>>(),
            ))),
        )?;
        w.set_property(
            "needs-setup",
            (s.verified && matches!(s.settings, Settings::Missing)).into(),
        )?;
        w.set_property("attention", (!s.warning.is_empty()).into())?;
        w.set_property(
            "outputs",
            Value::Model(ModelRc::new(slint::VecModel::from(
                s.displays.iter().map(row).collect::<Vec<_>>(),
            ))),
        )?;
        w.set_property(
            "config-file",
            text(
                &s.path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
            ),
        )?;
    }
    Ok(())
}
pub fn theme(
    w: &ComponentInstance,
    colors: Option<[[u8; 3]; 4]>,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(colors) = colors {
        for (key, [r, g, b]) in ["window-bg", "window-text", "highlight", "highlight-text"]
            .into_iter()
            .zip(colors)
        {
            w.set_global_property("Theme", key, slint::Color::from_rgb_u8(r, g, b).into())?;
        }
    }
    w.set_global_property("Theme", "contrast", colors.is_some().into())?;
    Ok(())
}

#[cfg(all(windows, not(feature = "pictures")))]
pub fn system_theme(w: &ComponentInstance) -> Result<(), Box<dyn std::error::Error>> {
    if let Ok(colors) = display2mqtt_windows::contrast_colors() {
        theme(w, colors)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_password_needs_attention_even_when_still_connected() {
        let mut s = Snapshot {
            connected: true,
            mqtt: true,
            ..Default::default()
        };
        for (user, stored, expected) in [
            ("guest", Some(false), "attention"),
            ("guest", Some(true), "connected"),
            ("guest", None, "connected"),
            ("", Some(false), "connected"),
        ] {
            s.settings = Settings::Loaded(
                serde_json::json!({"effective_mqtt":{"username":user},"password_stored":stored})
                    .into(),
            );
            assert_eq!(indicator(&s), expected);
        }
    }
    #[test]
    fn labels_follow_truth_and_emergency_stays_available() {
        let mut s = Snapshot::default();
        assert!(quit_label(&s).contains("unknown"));
        assert_eq!(action(&s, "extend", ""), Some(Action::Extend));
        assert_eq!(action(&s, "profile", "Desk"), None);
        s.profiles.push("Desk".into());
        assert_eq!(action(&s, "profile", "Desk"), None);
        s.running = Some(true);
        s.connected = true;
        s.verified = true;
        assert!(quit_label(&s).contains("keeps running"));
        assert_eq!(indicator(&s), "connected");
        s.warning = "Check the log.";
        assert_eq!(indicator(&s), "attention");
        s.warning = "";
        s.running = Some(false);
        s.connected = false;
        assert_eq!(indicator(&s), "offline");
        assert_eq!(action(&s, "pause", ""), None);
    }
    #[cfg(feature = "pictures")]
    #[test]
    fn review_headings() {
        crate::pictures::headless();
        for (source, name) in [(crate::TRAY, "Tray"), (crate::PREVIEW, "Preview")] {
            let w = crate::compile(source)
                .unwrap()
                .component(name)
                .unwrap()
                .create()
                .unwrap();
            let mut s = Snapshot::default();
            bind(&w, &s, "", false, false, None).unwrap();
            let unmatched = w.get_property("current").unwrap();
            s.current = Some("Custom layout".into());
            bind(&w, &s, "", false, false, None).unwrap();
            assert_ne!(unmatched, w.get_property("current").unwrap());
        }
    }
    #[cfg(feature = "pictures")]
    #[test]
    fn review_wide_heading() {
        crate::pictures::headless();
        let w = crate::compile(crate::PREVIEW)
            .unwrap()
            .component("Preview")
            .unwrap()
            .create()
            .unwrap();
        let wide = format!("{}Z", "W".repeat(63));
        let s = Snapshot {
            current: Some(wide.clone()),
            ..Default::default()
        };
        for compact in [true, false] {
            w.set_property("compact", compact.into()).unwrap();
            bind(&w, &s, "", false, false, None).unwrap();
            assert_eq!(w.get_property("current").unwrap(), text(&wide));
            let heading = SharedString::try_from(w.get_property("heading").unwrap()).unwrap();
            assert!(heading.starts_with('W') && heading.contains('…') && heading.ends_with('Z'));
        }
    }
    #[cfg(feature = "pictures")]
    #[test]
    fn both_surfaces_accept_real_model() {
        crate::pictures::headless();
        for (source, name) in [(crate::TRAY, "Tray"), (crate::PREVIEW, "Preview")] {
            let w = crate::compile(source)
                .unwrap()
                .component(name)
                .unwrap()
                .create()
                .unwrap();
            bind(
                &w,
                &Snapshot::default(),
                "",
                false,
                false,
                Some(crate::adapter::MAINTENANCE),
            )
            .unwrap();
            assert_eq!(w.get_property("busy").unwrap(), Value::Bool(true));
            assert_eq!(w.get_property("extending").unwrap(), Value::Bool(true));
            assert_eq!(
                w.get_property("message").unwrap(),
                text(crate::adapter::MAINTENANCE)
            );
            bind(&w, &Snapshot::default(), "", false, false, None).unwrap();
            assert_eq!(w.get_property("busy").unwrap(), Value::Bool(false));
            assert_eq!(w.get_property("extending").unwrap(), Value::Bool(false));
        }
    }
}
