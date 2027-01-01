use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, PhysicalSize, Rgb8Pixel};
use std::rc::Rc;

const PROOF: &str = r#"
    export component Proof inherits Window {
        background: #0d272d;
        default-font-family: "Helvetica Neue";
        Text { x: 20px; y: 12px; text: "DisplayPort   3440 × 1440"; font-size: 15px; color: #e9f4f3; }
        Path {
            width: 220px; height: 46px;

            x: 20px; y: 40px;
            commands: "M 0 42 C 105 42 110 0 220 0";
            stroke: #ffb27d; stroke-width: 5px; stroke-line-cap: round;
        }
        Path {
            width: 220px; height: 46px;

            x: 20px; y: 106px;
            commands: "M 0 0 C 105 0 110 42 220 42";
            stroke: #9dbcbd; stroke-width: 3px; stroke-line-cap: round;
            stroke-dash-array: [6px, 7px];
        }
        Rectangle {
            x: 258px; y: 40px; width: 110px; height: 65px;
            background: #ffb27d; border-radius: 9px;
            Text { text: "144 Hz"; font-size: 14px; color: #351704; horizontal-alignment: center; vertical-alignment: center; }
        }
        Rectangle {
            x: 258px; y: 120px; width: 110px; height: 48px;
            border-color: #9dbcbd; border-width: 2px; border-radius: 9px;
            Text { text: "Off"; font-size: 13px; color: #9dbcbd; horizontal-alignment: center; vertical-alignment: center; }
        }
    }
"#;

#[derive(Default, Clone)]
struct Clock(Rc<std::cell::Cell<u64>>);
impl Clock {
    fn advance(&self, ms: u64) {
        self.0.set(self.0.get() + ms);
        slint::platform::update_timers_and_animations();
    }
}
struct Offscreen(Rc<MinimalSoftwareWindow>, Clock);
impl Platform for Offscreen {
    fn duration_since_start(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.1.0.get())
    }
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

pub fn render() -> Result<(), Box<dyn std::error::Error>> {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let clock = Clock::default();
    slint::platform::set_platform(Box::new(Offscreen(window.clone(), clock.clone())))?;
    clock.advance(1);
    let tray = crate::compile(crate::TRAY)?
        .component("Tray")
        .ok_or("missing tray")?
        .create()?;
    let icon = slint::Image::load_from_svg_data(include_bytes!("icon.svg"))?;
    assert!(icon.to_rgba8().is_some());
    tray.set_property("symbol", icon.into())?;
    tray.set_callback("open-window", |_| slint_interpreter::Value::Void)?;
    tray.set_callback("quit-ui", |_| slint_interpreter::Value::Void)?;
    drop(tray);
    let result = crate::compile(PROOF)?;
    let proof = result.component("Proof").ok_or("missing proof")?.create()?;
    proof.show()?;
    for percent in [100, 150, 200] {
        save(&window, percent, (390, 190), &format!("proof-{percent}"))?;
    }
    proof.hide()?;
    drop(proof);
    use crate::{adapter, status::Snapshot, view};
    use serde_json::json;
    std::fs::create_dir_all("target/tray-27")?;
    let preview = crate::compile(crate::PREVIEW)?
        .component("Preview")
        .ok_or("missing preview")?;
    let question = crate::compile(crate::QUESTION)?
        .component("Question")
        .ok_or("missing question")?;
    let sheet = crate::compile(include_str!("sheet.slint"))?
        .component("Sheet")
        .ok_or("missing sheet")?;
    let base = Snapshot {
        running: Some(true),
        connected: true,
        started: true,
        verified: true,
        registered: Some(true),
        mqtt: true,
        settings: crate::status::Settings::Loaded(std::sync::Arc::new(json!({
            "revision":"opaque",
            "settings":{"profiles":{
                "dp_only":{"unattended":true,"display_name":"DisplayPort only"},
                "hdmi_only":{"display_name":"HDMI only"},
                "current":{"display_name":"All displays"}
            }},
            "effective_mqtt":{"host":"broker.example","username":"desktop","port":8883,"tls":true,"device_id":"my-pc"},
            "password_stored":true
        }))),
        config_revision: Some("opaque".into()),
        current: Some("dp_only".into()),
        details: vec![
            "DisplayPort, 144 Hz".into(),
            "HDMI, 85 Hz".into(),
            "All displays on".into(),
        ],
        profiles: vec!["dp_only".into(), "hdmi_only".into(), "current".into()],
        path: Some(r"C:\Example\config.toml".into()),
        displays: example(),
        ..Snapshot::default()
    };
    let mut cases = Vec::new();
    for name in [
        "connected",
        "setup-displays",
        "setup-active",
        "setup-profiles",
        "setup-single",
        "setup-equal",
        "setup-broker",
        "setup-grants",
        "setup-access",
        "setup-startup",
        "setup-startup-saved",
        "setup-access-saved",
        "setup-ready",
        "setup-local",
        "setup-failed",
        "setup-conflict",
        "home",
        "home-long",
        "home-names",
        "manage-names",
        "home-cleared",
        "home-missing-password",
        "home-password-retry",
        "home-tested",
        "home-failed",
        "home-plain",
        "home-port",
        "home-port-encrypted",
        "home-device-copied",
        "home-discovery",
        "home-copied",
        "home-copy-failed",
        "home-device-copy-failed",
        "setup-entered",
        "setup-plain",
        "setup-tested",
        "home-conflict",
        "home-confirm",
        "home-restart",
        "home-replace",
        "home-remove",
        "home-retry",
        "home-access",
        "home-new",
        "home-unreadable",
        "home-invalid",
        "long-about",
        "manage",
        "rename",
        "delete",
        "capture",
        "startup",
        "contrast",
        "contrast-home",
        "contrast-about",
        "kept",
        "offline",
        "maintenance",
        "maintenance-start",
        "maintenance-unknown",
        "slow",
        "extend-slow",
        "kept-warning",
        "unconfirmed",
        "pid-warning",
        "paused",
        "paused-no-start",
        "starting",
        "attention",
        "missing",
        "invalid",
        "mismatch",
        "no-sibling",
        "loading",
        "no-status",
        "local",
        "unknown",
        "many",
        "one",
        "both",
        "busy",
        "verifying",
        "unchanged",
        "all-on",
        "timeout",
        "wrong-output",
        "session",
        "failed",
        "changed",
        "rolled-back",
        "storage",
        "tls",
        "insecure",
        "startup-failure",
        "registration-error",
        "hint-error",
        "unknown-start",
        "invalid-read",
        "switching",
        "restoring",
        "extending",
        "restored",
        "unsaved",
        "refused",
        "recovery",
        "startup-moved",
        "path-conflict",
        "folder-warning",
        "request-warning",
        "log",
        "log-empty",
        "about",
        "focus",
        "hover",
        "pressed",
    ] {
        let mut s = base.clone();
        let mut msg = "";
        if name.starts_with("setup-") {
            s.profiles.rotate_right(1);
            s.details.rotate_right(1);
            s.current = Some("current".into());
            s.displays[0]["name"] = json!("Studio");
            s.displays[1]["name"] = json!("Office");
            if name != "setup-active" && name != "setup-single" {
                s.displays[1]["active"] = true.into();
                s.displays[1]["mode"] =
                    json!({"resolution":{"width":1920,"height":1080},"refresh":[85,1]});
            }
            if !matches!(
                name,
                "setup-access"
                    | "setup-startup"
                    | "setup-ready"
                    | "setup-startup-saved"
                    | "setup-access-saved"
            ) {
                s.connected = false;
                s.mqtt = false;
                s.running = Some(false);
                s.started = false;
                s.config_revision = None;
            }
            s.registered = Some(name == "setup-ready");
            if name == "setup-ready"
                && let crate::status::Settings::Loaded(doc) = &mut s.settings
            {
                std::sync::Arc::make_mut(doc)["settings"]["profiles"]["current"]["unattended"] =
                    json!(true);
            }
            if matches!(name, "setup-displays" | "setup-active") {
                s.settings = crate::status::Settings::Missing;
                s.profiles.clear();
                s.current = None;
            }
            if name == "setup-equal" {
                s.profiles[1] = "Studio".into();
                s.profiles[2] = "Office".into();
                s.details[1] = "HDMI, 144 Hz".into();
                s.details[2] = "HDMI, 85 Hz".into();
                s.displays[0]["technology"] = json!("hdmi");
            }
            if name == "setup-single" {
                s.profiles.remove(0);
                s.profiles.truncate(1);
                s.details.remove(0);
                s.displays.truncate(1);
            }
        }
        match name {
            "setup-startup-saved" | "setup-access-saved" => {
                s.warning = if name == "setup-startup-saved" {
                    s.settings = crate::status::Settings::Unavailable;
                    crate::text::CONFIG_IO
                } else {
                    crate::text::STARTUP_FAILED
                };
                msg = crate::text::SAVED_WARNING;
            }
            "long-about" => {
                s.path = Some(
                    format!(r"C:\Example\{}config.toml", "Long folder name\\".repeat(65)).into(),
                );
            }
            "home-unreadable" | "home-invalid" => {
                s.mqtt = false;
                s.connected = false;
                s.profiles.clear();
                if name == "home-invalid" {
                    s.settings = crate::status::Settings::Invalid;
                    s.warning = crate::text::INVALID_SETTINGS;
                } else {
                    s.settings = crate::status::Settings::Unavailable;
                    s.warning = crate::text::CONFIG_IO;
                }
            }
            "home-missing-password" => {
                if let crate::status::Settings::Loaded(doc) = &mut s.settings {
                    std::sync::Arc::make_mut(doc)["password_stored"] = json!(false);
                }
                s.connected = false;
            }
            "home-restart" => {
                s.connected = false;
                s.config_revision = Some("older".into());
            }
            "home-new" => {
                s.connected = false;
                s.mqtt = false;
                s.started = false;
                s.running = Some(false);
            }
            "home-long" => {
                s.settings = crate::status::Settings::Loaded(std::sync::Arc::new(
                    json!({"effective_mqtt":{"host":"very-long-address.example","username":"long name ".repeat(18),"device_id":"a".repeat(64),"port":1883,"tls":false},"password_stored":null}),
                ))
            }
            "maintenance-start" | "maintenance-unknown" => s = Snapshot::default(),
            "slow" => msg = crate::SLOW,
            "extend-slow" => msg = adapter::EXTEND_SLOW,
            "kept-warning" => msg = crate::confirm::WARNING,
            "unconfirmed" => msg = crate::confirm::UNKNOWN,
            "offline" => s.connected = false,
            "paused" | "paused-no-start" => {
                s.connected = false;
                s.running = Some(false);
                s.registered = Some(name == "paused");
            }
            "starting" => {
                s.connected = false;
                s.started = false;
            }
            "attention" => {
                s.connected = false;
                s.warning = "The broker refused sign-in. Check the user name and stored password.";
            }
            "missing" | "invalid" | "local" => {
                s.running = Some(false);
                s.connected = false;
                s.registered = Some(false);
                s.mqtt = false;
                if name != "local" {
                    s.settings = if name == "invalid" {
                        crate::status::Settings::Invalid
                    } else {
                        crate::status::Settings::Missing
                    };
                    s.profiles.clear();
                    s.current = None;
                }
                if name == "invalid" {
                    s.warning = crate::text::INVALID_SETTINGS
                }
            }
            "loading" | "no-sibling" | "mismatch" => {
                s = Snapshot {
                    warning: match name {
                        "no-sibling" => adapter::MISSING,
                        "mismatch" => "The program versions differ. Reinstall Display2MQTT.",
                        _ => "",
                    },
                    ..Snapshot::default()
                }
            }
            "no-status" => {
                s.connected = false;
                s.running = None;
                s.current = None;
                s.profiles.clear();
                s.path = None;
                s.mqtt = false;
                s.settings = crate::status::Settings::Unavailable;
                s.warning = "Cannot read background status. Check the log and retry.";
            }
            "unknown" => s.current = None,
            "one" => s.displays.truncate(1),
            "home-names" | "manage-names" => {
                s.profiles[0] = "W".repeat(64);
                s.profiles[1] =
                    "A very long profile name for a desk with six studio displays".into();
            }
            "many" => {
                s.profiles[0] = format!("{}Z", "W".repeat(63));
                s.current = Some(s.profiles[0].clone());
                s.profiles.extend((4..=9).map(|i| format!("Layout {i}")));
                s.details.resize(9, "HDMI, 60 Hz".into());
                s.displays = s.displays.iter().cycle().take(6).cloned().collect();
                for extra in &mut s.displays[2..] {
                    extra["primary"] = json!(false);
                }
            }
            "both" => {
                s.current = Some("current".into());
                s.displays[1] = json!({"technology":"hdmi","active":true,"mode":{"refresh":[60000,1001],"resolution":{"width":1920,"height":1080}}});
            }
            "busy" => msg = adapter::problem(9),
            "verifying" => msg = "Verifying the layout…",
            "unchanged" => msg = "This layout is already active.",
            "all-on" => {
                s.current = None;
                s.displays[1] = json!({"technology":"hdmi","active":true,"mode":{"refresh":[60,1],"resolution":{"width":1920,"height":1080}}});
                msg = "All displays are on.";
            }
            "timeout" => msg = adapter::TIMEOUT,
            "wrong-output" => msg = adapter::INVALID,
            "session" => msg = adapter::problem(8),
            "failed" => msg = adapter::problem(1),
            "changed" => msg = adapter::problem(4),
            "rolled-back" => msg = adapter::problem(6),
            "storage" => msg = crate::text::STORAGE_WARNING,
            "tls" => {
                s.connected = false;
                s.warning = "The encrypted connection failed. Check the broker certificate.";
            }
            "insecure" => {
                msg = "The broker connection is unencrypted. Enable encryption in Settings."
            }
            "startup-failure" => s.warning = "The last background start failed. Check the log.",
            "registration-error" => {
                s.registered = None;
                s.warning = "Cannot check start at sign-in. Check the program folder.";
            }
            "hint-error" => s.warning = crate::text::HINT_FAILED,
            "unknown-start" => {
                s.connected = false;
                s.started = false;
                s.path = None;
                s.profiles.clear();
                s.warning = "Waiting for background status. Check the log if this continues.";
            }
            "invalid-read" => {
                s.displays.clear();
                s.current = None;
                s.warning = adapter::INVALID;
            }
            "switching" => msg = "Working…",
            "restoring" => msg = "Restoring the previous layout…",
            "extending" => msg = "Turning all displays on…",
            "restored" => msg = "The previous layout was restored.",
            "kept" => msg = crate::confirm::KEPT,
            "unsaved" => msg = crate::confirm::UNSAVED,
            "refused" => msg = adapter::problem(5),
            "recovery" => msg = adapter::problem(7),
            "startup-moved" => {
                s.warning = "The startup program moved. Register it again from this folder."
            }
            "path-conflict" => {
                s.warning =
                    "Sign-in uses another configuration. Check Settings before changing startup."
            }
            _ => {}
        }
        cases.push((name, s, msg))
    }
    let mut gallery = String::from(
        r#"<!doctype html><meta charset="utf-8"><title>Display2MQTT · Settings and tray review</title>
<style>body{background:#e6efee;color:#0c2a30;font:16px system-ui;margin:32px}section{display:flex;gap:12px;align-items:flex-start}a{max-width:49%}img{max-width:100%;border-radius:8px}h2{font-size:17px;margin-top:32px}</style>
<h1>Display2MQTT · Settings and tray review</h1><p>Mac software renders · Contrast examples use simulated system colours · Select any picture for its original size. Menu studies illustrate wording and icons. Windows draws the native menu.</p>"#,
    );
    let mut frame = |scale, size, name: &str| {
        save(&window, scale, size, name)?;
        if let Some(label) = name
            .strip_prefix("tray-27/")
            .and_then(|n| n.strip_suffix("-light"))
        {
            gallery.push_str(&format!("<h2>{label}</h2><section>"));
            for theme in ["light", "dark"] {
                let path = format!("{label}-{theme}.png");
                assert!(std::path::Path::new("target/tray-27").join(&path).is_file());
                gallery.push_str(&format!(r#"<a href="{path}"><img loading="lazy" src="{path}" alt="{label} {theme}"></a>"#));
            }
            gallery.push_str("</section>");
        }
        Ok::<(), Box<dyn std::error::Error>>(())
    };
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        for (name, s, msg) in &cases {
            for compact in [true, false] {
                if compact
                    && (name.starts_with("setup-")
                        || name.starts_with("home")
                        || matches!(
                            *name,
                            "manage" | "manage-names" | "rename" | "delete" | "capture"
                        ))
                {
                    continue;
                }
                if compact && matches!(*name, "about" | "long-about" | "log" | "log-empty") {
                    continue;
                }
                if compact
                    && matches!(
                        *name,
                        "home" | "home-long" | "startup" | "contrast-home" | "contrast-about"
                    )
                {
                    continue;
                }
                let w = preview.create()?;
                use crate::setup::Stage;
                let step = match *name {
                    "setup-active" | "setup-displays" => Stage::Create,
                    "setup-single" | "setup-equal" | "setup-profiles" => Stage::Profiles,
                    "setup-broker" | "setup-grants" | "setup-failed" | "setup-conflict"
                    | "setup-entered" | "setup-plain" | "setup-tested" => Stage::Broker,
                    "setup-access" | "setup-access-saved" => Stage::Access,
                    "setup-startup" | "setup-startup-saved" => Stage::Startup,
                    "setup-ready" | "setup-local" => Stage::Ready,
                    _ => Stage::Off,
                };
                let stage = step.id();
                w.set_property("stage", view::text(stage))?;
                let page = match *name {
                    _ if step != Stage::Off => step.page(),
                    n if n.starts_with("home") || n == "contrast-home" => "home",
                    "manage" | "manage-names" | "rename" | "delete" | "capture" => "manage",
                    "startup" => "startup-page",
                    _ => "settings",
                };
                w.set_property("page", view::text(page))?;
                if name.starts_with("contrast") {
                    view::theme(&w, Some(contrast(dark)))?;
                }
                w.invoke("review-theme", &[dark.into()])?;
                w.set_property("font", view::text("Helvetica Neue"))?;
                w.set_property("compact", compact.into())?;
                w.set_property("dark", dark.into())?;
                w.set_property("about", name.ends_with("about").into())?;
                w.set_property("logging", name.starts_with("log").into())?;
                w.set_property("log-text",view::text(if *name=="log"{"5 minutes ago   Layout changed · 231ms\n6 minutes ago   Home Assistant control started\n7 minutes ago   Display2MQTT started"}else{crate::text::EMPTY_LOG}))?;
                if name.ends_with("warning") {
                    let warning = match *name {
                        "pid-warning" => crate::PID_WARNING,
                        "folder-warning" => crate::NO_FOLDER,
                        _ => crate::text::REQUEST_FAILED,
                    };
                    w.set_property("warning", view::text(warning))?;
                }
                view::bind(
                    &w,
                    s,
                    msg,
                    matches!(
                        *name,
                        "slow"
                            | "extend-slow"
                            | "switching"
                            | "extending"
                            | "restoring"
                            | "verifying"
                    ),
                    *name == "extending",
                    match *name {
                        "maintenance" | "maintenance-start" => Some(adapter::MAINTENANCE),
                        "maintenance-unknown" => Some(adapter::UNKNOWN_MAINTENANCE),
                        _ => None,
                    },
                )?;
                if matches!(page, "home" | "manage")
                    && matches!(s.settings, crate::status::Settings::Loaded(_))
                {
                    let mut sample = s.clone();
                    if let crate::status::Settings::Loaded(doc) = &mut sample.settings {
                        let d = std::sync::Arc::make_mut(doc);
                        d["revision"] = json!("picture");
                        d["profile_order"] = json!(sample.profiles);
                        if sample.mqtt {
                            d["settings"]["mqtt"] = d["effective_mqtt"].clone();
                        } else {
                            d["effective_mqtt"] = json!(null);
                            d["password_stored"] = json!(null);
                        }
                        let grants = *name == "setup-grants" || stage.is_empty() && sample.mqtt;
                        for key in &sample.profiles {
                            d["settings"]["profiles"][key]["unattended"] =
                                json!(grants && key != "current");
                        }
                    }
                    if let crate::status::Settings::Loaded(doc) = &mut sample.settings {
                        let d = std::sync::Arc::make_mut(doc);
                        if matches!(*name, "home-plain" | "home-port-encrypted") {
                            d["effective_mqtt"]["tls"] = json!(false);
                            d["effective_mqtt"]["port"] = json!(1883);
                            d["settings"]["mqtt"] = d["effective_mqtt"].clone();
                        }
                        if *name == "home-long" {
                            d["effective_mqtt"]["topic_prefix"] = json!(
                                "building/floor/office/large-displays/desk-with-two-connected-screens"
                            );
                            d["settings"]["mqtt"]["topic_prefix"] =
                                d["effective_mqtt"]["topic_prefix"].clone();
                        }
                        if *name == "home-discovery" {
                            d["settings"]["mqtt"]["discovery"] = json!({"enabled":true});
                        }
                    }
                    let mut e = crate::editor::Editor::new(&sample).unwrap();
                    if stage == "broker" {
                        e.edit("device", "gaming-pc");
                    }
                    if page == "manage" {
                        e.mode = "manage";
                        if !name.starts_with("manage") {
                            e.edit(name, if *name == "capture" { "" } else { "dp_only" })
                        }
                    }
                    match *name {
                        "home-port-encrypted" => e.edit("encrypt", ""),
                        "setup-entered" => {
                            e.edit("user", "desktop");
                            e.edit("replace", "");
                            e.edit("key", "fixture");
                        }
                        "home-tested" | "setup-tested" | "setup-grants" => {
                            e.dirty = true;
                            let _=e.run("test",|_,_|Ok(json!({"reachable":true,"login":true,"subscribe":true,"publish":"unverified","tls":"verified"})));
                            if *name == "setup-grants" {
                                let reason = e.run("save", |_, _| unreachable!()).unwrap_err();
                                e.failed(reason);
                            }
                        }
                        "home-port" | "setup-plain" | "home-failed" | "setup-failed" => {
                            if *name == "home-port" {
                                e.edit("port", "8884");
                                e.edit("user", "");
                            }
                            let _ = e.run("test", |_, _| Ok(json!({"code":"tls_failed"})));
                            e.dirty = true;
                            e.failed(crate::text::TLS_FAILED);
                            if matches!(*name, "setup-plain" | "home-port") {
                                e.edit("plain", "")
                            }
                        }
                        "home-conflict" | "setup-conflict" => e.failed(crate::text::CONFLICT),
                        "home-confirm" => {
                            e.edit("allow", "current");
                            let _ =
                                e.run("save", |_, _| Ok(json!({"code":"profile_mqtt_enabled"})));
                            e.failed(crate::text::CONFIRM_CHANGE);
                        }
                        "home-replace" => e.edit("replace", ""),
                        "home-remove" => e.edit("remove", ""),
                        "home-cleared" | "home-password-retry" => {
                            e.edit("host", "new.example");
                            if *name == "home-password-retry" {
                                e.edit("replace", "");
                                e.edit("key", "fixture");
                            } else {
                                e.edit("user", "");
                            }
                            e.run("test",|_,_|Ok(json!({"reachable":true,"login":true,"subscribe":true,"publish":"unverified","tls":"verified"})))?;
                            let reason=e.run("save",|args,_|match args[1]{
                                "write" if *name=="home-cleared"=>Ok(json!({"code":"password_restore_failed"})),
                                "write" if *name=="home-password-retry"=>Ok(json!({"changed":true,"revision":"next","restart_required":true,"warnings":[]})),
                                _=>Err(adapter::INVALID),
                            }).unwrap_err();
                            e.failed(reason);
                            assert_eq!(
                                e.message,
                                if *name == "home-cleared" {
                                    crate::text::RESTORE_FAILED
                                } else {
                                    crate::text::PASSWORD_RETRY
                                }
                            );
                        }
                        "home-retry" => {
                            e.retry_start = true;
                            e.failed(crate::text::RESTART_RETRY);
                        }
                        "home-new" | "setup-broker" => e.edit("device", "gaming-pc"),
                        _ => {}
                    }
                    e.bind(&w)?;
                    let copy = match *name {
                        "home-copied" => "copy-prefix",
                        "home-device-copied" => "copy-device",
                        "home-copy-failed" => "prefix-failed",
                        "home-device-copy-failed" => "device-failed",
                        _ => "",
                    };
                    w.set_property("copy-state", view::text(copy))?;
                    if matches!(*name, "home-access" | "home-names" | "home-discovery") {
                        w.set_property("broker-offset", (-270).into())?;
                    }
                }
                w.show()?;
                if name.ends_with("about") {
                    w.invoke("focus-credit", &[])?;
                }
                let (surface, size) = if compact {
                    let slint_interpreter::Value::Number(h) = w.get_property("frame-height")?
                    else {
                        return Err("missing panel height".into());
                    };
                    ("panel", (336, h as u32))
                } else {
                    ("window", (930, 590))
                };
                let pos = if compact { (70., 241.) } else { (560., 458.) };
                let position = slint::LogicalPosition::new(pos.0, pos.1);
                if matches!(*name, "hover" | "pressed" | "focus") {
                    window.dispatch_event(WindowEvent::PointerMoved { position });
                    if *name != "hover" {
                        window.dispatch_event(WindowEvent::PointerPressed {
                            position,
                            button: slint::platform::PointerEventButton::Left,
                        });
                    }
                    if *name == "focus" {
                        window.dispatch_event(WindowEvent::PointerReleased {
                            position,
                            button: slint::platform::PointerEventButton::Left,
                        });
                    }
                }
                frame(100, size, &format!("tray-27/{surface}-{name}-{theme}"))?;
                if *name == "kept" {
                    w.invoke("pulse", &[])?;
                    let _ = w.get_property("light")?;
                    clock.advance(125);
                    assert!(
                        matches!(w.get_property("light")?,slint_interpreter::Value::Number(t) if t>0. && t<1.)
                    );
                    frame(100, size, &format!("tray-27/{surface}-pulse-{theme}"))?;
                    clock.advance(125);
                    assert_eq!(
                        w.get_property("light")?,
                        slint_interpreter::Value::Number(0.)
                    );
                }
                if page == "home" {
                    frame(
                        100,
                        (930, 440),
                        &format!("tray-27/window-{name}-short-{theme}"),
                    )?;
                    if !name.starts_with("contrast") {
                        view::theme(&w, Some(contrast(dark)))?;
                        frame(
                            100,
                            size,
                            &format!("tray-27/window-{name}-contrast-{theme}"),
                        )?;
                        frame(
                            100,
                            (930, 440),
                            &format!("tray-27/window-{name}-short-contrast-{theme}"),
                        )?;
                        view::theme(&w, None)?;
                    }
                } else if !stage.is_empty() {
                    frame(
                        200,
                        (930, 440),
                        &format!("tray-27/window-{name}-short-{theme}"),
                    )?;
                }
                if matches!(
                    *name,
                    "connected"
                        | "home"
                        | "startup"
                        | "about"
                        | "many"
                        | "home-long"
                        | "log"
                        | "manage"
                        | "home-failed"
                        | "long-about"
                ) {
                    if !compact && page != "home" {
                        frame(
                            200,
                            (930, 460),
                            &format!("tray-27/window-{name}-short-{theme}"),
                        )?;
                    }
                    for scale in [125, 150, 175, 200] {
                        frame(
                            scale,
                            size,
                            &format!("tray-27/{surface}-{name}-{scale}-{theme}"),
                        )?;
                    }
                }
                let weak = w.as_weak();
                w.hide()?;
                drop(w);
                assert!(weak.upgrade().is_none(), "hidden window retained");
            }
        }
        for seconds in [15, 1] {
            let w = question.create()?;
            w.set_property("dark", dark.into())?;
            w.set_property("profile", view::text(base.label("hdmi_only")))?;
            w.set_property("seconds", seconds.into())?;
            w.show()?;
            frame(
                100,
                (430, 215),
                &format!("tray-27/question-{seconds}-{theme}"),
            )?;
            if seconds == 15 {
                w.set_property("profile", view::text(&format!("{}Z", "W".repeat(63))))?;
                frame(100, (430, 215), &format!("tray-27/question-wide-{theme}"))?;
                w.set_property("profile", view::text(base.label("hdmi_only")))?;
                view::theme(&w, Some(contrast(dark)))?;
                frame(
                    100,
                    (430, 215),
                    &format!("tray-27/question-contrast-{theme}"),
                )?;
            }
            w.hide()?;
        }
        for (kind, name) in [
            (std::io::ErrorKind::Other, "startup-error"),
            (std::io::ErrorKind::TimedOut, "startup-timeout"),
        ] {
            let w = crate::notice(crate::startup_error(kind))?;
            w.set_property("dark", dark.into())?;
            w.show()?;
            frame(100, (430, 110), &format!("tray-27/{name}-{theme}"))?;
            w.hide()?;
        }
        for (name, s, _) in cases
            .iter()
            .filter(|(n, _, _)| matches!(*n, "connected" | "paused" | "no-status" | "invalid"))
        {
            let w = sheet.create()?;
            w.set_property("dark", dark.into())?;
            for kind in ["connected", "attention", "offline"] {
                w.set_property(kind, view::icon(kind)?.into())?;
            }
            w.set_property("quit-label", view::text(view::quit_label(s)))?;
            w.set_property(
                "control",
                view::text(if s.running == Some(true) {
                    "Pause Home Assistant control"
                } else {
                    "Resume Home Assistant control"
                }),
            )?;
            w.set_property(
                "current",
                view::text(
                    s.current
                        .as_deref()
                        .map(|k| s.label(k))
                        .unwrap_or("Custom layout"),
                ),
            )?;
            w.set_property("registered", (s.registered == Some(true)).into())?;
            w.show()?;
            frame(
                100,
                (430, 470),
                &format!("tray-27/menu-study-{name}-{theme}"),
            )?;
            w.hide()?;
        }
    }
    std::fs::write("target/tray-27/index.html", gallery)?;
    Ok(())
}

fn contrast(dark: bool) -> [[u8; 3]; 4] {
    if dark {
        [[0; 3], [255; 3], [255, 255, 0], [0; 3]]
    } else {
        [[255; 3], [0; 3], [0, 0, 128], [255; 3]]
    }
}

fn save(
    window: &MinimalSoftwareWindow,
    percent: u32,
    size: (u32, u32),
    name: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let scale_factor = percent as f32 / 100.;
    let (width, height) = (size.0 * percent / 100, size.1 * percent / 100);
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
    window.set_size(PhysicalSize::new(width, height));
    let mut pixels = vec![Rgb8Pixel::default(); (width * height) as usize];
    window.request_redraw();
    assert!(window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, width as usize);
    }));
    check_frame(name, percent as usize, width as usize, &pixels);
    let file = std::fs::File::create(format!("target/{name}.png"))?;
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_compression(png::Compression::Fastest);
    encoder.set_color(png::ColorType::Rgb);
    let mut writer = encoder.write_header()?;
    let bytes: Vec<_> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
    writer.write_image_data(&bytes)?;
    writer.finish()?;
    Ok(())
}

fn example() -> Vec<serde_json::Value> {
    use display2mqtt_core::{sim::SimBackend, *};
    let outputs = [Technology::DisplayPort, Technology::Hdmi]
        .into_iter()
        .enumerate()
        .map(|(i, technology)| Output {
            key: OutputKey::new(1, i as u32),
            identity: OutputIdentity {
                technology,
                hardware_id: None,
                friendly_name: None,
                device_path: None,
                adapter_path: None,
                connector_instance: None,
            },
            active: (i == 0).then_some(ActiveState {
                mode: DisplayMode {
                    resolution: Resolution {
                        width: 3440,
                        height: 1440,
                    },
                    refresh: RefreshRate::new(144, 1).unwrap(),
                },
                position: Position { x: 0, y: 0 },
                primary: true,
                preferences: None,
                timing: None,
            }),
            hdr_enabled: None,
        })
        .collect();
    let topology = SimBackend::new(Topology { outputs }).current_topology();
    topology.outputs.iter().map(|o|serde_json::json!({"active":o.active.is_some(),"technology":o.identity.technology,"mode":o.active.as_ref().map(|a|a.mode),"primary":o.active.as_ref().is_some_and(|a|a.primary)})).collect()
}

// Sample geometry, not a font-dependent golden image. A Path without explicit
// bounds expands to the window and clips the far end of each cable.
fn check_frame(name: &str, percent: usize, stride: usize, pixels: &[Rgb8Pixel]) {
    let point = |x: usize, y: usize| pixels[y * stride + x];
    if name.contains("-contrast") {
        let [bg, ..] = contrast(name.ends_with("-dark"));
        let c = point(218, 4);
        assert_eq!([c.r, c.g, c.b], bg);
    } else if name.starts_with("tray-27/window-") {
        assert_ne!(
            point(4, 4),
            point(215 * percent / 100, 4),
            "sidebar must stay on the left"
        );
    }
    if name == "tray-27/window-both-dark" {
        assert!(
            (360..377).any(|y| point(690, y) != point(656, 300)
                && (737..781).all(|x| point(x, y) == point(656, 300))),
            "lower stand cut off"
        );
    }
    if name == "tray-27/panel-connected-dark" {
        for x in 64..206 {
            assert!(
                (73..100).any(|y| point(x, y).r > 225),
                "broken live cable at {x}"
            );
        }
    }
    if name.starts_with("proof-") {
        let scale = |v| v * percent / 100;
        let coverage = |x, top, bottom| {
            (scale(top)..scale(bottom))
                .filter(|&y| point(scale(x), y).r > 80)
                .count()
        };
        let solid = coverage(226, 38, 90);
        assert!(solid.abs_diff(scale(5)) <= 1, "5 px cable at {percent}%");
        let dashes: Vec<_> = (25..235).map(|x| coverage(x, 100, 160)).collect();
        assert!(dashes.iter().max().unwrap().abs_diff(scale(3)) <= 1);
        assert!(
            dashes
                .windows(2)
                .filter(|pair| pair[0] == 0 && pair[1] > 0)
                .count()
                >= 12
        );
        assert!(
            (scale(10)..scale(34))
                .any(|y| (scale(20)..scale(240)).any(|x| (30..200).contains(&point(x, y).r))),
            "antialiased text"
        );
    } else {
        assert!(
            pixels.iter().filter(|p| **p != pixels[0]).count() > 100,
            "blank frame {name}"
        );
    }
}
// Expose the actual Window.icon binding to the headless interpreter tests.
#[cfg(test)]
pub fn observe_window_icon(source: &str) -> String {
    source.replace(
        "inherits Window {",
        "inherits Window { out property <image> observed-icon: root.icon;",
    )
}

#[cfg(test)]
pub fn headless() {
    // Setup remains open while the confirmation gets its own window.
    struct Headless;
    impl Platform for Headless {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
        }
    }
    slint::platform::set_platform(Box::new(Headless)).unwrap();
}

#[test]
fn choice_contrast() {
    fn luminance(hex: &str) -> f64 {
        let color = u32::from_str_radix(hex, 16).unwrap();
        let linear = |shift: u32| {
            let x = f64::from((color >> shift) & 255) / 255.;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0)
    }
    let choice = include_str!("choice.slint");
    let preview = include_str!("preview.slint");
    let colors = |prefix: &str| {
        let line = choice
            .lines()
            .chain(preview.lines())
            .find(|line| line.contains(prefix))
            .unwrap();
        line.split('#')
            .skip(1)
            .map(|part| &part[..6])
            .collect::<Vec<_>>()
    };
    for i in [0, 1] {
        let check = |fg: &str, bg: &str| {
            let a = luminance(fg) + 0.05;
            let b = luminance(bg) + 0.05;
            let ratio = a.max(b) / a.min(b);
            assert!(ratio >= 4.5, "#{fg} on #{bg} gives {ratio}");
        };
        check(
            colors("property <color> fg:")[i],
            colors("property <color> accent:")[i],
        );
        for fg in [
            colors("property <color> ink:")[i],
            colors("property <color> muted:")[i],
        ] {
            for bg in [
                colors("background: Theme.surface(dark ?")[i],
                colors("width: 205px; background")[i],
                colors("active-page ? Theme.surface(dark")[i],
                colors("touch.has-hover ? Theme.surface(dark")[i],
                colors("background: touch.pressed")[i],
            ] {
                check(fg, bg);
            }
        }
    }
}

#[test]
fn keyboard_reaches_slint_credit() {
    headless();
    let w = crate::compile(crate::PREVIEW)
        .unwrap()
        .component("Preview")
        .unwrap()
        .create()
        .unwrap();
    w.set_property("about", true.into()).unwrap();
    w.show().unwrap();
    for _ in 0..10 {
        w.window().dispatch_event(WindowEvent::KeyPressed {
            text: slint::platform::Key::Tab.into(),
        });
        w.window().dispatch_event(WindowEvent::KeyReleased {
            text: slint::platform::Key::Tab.into(),
        });
        if w.get_property("credit-focused").unwrap() == true.into() {
            break;
        }
    }
    assert_eq!(w.get_property("credit-focused").unwrap(), true.into());
}

#[test]
fn system_contrast_replaces_brand_colours() {
    headless();
    for (name, source) in [("Preview", crate::PREVIEW), ("Question", crate::QUESTION)] {
        let w = crate::compile(source)
            .unwrap()
            .component(name)
            .unwrap()
            .create()
            .unwrap();
        crate::view::theme(&w, Some(contrast(true))).unwrap();
        assert_eq!(
            w.get_global_property("Theme", "contrast").unwrap(),
            true.into()
        );
        assert_eq!(
            w.get_global_property("Theme", "window-bg").unwrap(),
            slint::Color::from_rgb_u8(0, 0, 0).into()
        );
        crate::view::theme(&w, None).unwrap();
        assert_eq!(
            w.get_global_property("Theme", "contrast").unwrap(),
            false.into()
        );
    }
}

#[test]
fn all_user_text_uses_catalogue() {
    let mut found = Vec::new();
    for file in std::fs::read_dir("src").unwrap() {
        let path = file.unwrap().path();
        if !matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("rs" | "slint")
        ) || path.ends_with("pictures.rs")
        {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        for line in source.split("#[test]").next().unwrap().lines() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            for literal in line.split('"').skip(1).step_by(2) {
                // Protocol/component names, hardware standards and internal diagnostics.
                if matches!(
                    literal,
                    "COMPUTERNAME"
                        | "Invalid show request time"
                        | "Invalid show request"
                        | "Segoe UI"
                        | "Could not update the tray message"
                        | "DisplayPort"
                        | "HDMI"
                        | "DVI"
                        | "VGA"
                        | "Unexpected asynchronous UI resource"
                        | "pictures and the simulator must not ship in the Windows release"
                        | "The UI requires Windows. Use --features pictures to render previews."
                        | "Notice"
                        | "missing notice"
                        | "Window unavailable"
                        | "Preview"
                        | "missing preview"
                        | "Tray"
                        | "missing tray"
                        | "Question"
                        | "Missing question"
                        | "Theme"
                ) {
                    continue;
                }
                if literal.starts_with('M')
                    && literal.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
                {
                    continue;
                }
                if literal
                    .split_whitespace()
                    .any(|word| word.len() > 2 && word.chars().all(char::is_alphabetic))
                    && (literal.contains(' ') || literal.starts_with(char::is_uppercase))
                {
                    found.push(literal.to_string());
                }
            }
        }
    }
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn keyboard_scrolls_long_log() {
    headless();
    let w = crate::compile(crate::PREVIEW)
        .unwrap()
        .component("Preview")
        .unwrap()
        .create()
        .unwrap();
    w.set_property("logging", true.into()).unwrap();
    w.set_property("log-text", crate::view::text(&"Layout kept.\n".repeat(80)))
        .unwrap();
    w.show().unwrap();
    let key = |k: slint::platform::Key| {
        w.window()
            .dispatch_event(WindowEvent::KeyPressed { text: k.into() });
        w.window()
            .dispatch_event(WindowEvent::KeyReleased { text: k.into() });
    };
    for _ in 0..10 {
        key(slint::platform::Key::Tab);
        key(slint::platform::Key::DownArrow);
        if matches!(w.get_property("log-offset"),Ok(slint_interpreter::Value::Number(n)) if n < 0.)
        {
            return;
        }
    }
    panic!("Tab and Down never moved the log");
}

#[test]
fn short_window_keeps_controls_visible() {
    headless();
    let w = crate::compile(crate::PREVIEW)
        .unwrap()
        .component("Preview")
        .unwrap()
        .create()
        .unwrap();
    w.show().unwrap();
    w.window().set_size(slint::LogicalSize::new(930., 460.));
    assert_eq!(
        w.get_property("footer-top").unwrap(),
        slint_interpreter::Value::Number(404.)
    );
}

#[test]
fn broker_success_shows_both_lines_at_every_scale() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(window.clone(), Clock::default()))).unwrap();
    // Render an unconstrained reference at the same origin, outside the scroll view.
    let source = format!(
        r#"{}
        if !root.tested: Text {{
            x: 576px; y: 312px; width: 350px; height: 80px;
            text: "✓  Connected and signed in.\nMessage delivery was not tested.";
            color: root.good; font-size: 13px; vertical-alignment: center;
        }}
    }}"#,
        crate::PREVIEW.trim_end().strip_suffix('}').unwrap()
    );
    let w = crate::compile(&source)
        .unwrap()
        .component("Preview")
        .unwrap()
        .create()
        .unwrap();
    for key in ["page", "edit-mode"] {
        w.set_property(key, crate::view::text("home")).unwrap();
    }
    for key in ["editing", "encrypted"] {
        w.set_property(key, true.into()).unwrap();
    }
    w.show().unwrap();
    for percent in [100, 125, 150, 175, 200] {
        let scale = |v: usize| v * percent / 100;
        let width = scale(930);
        window.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: percent as f32 / 100.,
        });
        window.set_size(PhysicalSize::new(width as u32, scale(590) as u32));
        let render = |tested: bool| {
            w.set_property("tested", tested.into()).unwrap();
            let mut pixels = vec![Rgb8Pixel::default(); width * scale(590)];
            window.request_redraw();
            assert!(window.draw_if_needed(|r| {
                r.render(&mut pixels, width);
            }));
            pixels
        };
        let expected = render(false);
        let actual = render(true);
        for (top, bottom) in [(325, 352), (352, 379)] {
            let mut ink = 0;
            for y in scale(top)..scale(bottom) {
                let range = y * width + scale(570)..y * width + scale(875);
                ink += expected[range.clone()].iter().filter(|p| p.r < 200).count();
                assert!(
                    expected[range.clone()] == actual[range],
                    "text mismatch at {percent}% row {y}"
                );
            }
            assert!(ink > 100, "missing line at {percent}%");
        }
    }
}

#[test]
fn broker_failure_and_scrollbar_use_visible_space() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(window.clone(), Clock::default()))).unwrap();
    let w = crate::compile(crate::PREVIEW)
        .unwrap()
        .component("Preview")
        .unwrap()
        .create()
        .unwrap();
    crate::view::theme(&w, Some(contrast(true))).unwrap();
    for (key, value) in [
        ("page", "home"),
        ("edit-mode", "home"),
        ("edit-state", "failed"),
        ("edit-message", crate::text::TLS_FAILED),
        ("probe-error", crate::text::TLS_FAILED),
        ("copy-state", "copy-prefix"),
    ] {
        w.set_property(key, crate::view::text(value)).unwrap();
    }
    for key in ["editing", "encrypted"] {
        w.set_property(key, true.into()).unwrap()
    }
    w.show().unwrap();
    window.set_size(PhysicalSize::new(930, 590));
    let mut pixels = vec![Rgb8Pixel::default(); 930 * 590];
    window.request_redraw();
    assert!(window.draw_if_needed(|r| {
        r.render(&mut pixels, 930);
    }));
    let white = |x: usize, y: usize| pixels[y * 930 + x].r == 255;
    assert!(
        !(30..58).any(|y| (620..870).any(|x| white(x, y))),
        "feedback belongs on the button"
    );
    assert!(
        (376..412).any(|y| (574..870).any(|x| white(x, y))),
        "no error next to test"
    );
    assert!(
        (878..894).any(|x| (147..180).all(|y| white(x, y))),
        "missing contrast thumb"
    );
    window.set_size(PhysicalSize::new(930, 440));
    window.request_redraw();
    assert!(window.draw_if_needed(|r| {
        r.render(&mut pixels[..930 * 440], 930);
    }));
    let slint_interpreter::Value::Number(offset) = w.get_property("broker-offset").unwrap() else {
        panic!()
    };
    assert!(
        offset + 418. <= 371. && offset + 274. >= 106.,
        "warning and error must both fit, offset {offset}"
    );
}

#[test]
fn profile_actions_name_the_layout_and_choices_wrap() {
    let markup = include_str!("preview.slint");
    let buttons = markup
        .split("for label[j] in [Words.tryit")
        .nth(1)
        .unwrap()
        .split("activate =>")
        .next()
        .unwrap();
    assert!(buttons.contains("accessible-label: label +") && buttons.contains("+ name"));
    let title = markup
        .split("profile-title := Text")
        .nth(1)
        .unwrap()
        .split('}')
        .next()
        .unwrap();
    assert!(title.contains("wrap: char-wrap") && !title.contains("elide"));
    assert!(
        include_str!("text/english.slint")
            .contains("Allow Home Assistant to bring back the last working layout")
    );
}

#[test]
fn setup_emergency_works_on_every_short_busy_page() {
    use crate::{setup::Stage::*, view::text};
    headless();
    let w = crate::compile(crate::PREVIEW)
        .unwrap()
        .component("Preview")
        .unwrap()
        .create()
        .unwrap();
    let clicks = Rc::new(std::cell::Cell::new(0));
    let observed = clicks.clone();
    w.set_callback("perform", move |args| {
        assert_eq!(args[0], text("extend"));
        observed.set(observed.get() + 1);
        slint_interpreter::Value::Void
    })
    .unwrap();
    w.show().unwrap();
    w.window().set_size(slint::LogicalSize::new(930., 440.));
    w.set_property("busy", true.into()).unwrap();
    for (i, step) in [Create, Profiles, Broker, Access, Startup, Ready]
        .iter()
        .enumerate()
    {
        w.set_property("stage", text(step.id())).unwrap();
        w.set_property("page", text(step.page())).unwrap();
        w.set_property("editing", true.into()).unwrap();
        w.set_property("edit-mode", text(step.page())).unwrap();
        let position = slint::LogicalPosition::new(85., 370.);
        let button = slint::platform::PointerEventButton::Left;
        w.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        w.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        assert_eq!(clicks.get(), 2 * i + 1);
        w.window()
            .dispatch_event(WindowEvent::KeyPressed { text: " ".into() });
        w.window()
            .dispatch_event(WindowEvent::KeyReleased { text: " ".into() });
        assert_eq!(clicks.get(), 2 * i + 2);
    }
}

#[test]
fn connection_keyboard_reaches_copy_and_both_methods() {
    use crate::view::text;
    use slint_interpreter::Value;
    headless();
    let w = crate::compile(crate::PREVIEW)
        .unwrap()
        .component("Preview")
        .unwrap()
        .create()
        .unwrap();
    for (name, value) in [
        ("page", "home"),
        ("edit-mode", "home"),
        ("stage", "broker"),
        ("device", "desk"),
        ("topic-prefix", "custom"),
    ] {
        w.set_property(name, text(value)).unwrap();
    }
    w.set_property("editing", true.into()).unwrap();
    w.set_property("encrypted", true.into()).unwrap();
    let calls = Rc::new(std::cell::RefCell::new(Vec::new()));
    let record = calls.clone();
    w.set_callback("perform", move |args| {
        if let [Value::String(action), Value::String(value)] = args {
            record
                .borrow_mut()
                .push((action.to_string(), value.to_string()));
        }
        Value::Void
    })
    .unwrap();
    w.show().unwrap();
    w.window().set_size(slint::LogicalSize::new(930., 440.));
    for _ in 0..32 {
        for key in [slint::platform::Key::Tab, slint::platform::Key::Return] {
            w.window()
                .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
            w.window()
                .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
        }
        if calls
            .borrow()
            .contains(&("discovery".into(), "mqtt".into()))
        {
            break;
        }
    }
    for (action, value) in [
        ("copy-device", ""),
        ("copy-prefix", ""),
        ("test", ""),
        ("discovery", "integration"),
        ("discovery", "mqtt"),
    ] {
        assert!(
            calls.borrow().contains(&(action.into(), value.into())),
            "missing {action} {value}"
        );
    }
    assert!(matches!(w.get_property("broker-offset"),Ok(Value::Number(y)) if y<0.));
}

#[test]
fn connection_feedback_stays_beside_the_value() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(window.clone(), Clock::default()))).unwrap();
    let w = crate::compile(crate::PREVIEW)
        .unwrap()
        .component("Preview")
        .unwrap()
        .create()
        .unwrap();
    crate::view::theme(&w, Some(contrast(true))).unwrap();
    for (key, value) in [
        ("page", "home"),
        ("edit-mode", "home"),
        ("device", "desk"),
        ("topic-prefix", "display2mqtt"),
    ] {
        w.set_property(key, crate::view::text(value)).unwrap();
    }
    for key in ["editing", "encrypted"] {
        w.set_property(key, true.into()).unwrap();
    }
    w.show().unwrap();
    window.set_size(PhysicalSize::new(930, 590));
    let render = || {
        let mut pixels = vec![Rgb8Pixel::default(); 930 * 590];
        window.request_redraw();
        assert!(window.draw_if_needed(|r| {
            r.render(&mut pixels, 930);
        }));
        pixels
    };
    let original = render();
    assert!(
        (148..183).all(|y| original[y * 930 + 407].r == 0),
        "prefix has a field border"
    );
    for (state, top) in [
        ("copy-device", 106),
        ("copy-prefix", 148),
        ("device-failed", 106),
        ("prefix-failed", 148),
    ] {
        w.set_property("copy-state", crate::view::text(state))
            .unwrap();
        let pixels = render();
        let mut changed = 0;
        for (i, (a, b)) in original.iter().zip(pixels).enumerate() {
            if *a == b {
                continue;
            }
            let (x, y) = (i % 930, i / 930);
            assert!(
                if state.ends_with("-failed") {
                    (239..407).contains(&x) && (top..top + 42).contains(&y)
                } else {
                    (790..869).contains(&x) && (top..top + 36).contains(&y)
                },
                "unexpected movement at {x},{y}"
            );
            changed += 1;
        }
        assert!(changed > 20, "missing feedback for {state}");
    }
    w.set_property("topic-prefix", crate::view::text(&"w".repeat(62)))
        .unwrap();
    let wrapped = render();
    assert!(
        (170..182).any(|y| (417..475).any(|x| wrapped[y * 930 + x].r == 255)),
        "long prefix must wrap"
    );
    w.set_property("encrypted", false.into()).unwrap();
    window.set_size(PhysicalSize::new(930, 440));
    let _ = render();
    assert_eq!(
        w.get_property("broker-offset").unwrap(),
        0.into(),
        "opening a saved connection must leave both identifiers visible"
    );
}

#[test]
fn connection_port_question_replaces_the_probe() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(window.clone(), Clock::default()))).unwrap();
    let w = crate::compile(crate::PREVIEW)
        .unwrap()
        .component("Preview")
        .unwrap()
        .create()
        .unwrap();
    crate::view::theme(&w, Some(contrast(true))).unwrap();
    for (key, value) in [
        ("page", "home"),
        ("edit-mode", "home"),
        ("port", "8884"),
        ("edit-state", "failed"),
        ("probe-error", crate::text::TLS_FAILED),
    ] {
        w.set_property(key, crate::view::text(value)).unwrap();
    }
    for key in ["editing", "choosing-port"] {
        w.set_property(key, true.into()).unwrap();
    }
    w.show().unwrap();
    window.set_size(PhysicalSize::new(930, 590));
    for encrypted in [true, false] {
        w.set_property("encrypted", encrypted.into()).unwrap();
        let mut pixels = vec![Rgb8Pixel::default(); 930 * 590];
        window.request_redraw();
        assert!(window.draw_if_needed(|r| {
            r.render(&mut pixels, 930);
        }));
        let ink = |x: usize, y: usize| pixels[y * 930 + x].r == 255;
        assert!(
            (330..365).any(|y| ink(407, y) && ink(868, y)),
            "decision must span field column"
        );
        assert!(
            !(374..386).any(|y| (407..869).any(|x| ink(x, y))),
            "old probe is still visible"
        );
        let question = if encrypted {
            "You entered port 8884. Which port should be used without encryption?"
        } else {
            "You entered port 8884. Which port should be used with encryption?"
        };
        assert_eq!(
            w.get_property("port-question").unwrap(),
            crate::view::text(question)
        );
    }
}

#[test]
fn connection_review_keyboard_follows_port_and_encryption_choices() {
    use crate::view::text;
    use slint::platform::Key;
    use slint_interpreter::Value;
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(window.clone(), Clock::default()))).unwrap();
    let preview = crate::compile(crate::PREVIEW).unwrap();
    for (typed, encrypted) in [(true, true), (true, false), (false, true), (false, false)] {
        let w = preview.component("Preview").unwrap().create().unwrap();
        for (name, value) in [
            ("page", "home"),
            ("edit-mode", "home"),
            ("stage", "broker"),
            ("edit-state", "failed"),
            ("port", "8884"),
        ] {
            w.set_property(name, text(value)).unwrap();
        }
        w.set_property("editing", true.into()).unwrap();
        w.set_property("encrypted", encrypted.into()).unwrap();
        let last = Rc::new(std::cell::RefCell::new(String::new()));
        let record = last.clone();
        let weak = w.as_weak();
        w.set_callback("perform", move |args| {
            let w = weak.upgrade().unwrap();
            if let [Value::String(action), _] = args {
                *record.borrow_mut() = action.to_string();
                match action.as_str() {
                    "plain" | "encrypt" if typed => {
                        w.set_property("choosing-port", true.into()).unwrap()
                    }
                    "cancel-port" => w.set_property("choosing-port", false.into()).unwrap(),
                    "usual" | "keep-port" | "plain" | "encrypt" => {
                        w.set_property("choosing-port", false.into()).unwrap();
                        w.set_property("edit-state", text("normal")).unwrap();
                        w.set_property("encrypted", (!encrypted).into()).unwrap();
                        w.set_property("busy", encrypted.into()).unwrap();
                    }
                    _ => {}
                }
            }
            Value::Void
        })
        .unwrap();
        w.show().unwrap();
        window.set_size(PhysicalSize::new(930, 590));
        let mut pixels = vec![Rgb8Pixel::default(); 930 * 590];
        let mut press = |key: Key| {
            last.borrow_mut().clear();
            w.window()
                .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
            w.window()
                .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
            slint::platform::update_timers_and_animations();
            window.request_redraw();
            window.draw_if_needed(|r| {
                r.render(&mut pixels, 930);
            });
            last.borrow().clone()
        };
        let mode = if encrypted { "plain" } else { "encrypt" };
        for _ in 0..24 {
            press(Key::Tab);
            if press(Key::Return) == mode {
                break;
            }
        }
        assert_eq!(*last.borrow(), mode);
        if typed {
            for key in ["\n", " "] {
                w.window()
                    .dispatch_event(WindowEvent::KeyPressRepeated { text: key.into() });
                assert_eq!(*last.borrow(), mode);
            }
            press(Key::Tab);
            press(Key::Tab);
            assert_eq!(press(Key::Return), "cancel-port");
            assert_eq!(press(Key::Return), mode);
            if encrypted {
                press(Key::Tab);
                assert_eq!(press(Key::Return), "keep-port");
            } else {
                assert_eq!(press(Key::Return), "usual");
            }
        }
        w.set_property("busy", false.into()).unwrap();
        slint::platform::update_timers_and_animations();
        assert_eq!(press(Key::Return), "test");
        w.hide().unwrap();
    }
}

#[test]
fn product_ico_matches_svg() {
    headless();
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 256];
    let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut images = Vec::new();
    for size in sizes {
        // Change only the viewport. Keep the SVG viewBox for vector scaling.
        let svg = include_str!("icon.svg").replacen(
            r#"width="32" height="32""#,
            &format!(r#"width="{size}" height="{size}""#),
            1,
        );
        let pixels = slint::Image::load_from_svg_data(svg.as_bytes())
            .unwrap()
            .to_rgba8()
            .unwrap();
        assert_eq!((pixels.width(), pixels.height()), (size, size));
        let offset = images.len();
        let mut encoder = png::Encoder::new(&mut images, size, size);
        encoder.set_color(png::ColorType::Rgba);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(pixels.as_bytes())
            .unwrap();

        // ICO uses zero for 256, one plane and 32 bits per pixel.
        ico.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend(((images.len() - offset) as u32).to_le_bytes());
        ico.extend(((6 + sizes.len() * 16 + offset) as u32).to_le_bytes());
    }
    ico.extend(images);
    let path = "src/icon.ico";
    if std::env::var("DISPLAY2MQTT_UPDATE_ICON").as_deref() == Ok("1") {
        std::fs::write(path, &ico).unwrap();
    }
    assert!(
        std::fs::read(path).is_ok_and(|bytes| bytes == ico),
        "rerun this test with DISPLAY2MQTT_UPDATE_ICON=1 to regenerate src/icon.ico"
    );
}
