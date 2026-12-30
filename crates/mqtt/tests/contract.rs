#![forbid(unsafe_code)]
use display2mqtt_core::*;
use display2mqtt_mqtt::{ErrorCode::*, GateDecision::*, *};
use serde_json::{Value, json};
use std::{cell::Cell, time::Duration};

fn clock(epoch_ms: u64, elapsed_ms: u64) -> GateTime {
    GateTime {
        epoch_ms,
        elapsed: Duration::from_millis(elapsed_ms),
    }
}
fn fixed_time() -> GateTime {
    clock(NOW, 0)
}

fn config() -> Config {
    let mut c = Config::parse(include_str!("../../../config/example.toml")).unwrap();
    c.profiles.get_mut("kvm").unwrap().unattended = false;
    c
}
const NOW: u64 = 1767225600000;
const APPLY: &[u8] = br#"{"action":"apply","profile":"gaming","request_id":"a1b2"}"#;
const STATUS: &[u8] = br#"{"action":"status","request_id":"s"}"#;
const RESTORE: &[u8] = br#"{"action":"restore","request_id":"r"}"#;
fn reply(d: GateDecision) -> CommandResult {
    let Reply(r) = d else { panic!("{d:?}") };
    r
}
fn code(d: GateDecision) -> ErrorCode {
    reply(d).error.unwrap().code
}
fn submit(c: &Config, b: &[u8]) -> GateDecision {
    CommandGate::new(c, fixed_time, || "generated".into()).receive(Input::Json, b, false, None)
}

#[test]
fn rejected_before_execution() {
    let c = config();
    let mut g = CommandGate::new(&c, fixed_time, || panic!());
    for input in [Input::Json, Input::Profile] {
        for b in [APPLY, &[255; 1025]] {
            let r = reply(g.receive(input, b, true, None));
            assert_eq!(
                (r.request_id, r.action, r.error.unwrap().code),
                (None, None, RetainedCommand)
            );
        }
    }
    let mut b = STATUS.to_vec();
    b.resize(1024, b' ');
    assert!(reply(submit(&c, &b)).success);
    b.push(b' ');
    assert_eq!(code(submit(&c, &b)), PayloadTooLarge);
    for b in [
        b"".as_slice(),
        b"\xff",
        b"{",
        br#"["status","id"]"#,
        br#"{"action":"status","request_id":"x","request_id":"y"}"#,
        br#"{"action":"apply","request_id":"x"}"#,
        br#"{"action":"status","request_id":"x","profile":"gaming"}"#,
        br#"{"action":"status","request_id":"x","issued_at":null}"#,
        br#"{"action":"status","request_id":"x","extra":0}"#,
    ] {
        assert_eq!(code(submit(&c, b)), InvalidCommand);
    }
    let r = reply(submit(&c, br#"{"action":"bad","request_id":"ok"}"#));
    assert_eq!((r.request_id.as_deref(), r.action), (Some("ok"), None));
    for id in ["", "bad/", "ä", &"x".repeat(65)] {
        let r = reply(submit(
            &c,
            json!({"action":"status","request_id":id})
                .to_string()
                .as_bytes(),
        ));
        assert_eq!(
            (r.request_id, r.action, r.success),
            (None, Some(Action::Status), false)
        );
    }
    for age in [30000, 30001] {
        let b =
            json!({"action":"apply","request_id":"a1b2","profile":"gaming","issued_at":NOW-age})
                .to_string();
        let d = g.receive(Input::Json, b.as_bytes(), false, None);
        if age == 30000 {
            assert!(matches!(d, Start(_)))
        } else {
            assert!(matches!(d, Silent))
        }
        let d = submit(&c, b.as_bytes());
        if age > 30000 {
            assert_eq!(code(d), Stale)
        }
    }
}

#[test]
fn authorization_and_corrected_id() {
    let c = config();
    let mut g = CommandGate::new(&c, fixed_time, || "a1b2".into());
    assert_eq!(code(submit(&c, RESTORE)), ActionNotAllowed);
    for (name, e) in [("missing", UnknownProfile), ("kvm", ProfileNotAllowed)] {
        let b = json!({"action":"apply","request_id":"a1b2","profile":name}).to_string();
        assert_eq!(code(g.receive(Input::Json, b.as_bytes(), false, None)), e);
        assert_eq!(
            code(g.receive(Input::Profile, name.as_bytes(), false, None)),
            e
        );
    }
    let Start(cmd) = g.receive(Input::Profile, b"gaming", false, None) else {
        panic!()
    };
    assert_eq!(cmd.request_id, "a1b2");
}
#[test]
fn duplicate_across_connections_and_changed_body() {
    let c = config();
    let time = Cell::new(NOW);
    let mut g = CommandGate::new(&c, || clock(time.get(), time.get() - NOW), || panic!());
    let Start(cmd) = g.receive(Input::Json, APPLY, false, None) else {
        panic!()
    };
    let other = br#"{"action":"restore","request_id":"a1b2"}"#;
    assert!(matches!(g.receive(Input::Json, other, false, None), Silent));
    time.set(NOW + 223);
    let Completion {
        completed: result,
        next,
        ..
    } = g.finish(&cmd, Ok(true), Some("gaming"), 223).unwrap();
    assert!(next.is_none());
    assert_eq!(json!(result), fixture(include_str!("fixtures/result.json")));
    time.set(NOW + 599999);
    // The transport can be replaced without replacing the gate.
    assert_eq!(reply(g.receive(Input::Json, other, false, None)), result);
    time.set(NOW + 600000);
    assert!(matches!(
        g.receive(Input::Json, APPLY, false, None),
        Start(_)
    ));
}
#[test]
fn bounded_memory_protects_running() {
    let c = config();
    let mut g = CommandGate::new(&c, fixed_time, || panic!());
    g.receive(Input::Json, APPLY, false, None);
    for n in 0..256 {
        let b = json!({"request_id":n.to_string(),"action":"status"}).to_string();
        assert!(reply(g.receive(Input::Json, b.as_bytes(), false, None)).success);
    }
    assert!(matches!(g.receive(Input::Json, APPLY, false, None), Silent));
    for (id, expected) in [("1", true), ("0", false)] {
        let b = json!({"request_id":id,"action":"restore"}).to_string();
        assert_eq!(
            reply(g.receive(Input::Json, b.as_bytes(), false, None)).success,
            expected
        );
    }
}
#[test]
fn superseded_and_only_one_waiter() {
    let mut c = config();
    c.mqtt.as_mut().unwrap().allow_restore = true;
    let mut g = CommandGate::new(&c, fixed_time, || "w".into());
    let Start(first) = g.receive(Input::Json, APPLY, false, None) else {
        panic!()
    };
    assert!(matches!(
        g.receive(Input::Profile, b"gaming", false, None),
        Waiting(None)
    ));
    assert!(matches!(
        g.receive(Input::Profile, b"gaming", false, None),
        Silent
    ));
    let Waiting(Some(old)) = g.receive(Input::Json, RESTORE, false, None) else {
        panic!()
    };
    assert_eq!(old.error.as_ref().unwrap().code, Superseded);
    assert_eq!(
        reply(g.receive(Input::Profile, b"gaming", false, None)),
        old
    );
    let Completion { next, .. } = g.finish(&first, Ok(true), None, 10).unwrap();
    assert_eq!(next.unwrap().action, Action::Restore);
    assert!(g.finish(&first, Ok(true), None, 10).is_none());
}
#[test]
fn status_bypasses_queue() {
    let c = config();
    let mut g = CommandGate::new(&c, fixed_time, || "w".into());
    g.receive(Input::Json, APPLY, false, None);
    g.receive(Input::Profile, b"gaming", false, None);
    let r = reply(g.receive(Input::Json, STATUS, false, Some("gaming")));
    assert!(r.success && !r.changed);
    assert_eq!(r.actual_profile.as_deref(), Some("gaming"));
}
#[test]
fn verified_no_change() {
    let c = config();
    let mut g = CommandGate::new(&c, fixed_time, || panic!());
    let Start(cmd) = g.receive(Input::Json, APPLY, false, None) else {
        panic!()
    };
    let Completion { completed: r, .. } = g.finish(&cmd, Ok(false), Some("gaming"), 0).unwrap();
    assert!(r.success && !r.changed && r.error.is_none());
}

macro_rules! failures {
    ($name:ident, $($e:ident => $wire:literal),+) => {
        #[test]
        fn $name() {
            for (error, wire) in [$(($e, $wire)),+] {
                let c = config();
                let mut g = CommandGate::new(&c, fixed_time, || panic!());
                let Start(cmd) = g.receive(Input::Json, APPLY, false, None) else { panic!() };
                let Completion {completed:r,..} = g.finish(&cmd, Err(error), None, 10).unwrap();
                assert!(!r.success && !r.changed);
                assert_eq!(json!(r)["error"]["code"], wire);
            }
        }
    }
}
failures!(hardware,
    DisplayMissing => "display_missing",
    DisplayAmbiguous => "display_ambiguous",
    UnexpectedDisplay => "unexpected_display"
);
failures!(session,SessionUnavailable=>"session_unavailable");
failures!(validation,ValidationFailed=>"validation_failed");
failures!(rollback,RolledBack=>"rolled_back");
failures!(recovery,RecoveryFailed=>"recovery_failed");
failures!(lock,Busy=>"busy");
failures!(internal,Internal=>"internal");

#[test]
fn arbitrary_bytes_and_limits() {
    let c = config();
    let mut g = CommandGate::new(&c, fixed_time, || "id".into());
    let mut x = 12345u32;
    for len in 0..2048 {
        let b: Vec<_> = (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        for input in [Input::Json, Input::Profile] {
            g.receive(input, &b, false, None);
        }
    }
    let nested = format!(
        r#"{{"action":"status","request_id":"x","extra":{}0{}}}"#,
        "[".repeat(400),
        "]".repeat(400)
    );
    assert_correlated_rejection(&nested, Some("x"), Some(Action::Status));
    assert_eq!(
        code(g.receive(Input::Profile, &[b'x'; 64], false, None)),
        UnknownProfile
    );
    assert_eq!(
        code(g.receive(Input::Profile, &[b'x'; 65], false, None)),
        PayloadTooLarge
    );
    assert_eq!(
        code(g.receive(Input::Profile, &[255], false, None)),
        InvalidCommand
    );
    assert_eq!(code(submit(&c, &vec![0; 1 << 20])), PayloadTooLarge);
}
fn fixture(s: &str) -> Value {
    serde_json::from_str(s).unwrap()
}
#[test]
fn topics_and_ids() {
    let mut m = config().mqtt.unwrap();
    let t = Topics::new(&m).unwrap();
    assert_eq!(t.client_id, "display2mqtt-gaming-pc");
    assert_eq!(
        t.discovery,
        "homeassistant/device/display2mqtt_gaming-pc/config"
    );
    m.topic_prefix = "room/a_1".into();
    m.discovery.birth_topic = None;
    m.device_id = "a".repeat(64);
    assert_eq!(Topics::new(&m).unwrap().birth, "homeassistant/status");
    for id in ["", "UP", "a/b", "a+", "a#", &"x".repeat(65)] {
        m.device_id = id.into();
        assert!(Topics::new(&m).is_err());
    }
    m.device_id = "pc".into();
    for p in ["a//b", "/a", "a/", "a+", "A", ""] {
        m.topic_prefix = p.into();
        assert!(Topics::new(&m).is_err());
    }
    m.topic_prefix = "a".into();
    m.discovery.birth_topic = Some("ha/#".into());
    assert!(Topics::new(&m).is_err());
    assert!(
        reply(submit(
            &config(),
            json!({"action":"status","request_id":"aZ9._:-0".repeat(8)})
                .to_string()
                .as_bytes()
        ))
        .success
    );
}
#[test]
fn discovery_ids_templates_and_removal() {
    let mut c = config();
    c.mqtt.as_mut().unwrap().allow_restore = true;
    let d = Discovery::build(&c, &ComponentList::new()).unwrap();
    assert_eq!(d.messages.len(), 1);
    let entries = &d.messages[0]["components"];
    let ids = fixture(include_str!("fixtures/ids.json"));
    assert_eq!(
        entries.as_object().unwrap().len(),
        ids.as_object().unwrap().len()
    );
    for (key, id) in ids.as_object().unwrap() {
        assert_eq!(entries[key]["unique_id"], *id);
        assert_eq!(
            entries[key]["availability_topic"],
            "display2mqtt/gaming-pc/availability"
        );
    }
    assert_eq!(entries["profile"]["options"], json!(["gaming"]));
    assert_eq!(entries["profile"]["optimistic"], false);
    assert_eq!(
        entries["profile"]["value_template"],
        r#"{{ value_json.profile if value_json.profile in ["gaming"] else 'None' }}"#
    );
    assert_eq!(
        entries["current_profile"]["value_template"],
        "{{ value_json.profile if value_json.profile is not none else 'None' }}"
    );
    for (key, action) in [("refresh", "status"), ("restore", "restore")] {
        let template = fixture(entries[key]["command_template"].as_str().unwrap());
        assert_eq!(template["action"], action);
        assert!(template["request_id"].as_str().unwrap().contains("now()"));
        assert_eq!(entries[key]["retain"], false);
        assert_eq!(
            entries[key]["command_topic"],
            "display2mqtt/gaming-pc/command"
        );
    }
    c.profiles.get_mut("gaming").unwrap().unattended = false;
    c.mqtt.as_mut().unwrap().allow_restore = false;
    let clean = Discovery::build(&c, &d.components).unwrap();
    assert_eq!(clean.messages.len(), 2);
    for (key, p) in [("profile", "select"), ("restore", "button")] {
        assert_eq!(clean.messages[0]["components"][key], json!({"platform":p}));
        assert!(clean.messages[1]["components"].get(key).is_none());
    }
    assert_eq!(
        clean.messages[1]["components"]["current_profile"]["platform"],
        "sensor"
    );
}
#[test]
fn observed_state_and_diagnostics() {
    let mut c = config();
    let output = |id, tech, hw: &str| Output {
        key: OutputKey::new(1, id),
        identity: OutputIdentity {
            technology: tech,
            hardware_id: Some(hw.into()),
            friendly_name: None,
            device_path: Some(format!("private{id}")),
            adapter_path: None,
            connector_instance: None,
        },
        active: None,
        hdr_enabled: Some(false),
    };
    let mut t = Topology {
        outputs: vec![
            output(2, Technology::Hdmi, "ABC1235"),
            output(1, Technology::DisplayPort, "ABC1234"),
        ],
    };
    t.outputs[1].active = Some(ActiveState {
        mode: c.profiles["gaming"].on[0].mode,
        position: Position::default(),
        primary: true,
        preferences: Some(Preferences::default()),
        timing: None,
    });
    let state = State::observed(&c, &t, None, false, Some("a1b2"), NOW).unwrap();
    assert_eq!(json!(state), fixture(include_str!("fixtures/state.json")));
    let later = State::observed(&c, &t, None, false, Some("a1b2"), NOW + 1).unwrap();
    assert!(!state.changed_since(&later));
    t.outputs[1].active.as_mut().unwrap().mode.refresh = RefreshRate::new(60000, 1001).unwrap();
    let mut unknown = output(3, Technology::Other, "XYZ1234");
    unknown.active = t.outputs[1].active.clone();
    t.outputs.push(unknown);
    let different = State::observed(&c, &t, None, false, None, NOW).unwrap();
    assert!(different.changed_since(&state));
    assert_eq!(different.unknown_active_displays, 1);
    assert_eq!(different.profile, None);
    assert_eq!(different.displays[0].refresh_hz, Some(59.94));
    assert_eq!(different.displays[0].refresh.as_deref(), Some("60000/1001"));
    // Keep configuration order across the private kvm profile.
    c.profiles.insert(
        ProfileName::new("Desk").unwrap(),
        c.profiles["gaming"].clone(),
    );
    assert_eq!(
        json!(Diagnostics::new(
            &c,
            "0.1.0",
            SessionState::Console,
            Some(223),
            None,
            NOW + 223
        )),
        fixture(include_str!("fixtures/diagnostics.json"))
    );
}

#[test]
fn ambiguous_id_cannot_replay_or_suppress_a_rejection() {
    let c = config();
    let mut g = CommandGate::new(&c, fixed_time, || panic!());
    g.receive(Input::Json, APPLY, false, None);
    let r = reply(g.receive(
        Input::Json,
        br#"{"request_id":"other","request_id":"a1b2","action":"status"}"#,
        false,
        None,
    ));
    assert_eq!(r.request_id, None);
    assert_eq!(r.error.unwrap().code, InvalidCommand);
}

#[test]
fn birth_cannot_be_a_command() {
    let mut m = config().mqtt.unwrap();
    for suffix in ["profile/set", "command"] {
        m.discovery.birth_topic = Some(format!("display2mqtt/gaming-pc/{suffix}"));
        assert!(Topics::new(&m).is_err());
    }
}

#[test]
fn waiter_age_is_checked_at_promotion() {
    let mut c = config();
    c.mqtt.as_mut().unwrap().allow_restore = true;
    for action in ["apply", "restore"] {
        for delay in [1, 2] {
            let wall = Cell::new(NOW);
            let mut gate = CommandGate::new(&c, || clock(wall.get(), 0), || panic!());
            let Start(running) = gate.receive(Input::Json, APPLY, false, None) else {
                panic!()
            };
            let mut request = json!({"action":action,"request_id":"w","issued_at":NOW-29999});
            if action == "apply" {
                request["profile"] = json!("gaming");
            }
            let body = request.to_string();
            assert!(matches!(
                gate.receive(Input::Json, body.as_bytes(), false, None),
                Waiting(None)
            ));
            wall.set(NOW + delay);
            let Completion {
                completed: done,
                next,
                expired,
            } = gate
                .finish(&running, Err(Busy), Some("gaming"), delay)
                .unwrap();
            assert_eq!(done.error.as_ref().unwrap().code, Busy);
            if delay == 1 {
                assert!(expired.is_none());
                assert_eq!(next.unwrap().request_id, "w");
            } else {
                assert!(next.is_none(), "expired waiter started");
                let stale = expired.unwrap();
                assert_eq!(stale.ts, NOW + delay);
                assert_eq!(stale.request_id.as_deref(), Some("w"));
                assert_eq!(stale.error.as_ref().unwrap().code, Stale);
                assert_eq!(stale.actual_profile.as_deref(), Some("gaming"));
                assert!(!stale.success && !stale.changed);
                wall.set(NOW);
                assert_eq!(
                    reply(gate.receive(Input::Json, body.as_bytes(), false, None)),
                    stale
                );
                assert_eq!(reply(gate.receive(Input::Json, APPLY, false, None)), done);
                assert!(matches!(
                    gate.receive(Input::Json, RESTORE, false, None),
                    Start(_)
                ));
            }
        }
    }
}

#[test]
fn replay_window_ignores_epoch_corrections() {
    let c = config();
    let wall = Cell::new(NOW);
    let elapsed = Cell::new(0);
    let mut gate = CommandGate::new(&c, || clock(wall.get(), elapsed.get()), || panic!());
    gate.receive(Input::Json, STATUS, false, None);
    wall.set(NOW - 601000);
    let Start(cmd) = gate.receive(Input::Json, APPLY, false, None) else {
        panic!()
    };
    let original = gate
        .finish(&cmd, Ok(true), Some("gaming"), 0)
        .unwrap()
        .completed;
    assert_eq!(original.ts, NOW - 601000);
    wall.set(NOW);
    elapsed.set(599999);
    assert_eq!(
        reply(gate.receive(Input::Json, APPLY, false, None)),
        original
    );
    wall.set(NOW - 999999);
    elapsed.set(600000);
    assert!(matches!(
        gate.receive(Input::Json, APPLY, false, None),
        Start(_)
    ));
}

#[test]
fn birth_cannot_overlap_published_topics() {
    let mut m = config().mqtt.unwrap();
    let t = Topics::new(&m).unwrap();
    let mut accepted = Vec::new();
    for topic in [
        t.state,
        t.availability,
        t.diagnostics,
        t.result,
        t.discovery,
    ] {
        m.discovery.birth_topic = Some(topic.clone());
        if Topics::new(&m).is_ok() {
            accepted.push(topic);
        }
    }
    assert!(accepted.is_empty(), "{accepted:?}");
}

#[test]
fn entity_ids_separate_device_from_alias() {
    let mut c = config();
    c.mqtt.as_mut().unwrap().device_id = "pc".into();
    let a = Discovery::build(&c, &ComponentList::new()).unwrap();
    let mut other =
        Config::parse(&include_str!("../../../config/example.toml").replace("direct_dp", "dp"))
            .unwrap();
    other.mqtt.as_mut().unwrap().device_id = "pc_direct".into();
    let b = Discovery::build(&other, &ComponentList::new()).unwrap();
    assert_eq!(
        a.messages[0]["device"]["identifiers"],
        json!(["display2mqtt_pc"])
    );
    assert_eq!(
        b.messages[0]["device"]["identifiers"],
        json!(["display2mqtt_pc_direct"])
    );
    let first = &a.messages[0]["components"]["direct_dp_active"]["unique_id"];
    let second = &b.messages[0]["components"]["dp_active"]["unique_id"];
    assert_ne!(first, second);
    assert_eq!(first, "display2mqtt:pc:direct_dp_active");
    assert_eq!(second, "display2mqtt:pc_direct:dp_active");
}

fn assert_correlated_rejection(body: &str, id: Option<&str>, action: Option<Action>) {
    let r = reply(submit(&config(), body.as_bytes()));
    assert_eq!(r.error.unwrap().code, InvalidCommand);
    assert_eq!((r.request_id.as_deref(), r.action), (id, action));
}
#[test]
fn out_of_range_fields_preserve_correlation() {
    for field in ["issued_at", "profile", "extra"] {
        for value in ["1e999", "18446744073709551616"] {
            let body = format!(r#"{{"request_id":"x","{field}":{value},"action":"status"}}"#);
            assert_correlated_rejection(&body, Some("x"), Some(Action::Status));
        }
    }
    assert_correlated_rejection(
        r#"{"request_id":1e999,"action":"apply"}"#,
        None,
        Some(Action::Apply),
    );
    assert_correlated_rejection(r#"{"action":1e999,"request_id":"x"}"#, Some("x"), None);
    assert_correlated_rejection(
        r#"{"action":"apply","request_id":"x","extra":1e}"#,
        None,
        None,
    );
}
#[test]
fn nested_fields_preserve_correlation() {
    let deep = format!("{}0{}", "[".repeat(480), "]".repeat(480));
    for field in ["extra", "issued_at", "profile"] {
        let body = format!(r#"{{"{field}":{deep},"action":"status","request_id":"x"}}"#);
        assert!(body.len() <= 1024);
        assert_correlated_rejection(&body, Some("x"), Some(Action::Status));
    }
    assert_correlated_rejection(
        &format!(r#"{{"request_id":"x","action":{deep}}}"#),
        Some("x"),
        None,
    );
    assert_correlated_rejection(
        &format!(r#"{{"action":"status","request_id":{deep}}}"#),
        None,
        Some(Action::Status),
    );
}

#[test]
fn flood_cannot_replace_executed_history_with_superseded_ids() {
    let c = config();
    let mut g = CommandGate::new(&c, fixed_time, || panic!());
    let Start(first) = g.receive(Input::Json, APPLY, false, None) else {
        panic!()
    };
    let done = g.finish(&first, Ok(false), None, 1).unwrap().completed;
    for i in 0..300 {
        let p = json!({"action":"apply","profile":"gaming","request_id":i.to_string()});
        g.receive(Input::Json, p.to_string().as_bytes(), false, None);
    }
    assert_eq!(reply(g.receive(Input::Json, APPLY, false, None)), done);
}

#[test]
fn flood_busy_status_can_retry_after_elapsed_second() {
    let c = config();
    let time = Cell::new(fixed_time());
    let mut g = CommandGate::new(&c, || time.get(), || panic!());
    let mut status = |id: &str| {
        let p = json!({"action":"status","request_id":id});
        reply(g.receive(Input::Json, p.to_string().as_bytes(), false, None))
    };
    let first = status("a");
    assert!(first.success);
    for _ in 0..100 {
        assert_eq!(status("a"), first);
    }
    assert!(status("b").success);
    for i in 0..10 {
        assert_eq!(status(&i.to_string()).error.unwrap().code, Busy);
    }
    assert_eq!(
        json!(status("retry")),
        fixture(include_str!("fixtures/status-busy.json"))
    );
    time.set(clock(NOW + 100_000, 999));
    assert_eq!(status("retry").error.unwrap().code, Busy);
    time.set(clock(NOW - 100_000, 1000));
    assert!(status("retry").success);
    assert_eq!(status("next").error.unwrap().code, Busy);
}

fn check_full_history(running: bool) {
    let c = config();
    let time = Cell::new(fixed_time());
    let mut gate = CommandGate::new(&c, || time.get(), || panic!());
    // No issued_at to mask an eviction with a stale rejection.
    let apply = |i: usize| {
        json!({"action":"apply","profile":"gaming","request_id":i.to_string()}).to_string()
    };
    let mut first = None;
    for i in 0..256 {
        let Start(cmd) = gate.receive(Input::Json, apply(i).as_bytes(), false, None) else {
            panic!("transition {i} did not start");
        };
        if running && i == 255 {
            break;
        }
        let done = gate.finish(&cmd, Ok(true), Some("gaming"), 42).unwrap();
        first.get_or_insert(done.completed);
    }
    time.set(clock(NOW + 599_999, 599_999));
    let status = gate.receive(Input::Json, STATUS, false, Some("gaming"));
    assert_eq!(
        reply(gate.receive(Input::Json, apply(0).as_bytes(), false, None)),
        first.unwrap()
    );
    assert_eq!(code(status), Busy);

    // One millisecond later the history expires. Both reads are still available.
    if !running {
        time.set(clock(NOW + 600_000, 600_000));
        assert!(reply(gate.receive(Input::Json, STATUS, false, None)).success);
        let next = br#"{"action":"status","request_id":"next"}"#;
        assert!(reply(gate.receive(Input::Json, next, false, None)).success);
    }
}

#[test]
fn status_cannot_evict_any_of_256_executed_transitions() {
    check_full_history(false);
}

#[test]
fn status_cannot_evict_executed_history_during_transition() {
    check_full_history(true);
}

#[test]
fn diagnostics_packet_limit() {
    let mut c = config();
    let m = c.mqtt.as_mut().unwrap();
    m.discovery.enabled = false;
    m.device_id = "a".into();
    m.topic_prefix = "p".repeat(65535 - "/a/availability".len());
    let topic = Topics::new(m).unwrap().diagnostics;
    let profile = c.profiles["gaming"].clone();
    c.profiles.clear();
    // Encode the index in quotes and backslashes so all 64 bytes need escaping.
    for i in 0..128 {
        let mut name = "\\".repeat(57);
        for bit in 0..7 {
            name.push(if i & (1 << bit) == 0 { '"' } else { '\\' });
        }
        c.profiles
            .insert(ProfileName::new(&name).unwrap(), profile.clone());
    }
    let payload = serde_json::to_vec(&Diagnostics::new(
        &c,
        env!("CARGO_PKG_VERSION"),
        SessionState::Disconnected,
        Some(u64::MAX),
        Some((SessionUnavailable, u64::MAX)),
        u64::MAX,
    ))
    .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&payload).unwrap()["profiles"]
            .as_array()
            .unwrap()
            .len(),
        128
    );
    // Longest fixed header, topic length and QoS 1 packet ID.
    let size = payload.len() + topic.len() + 9;
    assert!(size < 1024 * 1024, "{size} bytes");
}
