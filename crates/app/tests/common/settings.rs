use super::*;
use serde_json::json;
const FILE: &str = r#"# desk
[displays.z]
technology = 'hdmi'
[displays.a]
technology = 'displayport'
[profiles.Zoo] # keep header
unattended = true # approval
[[profiles.Zoo.on]]
display = 'z'
primary = true
resolution = '1920x1080'
refresh = "60000/1001" # exact
[profiles.A]
on = [{display='a', primary=true, resolution='1920x1080', refresh='60'}]
"#;
fn fixture(key: &str, mut answer: Value) {
    let fixtures: Value = serde_json::from_str(include_str!("../fixtures/settings.json")).unwrap();
    if answer["revision"].is_string() {
        answer["revision"] = json!("opaque");
    }
    assert_eq!(answer, fixtures[key]);
}
impl Case {
    fn pipe(&self, args: &str, bytes: &[u8], code: i32) -> Value {
        let mut child = self
            .command(args)
            .arg("--json")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn_owned();
        let _ = child.stdin.take().unwrap().write_all(bytes);
        let out = child.wait_with_output().unwrap();
        assert!(!format!("{out:?}").contains("synthetic-marker"));
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn edit(&self, args: &str, request: Value, code: i32) -> Value {
        self.pipe(args, request.to_string().as_bytes(), code)
    }
    fn read(&self) -> Value {
        self.run("config read", 0)
    }
}
#[test]
fn settings_read() {
    let c = Case::new();
    fixture("missing", c.read());
    fs::write(c.config(), "[displays]\ninvalid = [").unwrap();
    fixture("invalid", c.run("config read", 3));
    fs::write(c.config(), FILE).unwrap();
    fixture("read", c.read());
}
#[test]
fn settings_write() {
    let c = Case::new();
    fs::write(c.config(), FILE).unwrap();
    let r = c.read();
    let mut req = json!({"schema_version":1,"revision":r["revision"],"settings":r["settings"]});
    fixture("unchanged", c.edit("config write", req.clone(), 0));
    assert_eq!(c.text(), FILE);
    req["settings"]["profiles"]["Zoo"]["on"][0]["refresh"] = json!("75");
    fixture("protected", c.edit("config write", req.clone(), 3));
    req["confirm_mqtt_change"] = json!(true);
    fixture("write", c.edit("config write", req.clone(), 0));
    assert_eq!(c.text(), FILE.replace("60000/1001", "75"));
    assert_eq!(
        fs::read_to_string(c.config().with_extension("toml.bak")).unwrap(),
        FILE
    );
    fixture("conflict", c.edit("config write", req.clone(), 3));
    fs::write(c.config(), FILE.replace("desk", "work")).unwrap();
    fixture("conflict", c.edit("config write", req, 3));
}
#[cfg(windows)]
#[test]
fn three_config_writes_in_private_folder() {
    let root = Case::new();
    let dir = root.0.join("private");
    display2mqtt_windows::create_private_dir(&dir).unwrap();
    let c = Case(dir);
    fs::write(c.config(), FILE).unwrap();
    for (refresh, suffix) in [("75", "bak"), ("90", "bak.1"), ("120", "bak.2")] {
        let old = c.text();
        let mut req = write_request(&c);
        req["confirm_mqtt_change"] = json!(true);
        req["settings"]["profiles"]["Zoo"]["on"][0]["refresh"] = json!(refresh);
        let result = c.edit("config write", req, 0);
        assert_eq!(result["changed"], true);
        assert_eq!(result["warnings"], json!([]));
        assert_eq!(result["revision"], c.read()["revision"]);
        assert_eq!(c.text(), FILE.replace("60000/1001", refresh));
        assert_eq!(
            fs::read_to_string(c.0.join(format!("config.toml.{suffix}"))).unwrap(),
            old
        );
    }
}

#[cfg(windows)]
#[test]
fn refused_config_write_allows_same_revision_again() {
    use std::os::windows::fs::OpenOptionsExt;
    let c = Case::new();
    fs::write(c.config(), FILE).unwrap();
    let mut req = write_request(&c);
    req["confirm_mqtt_change"] = json!(true);
    req["settings"]["profiles"]["Zoo"]["on"][0]["refresh"] = json!("75");
    let reader = fs::File::options()
        .read(true)
        .share_mode(1) // FILE_SHARE_READ only
        .open(c.config())
        .unwrap();
    let result = c.edit("config write", req.clone(), 3);
    drop(reader);
    assert_eq!(result["code"], "config_io");
    assert_eq!(result["error"], "Settings not saved. Windows refused to replace the file. Close any program using it, check your permissions and try again.");
    assert!(!c.config().with_extension("toml.display2mqtt.tmp").try_exists().unwrap());
    assert_eq!(c.text(), FILE);
    assert_eq!(fs::read_to_string(c.config().with_extension("toml.bak")).unwrap(), FILE);
    assert!(!c.config().with_extension("toml.bak.1").exists());
    c.edit("config write", req, 0);
    assert_eq!(c.text(), FILE.replace("60000/1001", "75"));
}

#[test]
fn settings_profiles() {
    let c = Case::new();
    fs::write(c.config(), FILE).unwrap();
    let mut req = json!({"schema_version":1,"revision":c.read()["revision"]});
    c.run("profiles allow-mqtt Zoo", 2);
    c.run("profiles allow-mqtt Zoo --enable --disable", 2);
    fixture("exists", c.edit("profiles rename Zoo A", req.clone(), 3));
    fixture("unknown", c.edit("profiles delete missing", req.clone(), 3));
    for args in ["profiles rename Zoo New.Name", "profiles delete Zoo"] {
        fixture("protected", c.edit(args, req.clone(), 3));
    }
    req["confirm_mqtt_change"] = json!(true);
    fixture("rename", c.edit("profiles rename Zoo New.Name", req, 0));
    assert_eq!(c.read()["profile_order"], json!(["New.Name", "A"]));
    assert!(c.text().contains("# keep header"));
    let mut req = json!({"schema_version":1,"revision":c.read()["revision"]});
    fixture(
        "allow",
        c.edit("profiles allow-mqtt New.Name --disable", req.clone(), 0),
    );
    assert!(c.text().contains("false # approval"));
    req["revision"] = c.read()["revision"].clone();
    fixture("delete", c.edit("profiles delete New.Name", req, 0));
    assert_eq!(c.read()["profile_order"], json!(["A"]));
}
#[test]
fn settings_full_write_guard() {
    let c = Case::new();
    fs::write(c.config(), FILE).unwrap();
    let r = c.read();
    let mut req = json!({"schema_version":1,"revision":r["revision"],"settings":r["settings"]});
    req["settings"]["profiles"]["Zoo"]["unattended"] = json!(false);
    fixture("protected", c.edit("config write", req.clone(), 3));
    req["settings"].as_object_mut().unwrap().remove("profiles");
    fixture("protected", c.edit("config write", req.clone(), 3));
    req["confirm_mqtt_change"] = json!(true);
    c.edit("config write", req, 0);
    assert_eq!(c.read()["profile_order"], json!([]));
}
#[test]
fn settings_capture_join() {
    let c = Case::new();
    c.init();
    let displays = c.run("displays list", 0);
    fixture("displays", displays);
    let r = c.read();
    let request = json!({"schema_version":1,"revision":null,"settings":r["settings"],"profile_order":r["profile_order"],"display_order":r["display_order"]});
    let other = Case(c.0.join("copy"));
    fs::create_dir(&other.0).unwrap();
    other.edit("config write", request.clone(), 0);
    assert_eq!(other.read()["settings"], r["settings"]);
    assert_eq!(other.read()["profile_order"], r["profile_order"]);
    fixture("conflict", other.edit("config write", request, 3));
}
#[test]
fn settings_password() {
    let c = Case::new();
    fs::write(c.config(), include_str!("../../../../config/example.toml")).unwrap();
    fixture(
        "password",
        c.pipe("config set-password", b"synthetic-marker\r\n", 0),
    );
    for bytes in [
        b"synthetic-marker\0".as_slice(),
        b"\n",
        b"\xff",
        &vec![b'x'; 2561],
    ] {
        c.pipe("config set-password", bytes, 3);
    }
    c.pipe("config set-password synthetic-marker", b"", 2);
    assert_eq!(c.read()["password_stored"], true);
}

#[test]
fn settings_noop_and_invalid_input() {
    let c = Case::new();
    fs::write(c.config(), FILE.trim_end()).unwrap();
    let r = c.read();
    let mut req = json!({"schema_version":1,"revision":r["revision"],"settings":r["settings"]});
    for bytes in [
        b"{}".as_slice(),
        b"[]",
        b"{",
        b"null",
        &vec![b'a'; 4 * 1024 * 1024 + 1],
    ] {
        fixture("malformed", c.pipe("config write", bytes, 3));
    }
    let mut bad = req.clone();
    bad["settings"]["mqtt"] = json!({"host":"broker.example","device_id":"bad/id"});
    assert_eq!(
        c.edit("config write", bad.clone(), 3)["code"],
        "invalid_settings"
    );
    bad["settings"]["mqtt"]["password"] = json!("synthetic-marker");
    c.edit("config write", bad, 3);
    fixture("unchanged", c.edit("config write", req.clone(), 0));
    assert!(!c.config().with_extension("toml.bak").exists());
    req["settings"]["profiles"]["A"]["on"] = json!([]);
    c.edit("config write", req, 3);
    assert_eq!(c.text(), FILE.trim_end());
}

#[test]
fn settings_remove_last() {
    let c = Case::new();
    fs::write(c.config(), FILE).unwrap();
    let r = c.read();
    let mut s = r["settings"].clone();
    s["profiles"] = json!({});
    c.edit("config write",json!({"schema_version":1,"revision":r["revision"],"settings":s,"confirm_mqtt_change":true}),0);
    assert_eq!(c.read()["settings"], s);
}

#[test]
fn settings_reorder_timing() {
    let c = Case::new();
    c.init();
    let r = c.read();
    let mut s = r["settings"].clone();
    let rows = s["profiles"]["current"]["on"].as_array_mut().unwrap();
    assert!(rows[0]["timing"]["value"].is_string());
    rows.reverse();
    c.edit(
        "config write",
        json!({"schema_version":1,"revision":r["revision"],"settings":s}),
        0,
    );
    assert_eq!(c.read()["settings"], s);
}

#[test]
fn settings_inline_and_order() {
    let c = Case::new();
    let raw = "displays = { dp = {technology='displayport'} }\r\nprofiles = { Desk = { on = [{display='dp',primary=true,resolution='1920x1080',refresh='60'}] } } # keep\r\n";
    fs::write(c.config(), raw).unwrap();
    let r = c.read();
    let mut req = json!({"schema_version":1,"revision":r["revision"],"settings":r["settings"],"profile_order":["Desk","Desk"]});
    assert_eq!(
        c.edit("config write", req.clone(), 3)["code"],
        "invalid_input"
    );
    req = json!({"schema_version":1,"revision":r["revision"]});
    let a = c.edit("profiles allow-mqtt Desk --enable", req.clone(), 0);
    assert_eq!(a["unattended"], true);
    assert!(c.text().ends_with("# keep\r\n"));
    req["revision"] = a["revision"].clone();
    req["confirm_mqtt_change"] = json!(true);
    let b = c.edit("profiles rename Desk Work", req.clone(), 0);
    assert_eq!(c.read()["settings"]["profiles"]["Work"]["unattended"], true);
    req["revision"] = b["revision"].clone();
    c.edit("profiles delete Work", req, 0);
    assert_eq!(c.read()["profile_order"], json!([]));
}

fn write_request(c: &Case) -> Value {
    let r = c.read();
    json!({"schema_version":1,"revision":r["revision"],"settings":r["settings"]})
}

#[test]
fn first_broker_activates_existing_approvals() {
    let c = Case::new();
    fs::write(c.config(), FILE).unwrap();
    let mut req = write_request(&c);
    req["settings"]["mqtt"] = json!({"host":"broker.example","device_id":"test"});
    fixture("protected", c.edit("config write", req.clone(), 3));
    assert_eq!(c.text(), FILE);
    req["confirm_mqtt_change"] = json!(true);
    c.edit("config write", req, 0);
    c.edit("config write", write_request(&c), 0);
}

#[test]
fn review_mqtt_scope() {
    let c = Case::new();
    fs::write(c.config(), FILE).unwrap();
    let req = write_request(&c);
    for (ptr, value) in [
        ("/profiles/A/unattended", json!(true)),
        ("/profiles/Zoo/on/0/refresh", json!("75")),
        ("/profiles/Zoo/off", json!(["a"])),
        ("/displays/z/hardware_id", json!("ABC1234")),
        (
            "/mqtt",
            json!({"host":"broker.example","device_id":"test","allow_restore":true}),
        ),
    ] {
        let mut change = req.clone();
        let (parent, key) = ptr.rsplit_once('/').unwrap();
        change["settings"].pointer_mut(parent).unwrap()[key] = value;
        fixture("protected", c.edit("config write", change, 3));
    }
    let mut off_rule = req.clone();
    off_rule["settings"]["profiles"]["Zoo"]["off"] = json!(["a"]);
    off_rule["confirm_mqtt_change"] = json!(true);
    c.edit("config write", off_rule, 0);
    let mut updated = write_request(&c);
    updated["settings"]["displays"]["a"]["connector_instance"] = json!(2);
    fixture("protected", c.edit("config write", updated, 3));
    let mut both = write_request(&c);
    both["settings"]["profiles"]["A"]["unattended"] = json!(true);
    both["confirm_mqtt_change"] = json!(true);
    c.edit("config write", both, 0);
    let mut swap = write_request(&c);
    let profiles = &mut swap["settings"]["profiles"];
    let zoo = profiles["Zoo"].take();
    profiles["Zoo"] = profiles["A"].take();
    profiles["A"] = zoo;
    fixture("protected", c.edit("config write", swap, 3));
    let mut same = write_request(&c);
    same["settings"]["profiles"]["A"]["on"][0]["refresh"] = json!("60/1");
    same["settings"]["profiles"]["Zoo"]["other_displays"] = json!("refuse");
    c.edit("config write", same, 0);
}
#[test]
fn review_initial_approval() {
    let c = Case::new();
    let mut req = json!({"schema_version":1,"revision":null,"settings":serde_json::from_str::<Value>(include_str!("../fixtures/settings.json")).unwrap()["read"]["settings"]});
    fixture("protected", c.edit("config write", req.clone(), 3));
    assert!(!c.config().exists());
    req["confirm_mqtt_change"] = json!(true);
    c.edit("config write", req, 0);
}
#[test]
fn review_duplicate_keys() {
    let c = Case::new();
    for input in [
        r#"{"schema_version":1,"schema_version":1,"revision":null,"settings":{"displays":{}}}"#,
        r#"{"schema_version":1,"revision":null,"settings":{"displays":{"x":{"technology":"hdmi","technolog\u0079":"dvi"}}}}"#,
        r#"{"schema_version":1,"revision":null,"settings":{"profiles":{"A":{"on":[{"primary":false,"primary":true}]}}}}"#,
    ] {
        fixture("malformed", c.pipe("config write", input.as_bytes(), 3));
    }
    assert!(!c.config().exists());
}
#[test]
fn review_plain_summary() {
    let c = Case::new();
    fs::write(
        c.config(),
        format!(
            "{}\n[mqtt]\nhost='broker.example'\ndevice_id='pc'\nusername='synthetic-marker'\n",
            FILE.replace(
                "technology = 'hdmi'",
                "device_path='fixture-path'\nhardware_id='ABC1234'"
            )
        ),
    )
    .unwrap();
    let out = c.command("config read").output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("2 displays") && text.contains("2 profiles"));
    for marker in [
        "broker.example",
        "synthetic-marker",
        "fixture-path",
        "ABC1234",
    ] {
        assert!(!text.contains(marker));
    }
}
#[test]
fn review_inline_comments() {
    let c = Case::new();
    let raw = r#"[displays.z]
technology="hdmi"
[displays.a]
technology="displayport"
[profiles.Both]
on=[
 # first cable
 {display="z", primary=true, resolution="1920x1080", refresh="60"}, # z trailing
 # second cable
 {display="a", resolution="1920x1080", refresh="60"}, # a trailing
]
"#;
    fs::write(c.config(), raw).unwrap();
    let mut req = write_request(&c);
    req["settings"]["profiles"]["Both"]["on"]
        .as_array_mut()
        .unwrap()
        .reverse();
    c.edit("config write", req, 0);
    let text = c.text();
    assert!(
        text.find("# a trailing").unwrap() < text.find("# z trailing").unwrap(),
        "{text}"
    );
    assert!(text.find("# second cable").unwrap() < text.find("# first cable").unwrap());
    assert!(text.find("display=\"a\"").unwrap() < text.find("# first cable").unwrap());
    fs::write(c.config(), raw).unwrap();
    c.run("profiles capture Both --force", 0);
    let text = c.text();
    assert!(
        text.find("# a trailing").unwrap() < text.find("# z trailing").unwrap(),
        "{text}"
    );
    assert!(text.find("# second cable").unwrap() < text.find("# first cable").unwrap());
}
#[test]
fn review_capture_warning() {
    let c = Case::new();
    c.init();
    c.edit(
        "profiles allow-mqtt current --enable",
        json!({"schema_version":1,"revision":c.read()["revision"]}),
        0,
    );
    let result = c.run("profiles capture current --force", 0);
    assert_eq!(result["previously_allowed"], true);
    assert!(
        result["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("MQTT"))
    );
    assert_eq!(
        c.read()["settings"]["profiles"]["current"]["unattended"],
        false
    );
}
#[test]
fn review_bom() {
    let c = Case::new();
    fs::write(c.config(), format!("\u{feff}{FILE}")).unwrap();
    let mut req = write_request(&c);
    req["settings"]["profiles"]["A"]["on"][0]["refresh"] = json!("75");
    c.edit("config write", req, 0);
    assert_eq!(
        c.text(),
        format!("\u{feff}{}", FILE.replace("'60'", "\"75\""))
    );
}
#[test]
fn review_backup_rotation() {
    let c = Case::new();
    fs::write(c.config(), FILE).unwrap();
    let bak = |suffix: &str| c.0.join(format!("config.toml.bak{suffix}"));
    for suffix in [".01", ".txt", ".2.old", ".0"] {
        fs::write(bak(suffix), "keep").unwrap();
    }
    let mut saved = vec![];
    for i in 0..14 {
        saved.push(c.text());
        let mut req = write_request(&c);
        req["settings"]["profiles"]["A"]["on"][0]["refresh"] = json!(format!("{}", 70 + i));
        c.edit("config write", req, 0);
    }
    assert_eq!(fs::read_to_string(bak("")).unwrap(), FILE);
    for i in 1..5 {
        assert!(!bak(&format!(".{i}")).exists());
    }
    for (i, s) in saved.iter().enumerate().skip(5) {
        assert_eq!(fs::read_to_string(bak(&format!(".{i}"))).unwrap(), *s);
    }
    for suffix in [".01", ".txt", ".2.old", ".0"] {
        assert_eq!(fs::read_to_string(bak(suffix)).unwrap(), "keep");
    }
}
#[cfg(unix)]
#[test]
fn review_backup_links() {
    let c = Case::new();
    fs::write(c.config(), FILE).unwrap();
    let bak = |i: usize| c.0.join(format!("config.toml.bak.{i}"));
    fs::write(c.0.join("config.toml.bak"), "first").unwrap();
    std::os::unix::fs::symlink(c.config(), bak(1)).unwrap();
    fs::create_dir(bak(2)).unwrap();
    fs::hard_link(c.config(), bak(3)).unwrap();
    for i in 4..=13 {
        fs::write(bak(i), "old").unwrap();
    }
    c.edit(
        "profiles delete A",
        json!({"schema_version":1,"revision":c.read()["revision"]}),
        0,
    );
    assert!(bak(1).is_symlink() && bak(2).is_dir() && bak(3).is_file());
    assert!(!bak(4).exists() && !bak(5).exists());
    assert_eq!(fs::read_to_string(bak(14)).unwrap(), FILE);
}
#[test]
fn review_effective_mqtt() {
    let c = Case::new();
    fs::write(c.config(),"[displays]\n[mqtt]\nhost='broker.example'\ndevice_id='pc'\ntls=true\n[mqtt.discovery]\nprefix='ha'\n").unwrap();
    let r = c.read();
    assert_eq!(
        r["effective_mqtt"],
        json!({"host":"broker.example","device_id":"pc","tls":true,"port":8883,"username":null,"topic_prefix":"display2mqtt","allow_restore":false,"max_command_age_s":30,"discovery":{"enabled":false,"prefix":"ha","birth_topic":"ha/status"}})
    );
    assert!(r["settings"]["mqtt"].get("port").is_none());
}
#[test]
fn review_invalid_field() {
    let c = Case::new();
    fs::write(c.config(), FILE).unwrap();
    let mut req = write_request(&c);
    req["settings"]["profiles"]["A"]["on"][0]["refresh"] = json!("synthetic-marker");
    let e = c.edit("config write", req, 3);
    assert_eq!(e["field"], "profiles.A.on[0].refresh");
    assert_eq!(e["reason"], "invalid_refresh");
    let mut bad = write_request(&c);
    bad["settings"]["profiles"]["A"]["on"][0]["position"] = json!([null, 0]);
    let e = c.edit("config write", bad, 3);
    assert_eq!(e["field"], "profiles.A.on[0].position[0]");
    assert_eq!(e["reason"], "invalid_value");
    fs::write(
        c.config(),
        "[displays]\n[mqtt]\nhost='broker.example'\ndevice_id='pc'\nport=0",
    )
    .unwrap();
    let e = c.run("config read", 3);
    assert_eq!(e["field"], "mqtt.port");
    assert_eq!(e["reason"], "invalid_port");
}
#[test]
fn review_alias_codes() {
    let c = Case::new();
    assert_eq!(c.run("displays list", 0)["alias_error"], "config_missing");
    fs::write(
        c.config(),
        "[displays.x]\ntechnology='hdmi'\n[displays.y]\ntechnology='hdmi'",
    )
    .unwrap();
    assert_eq!(
        c.run("displays list", 0)["alias_error"],
        "display_double_match"
    );
    fs::write(c.config(), "broken").unwrap();
    assert_eq!(c.run("displays list", 0)["alias_error"], "invalid_settings");
}
#[test]
fn review_password_device() {
    let c = Case::new();
    fs::write(c.config(), include_str!("../../../../config/example.toml")).unwrap();
    fixture(
        "conflict",
        c.pipe(
            "config set-password --device-id stale",
            b"synthetic-marker",
            3,
        ),
    );
    assert_eq!(c.read()["password_stored"], false);
    fixture(
        "password",
        c.pipe(
            "config set-password --device-id gaming-pc",
            b"synthetic-marker",
            0,
        ),
    );
}
#[test]
fn review_preview() {
    let c = Case::new();
    let draft = c.run("config init --dry-run", 0);
    fixture("preview", draft.clone());
    assert!(draft["settings"]["profiles"]["current"]["on"][0]["timing"]["value"].is_string());
    assert_eq!(fs::read_dir(&c.0).unwrap().count(), 0);
    c.edit("config write", draft.clone(), 0);
    assert_eq!(c.read()["settings"], draft["settings"]);
}

#[test]
fn review_password_device_during_input() {
    use std::io::{BufRead, BufReader};
    let c = Case::new();
    let cfg = "[displays]\n[mqtt]\nhost='broker.example'\nusername='example'\ndevice_id='pc'\n";
    fs::write(c.config(), cfg).unwrap();
    let mut child = c
        .command("config set-password --device-id pc --json")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn_owned();
    // The transport warning proves the initial configuration was read.
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    stderr.read_line(&mut line).unwrap();
    fs::write(c.config(), cfg.replace("'pc'", "'other'")).unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"synthetic-marker")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(line.contains("Warning"));
    fixture("conflict", serde_json::from_slice(&out.stdout).unwrap());
    assert_eq!(c.read()["password_stored"], false);
    fs::write(c.config(), cfg).unwrap();
    assert_eq!(c.read()["password_stored"], false);
}

#[test]
fn init_warns_for_each_revoked_profile() {
    let c = Case::new();
    c.init();
    c.run("profiles capture keep", 0);
    for name in ["dp_only", "hdmi_only", "keep"] {
        c.edit(
            &format!("profiles allow-mqtt {name} --enable"),
            json!({"schema_version":1,"revision":c.read()["revision"]}),
            0,
        );
    }
    let report = c.run("config init --force", 0);
    assert_eq!(report["previously_allowed"], true);
    let warnings = report["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 2);
    for name in ["dp_only", "hdmi_only"] {
        assert!(warnings.iter().any(|w| w.as_str().unwrap().contains(name)));
    }
    assert_eq!(c.read()["settings"]["profiles"]["keep"]["unattended"], true);
    assert_ne!(c.run("config init --force", 0)["previously_allowed"], true);
}

#[test]
fn private_error_paths() {
    let c = Case::new();
    fs::write(c.config(), FILE).unwrap();
    for (field, parent) in [
        (json!({"mqtt":{"synthetic-marker.port":true}}), "mqtt"),
        (
            json!({"mqtt":{"password":{"synthetic-marker":null}}}),
            "mqtt.password",
        ),
        (
            json!({"mqtt":{"discovery":{"synthetic-marker":null}}}),
            "mqtt.discovery",
        ),
        (
            json!({"profiles":{"synthetic-marker":{"on":[]}}}),
            "profiles.*.on",
        ),
        (
            json!({"displays":{"synthetic-marker":{"technology":null}}}),
            "displays.*.technology",
        ),
        (
            json!({"profiles":{"A":{"on":[{"synthetic-marker":false}]}}}),
            "profiles.A.on[0]",
        ),
        (
            json!({"profiles":{"password":{"synthetic-marker":null}}}),
            "profiles.*",
        ),
        (json!({"synthetic-marker":false}), "settings"),
    ] {
        let mut req = write_request(&c);
        for (k, v) in field.as_object().unwrap() {
            req["settings"][k] = v.clone();
        }
        let response = c.edit("config write", req, 3);
        assert_eq!(response["field"], parent);
    }
    for (raw, parent) in [
        ("[displays]\n[mqtt]\n'synthetic-marker.x'=true", "mqtt"),
        (
            "[displays]\n[profiles.'synthetic-marker.name']\non=[]",
            "profiles.*.on",
        ),
        (
            "[displays.synthetic-marker]\ntechnology='broken'",
            "displays.*.technology",
        ),
    ] {
        fs::write(c.config(), raw).unwrap();
        let response = c.run("config read", 3);
        assert_eq!(response["field"], parent);
        assert!(!response.to_string().contains("synthetic-marker"));
    }
}

#[test]
fn backup_case_collision() {
    let c = Case::new();
    fs::write(c.config(), FILE).unwrap();
    fs::write(c.0.join("config.toml.bak"), "first").unwrap();
    fs::write(c.0.join("config.toml.bak.1"), "second").unwrap();
    let other = c.0.join("CONFIG.toml");
    if !other.exists() {
        // Case-sensitive systems still exercise the collision with an
        // occupied but ineligible first numbered slot.
        fs::create_dir(c.0.join("config.toml.bak.2")).unwrap();
        c.edit(
            "profiles delete A",
            json!({"schema_version":1,"revision":c.read()["revision"]}),
            0,
        );
        assert_eq!(
            fs::read_to_string(c.0.join("config.toml.bak.3")).unwrap(),
            FILE
        );
    } else {
        let mut child = Command::new(BIN)
            .arg("--config")
            .arg(other)
            .args(["--json", "profiles", "delete", "A"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn_owned();
        let req = json!({"schema_version":1,"revision":c.read()["revision"]});
        child
            .stdin
            .take()
            .unwrap()
            .write_all(req.to_string().as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            fs::read_to_string(c.0.join("CONFIG.toml.bak.2")).unwrap(),
            FILE
        );
    }
    assert_eq!(
        fs::read_to_string(c.0.join("config.toml.bak.1")).unwrap(),
        "second"
    );
}

#[test]
fn backup_nonfiles_do_not_set_number() {
    let c = Case::new();
    fs::write(c.config(), FILE).unwrap();
    fs::write(c.0.join("config.toml.bak"), "first").unwrap();
    fs::create_dir(c.0.join("config.toml.bak.707")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(c.config(), c.0.join("config.toml.bak.708")).unwrap();
    c.edit(
        "profiles delete A",
        json!({"schema_version":1,"revision":c.read()["revision"]}),
        0,
    );
    assert_eq!(
        fs::read_to_string(c.0.join("config.toml.bak.1")).unwrap(),
        FILE
    );
}

#[test]
fn backup_exhaustion_wraps() {
    let c = Case::new();
    fs::write(c.config(), FILE).unwrap();
    fs::write(c.0.join("config.toml.bak"), "first").unwrap();
    fs::write(c.0.join(format!("config.toml.bak.{}", u64::MAX)), "last").unwrap();
    fs::write(c.0.join("config.toml.bak.1"), "occupied").unwrap();
    c.edit(
        "profiles delete A",
        json!({"schema_version":1,"revision":c.read()["revision"]}),
        0,
    );
    assert_eq!(
        fs::read_to_string(c.0.join("config.toml.bak.2")).unwrap(),
        FILE
    );
    assert_eq!(
        fs::read_to_string(c.0.join("config.toml.bak.1")).unwrap(),
        "occupied"
    );
}

#[test]
fn backup_exhaustion_with_occupied_range() {
    let c = Case::new();
    fs::write(c.config(), FILE).unwrap();
    fs::write(c.0.join("config.toml.bak"), "first").unwrap();
    for i in (1..=256u64).chain([u64::MAX]) {
        fs::write(c.0.join(format!("config.toml.bak.{i}")), "copy").unwrap();
    }
    c.edit(
        "profiles delete A",
        json!({"schema_version":1,"revision":c.read()["revision"]}),
        0,
    );
    assert_eq!(
        fs::read_to_string(c.0.join("config.toml.bak.257")).unwrap(),
        FILE
    );
}

#[test]
fn probe_rejects_broken_json_without_echoing_password() {
    let c = Case::new();
    for input in [
        r#"{"password":"synthetic-marker" "#,
        r#"{"schema_version":1,"mqtt":{},"mqtt":{}}"#,
    ] {
        assert_eq!(
            c.pipe("config test-mqtt", input.as_bytes(), 3)["code"],
            "invalid_input"
        );
    }
}

#[test]
fn published_config_verification_failure_is_a_warning() {
    let c = Case::new();
    c.run("config init", 0);
    let r = c.fault("config init --force", 0, "verification-failed");
    assert!(
        r["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("Settings saved"))
    );
    let mut req = write_request(&c);
    req["settings"]["mqtt"] = json!({"host":"broker.example","device_id":"desktop"});
    let mut child = c
        .command("config write --json")
        .env("DISPLAY2MQTT_SIM_FAULT", "verification-failed")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn_owned();
    write!(child.stdin.take().unwrap(), "{req}").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let mut answer: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(answer["revision"], c.read()["revision"]);
    assert_ne!(answer["revision"], req["revision"]);
    answer["revision"] = json!("opaque");
    let fixtures: Value =
        serde_json::from_str(include_str!("../fixtures/daemon-control.json")).unwrap();
    assert_eq!(answer, fixtures["unverified"]);
    let warning = fixtures["unverified"]["warnings"][0].as_str().unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains(warning));
    assert!(!c.config().with_extension("toml.bak.2").exists());
    c.run("config validate", 0);
}

#[test]
fn broker_input_and_password_errors_are_fixed() {
    let c = Case::new();
    let req = json!({"schema_version":1,"mqtt":{"host":"127.0.0.1","username":"someone","device_id":"test"}});
    for line in ["\n".into(), "a\nb".into(), "a\r".into(), "x".repeat(2561)] {
        assert_eq!(
            c.pipe("config test-mqtt", format!("{req}\n{line}").as_bytes(), 3)["code"],
            "invalid_password"
        );
    }
    assert_eq!(
        c.edit("config test-mqtt", req.clone(), 3)["code"],
        "password_missing"
    );
    let mut bad = req;
    bad["mqtt"]["port"] = json!(0);
    let r = c.edit("config test-mqtt", bad, 3);
    assert_eq!(r["field"], "mqtt.port");
    assert_eq!(r["reason"], "invalid_port");
    assert_eq!(
        c.pipe("config test-mqtt", &vec![b'x'; 4 * 1024 * 1024 + 1], 3)["code"],
        "invalid_input"
    );
    assert!(!c.config().exists());
}

#[test]
fn custom_capture_survives_settings_round_trip() {
    let c = Case::new();
    c.init();
    c.run("profiles apply dp_only", 0);
    let path = c.0.join("Display2MQTT/sim/layout.json");
    let mut layout: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    layout[0][1]["custom_scaling"] = json!(true);
    fs::write(&path, layout.to_string()).unwrap();
    let result = c.run("profiles capture custom", 0);
    assert!(result["warnings"].to_string().contains("custom scaling"));
    let r = c.read();
    let timing = &r["settings"]["profiles"]["custom"]["on"][0]["timing"]["value"];
    assert_eq!(timing, "v2:custom:fixture-0");
    let mut req = json!({"schema_version":1,"revision":r["revision"],"settings":r["settings"]});
    req["settings"]["profiles"]["custom"]["on"][0]["refresh"] = json!("60");
    c.edit("config write", req, 0);
    assert_eq!(
        &c.read()["settings"]["profiles"]["custom"]["on"][0]["timing"]["value"],
        timing
    );
    let result = c.run("profiles apply custom", 0);
    assert!(result["warning"].as_str().unwrap().contains("mode"));
}

#[test]
fn custom_capture_warns_on_apply_and_no_change() {
    let c = Case::new();
    c.init();
    c.run("profiles apply hdmi_only", 0);
    fs::write(
        c.config(),
        c.text().replace("v1:fixture-0", "v2:custom:fixture-0"),
    )
    .unwrap();
    let result = c.run("profiles apply dp_only", 0);
    assert_eq!(result["outcome"], "applied");
    assert!(
        result["warning"]
            .as_str()
            .unwrap()
            .contains("graphics driver")
    );
    assert!(c.run("profiles apply dp_only", 0)["warning"].is_string());
}

#[test]
fn handwritten_profile_reactivates_without_scaling_warning() {
    let c = Case::new();
    c.init();
    c.run("profiles apply dp_only", 0);
    fs::write(
        c.config(),
        FILE.replace("[profiles.Zoo]", "[profiles.Zoo]\noff = ['a']"),
    )
    .unwrap();
    let result = c.run("profiles apply Zoo", 0);
    assert_eq!(result["outcome"], "applied");
    assert!(result.get("warning").is_none());
}

fn guarded() -> (Case, Value, PathBuf) {
    let c = Case::new();
    fs::write(
        c.config(),
        format!("{FILE}\n[mqtt]\nhost='old.example'\nusername='user'\ndevice_id='pc'\n"),
    )
    .unwrap();
    c.pipe("config set-password", b" synthetic-marker ", 0);
    let dir = c.0.join("Display2MQTT/sim");
    fs::write(dir.join("test-password-next"), b"second-marker").unwrap();
    let mut req = write_request(&c);
    req["clear_password"] = json!(true);
    req["settings"]["mqtt"]["host"] = json!("new.example");
    (c, req, dir)
}
fn guarded_write(c: &Case, req: &Value, fault: &str, code: i32) -> Value {
    let mut child = c
        .command("--json config write")
        .env("DISPLAY2MQTT_SIM_FAULT", fault)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn_owned();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(req.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    for marker in ["synthetic-marker", "second-marker"] {
        assert!(!format!("{out:?}").contains(marker));
        for stream in [&out.stdout, &out.stderr] {
            assert!(!String::from_utf8_lossy(stream).contains(marker));
        }
    }
    assert_eq!(out.status.code(), Some(code));
    serde_json::from_slice(&out.stdout).unwrap()
}
fn originals(dir: &std::path::Path) {
    assert!(fs::read(dir.join("test-password-pc")).unwrap() == b" synthetic-marker ");
    assert!(fs::read(dir.join("test-password-next")).unwrap() == b"second-marker");
}
fn refused(id: &str, fault: &str, expected: &str) {
    let (c, mut req, dir) = guarded();
    let old = c.text();
    req["settings"]["mqtt"]["device_id"] = json!(id);
    let reply = guarded_write(&c, &req, fault, 3);
    assert_eq!(reply["code"], expected);
    if expected == "config_io" {
        assert_eq!(reply["reason"], "replace_refused");
    }
    assert_eq!(old, c.text());
    originals(&dir);
    assert!(!c.0.join("config.toml.display2mqtt.tmp").exists());
}
#[test]
fn guarded_refusal_same_id() {
    refused("pc", "refuse-replace", "config_io")
}
#[test]
fn guarded_refusal_changed_id() {
    refused("next", "refuse-replace", "config_io")
}
#[test]
fn guarded_second_clear_fails() {
    refused("next", "fail-second-clear", "password_clear_failed")
}
#[test]
fn guarded_restore_fails() {
    let (c, mut req, dir) = guarded();
    let old = c.text();
    req["settings"]["mqtt"]["device_id"] = json!("next");
    assert_eq!(
        guarded_write(&c, &req, "fail-restore", 3)["code"],
        "password_restore_failed"
    );
    assert_eq!(old, c.text());
    assert!(!dir.join("test-password-pc").exists());
    assert!(fs::read(dir.join("test-password-next")).unwrap() == b"second-marker");
}
#[test]
fn guarded_cleared_at_replace_and_no_secrets_in_output() {
    let (c, mut req, dir) = guarded();
    req["settings"]["mqtt"]["device_id"] = json!("next");
    assert_eq!(guarded_write(&c, &req, "observe-clear", 0)["changed"], true);
    assert!(!dir.join("test-password-pc").exists());
    assert!(!dir.join("test-password-next").exists());
    assert!(c.text().contains("new.example"));
}
#[test]
fn guarded_late_warning_does_not_restore() {
    let (c, req, dir) = guarded();
    assert!(
        !guarded_write(&c, &req, "verification-failed", 0)["warnings"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(!dir.join("test-password-pc").exists());
    assert!(c.text().contains("new.example"));
}
#[test]
fn guarded_no_file_change() {
    let (c, mut req, dir) = guarded();
    req["settings"] = c.read()["settings"].clone();
    let reply = guarded_write(&c, &req, "", 0);
    assert_eq!(reply["changed"], false);
    assert_eq!(reply["restart_required"], true);
    assert_eq!(reply["password_cleared"], true);
    let again = guarded_write(&c, &req, "", 0);
    assert_eq!(again["restart_required"], false);
    assert_eq!(again["password_cleared"], false);
    assert!(!dir.join("test-password-pc").exists());
    assert!(dir.join("test-password-next").exists());
}
fn preflight(edit: impl FnOnce(&mut Value), code: &str) {
    let (c, mut req, dir) = guarded();
    let old = c.text();
    edit(&mut req);
    assert_eq!(
        guarded_write(&c, &req, "fail-password-read", 3)["code"],
        code
    );
    assert_eq!(old, c.text());
    originals(&dir);
}
#[test]
fn guarded_stale() {
    preflight(|req| req["revision"] = json!("old"), "config_changed")
}
#[test]
fn guarded_confirmation() {
    preflight(
        |req| req["settings"]["profiles"]["Zoo"]["unattended"] = json!(false),
        "profile_mqtt_enabled",
    )
}
#[test]
fn guarded_invalid() {
    preflight(
        |req| req["settings"]["mqtt"]["device_id"] = json!("!"),
        "invalid_settings",
    )
}
#[test]
fn guarded_legacy_set_respects_reservation() {
    let (c, _, dir) = guarded();
    fs::write(c.0.join("config.toml.display2mqtt.tmp"), b"busy").unwrap();
    c.pipe("config set-password", b"replacement", 3);
    originals(&dir);
}

// Start the competing command only once the first writer has cleared the entry.
fn refusing_writer(c: &Case, req: &Value, dir: &std::path::Path) -> common::OwnedChild {
    let mut child = c
        .command("--json config write")
        .env("DISPLAY2MQTT_SIM_FAULT", "refuse-replace")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn_owned();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(req.to_string().as_bytes())
        .unwrap();
    let start = Instant::now();
    while dir.join("test-password-pc").exists() {
        assert!(start.elapsed() < Duration::from_secs(5) && child.try_wait().unwrap().is_none());
        std::thread::sleep(Duration::from_millis(10));
    }
    child
}
#[test]
fn shared_store_second_file_changes_broker_during_refusal() {
    let (c, req, dir) = guarded();
    let other = Case(c.0.join("second"));
    fs::create_dir(&other.0).unwrap();
    fs::copy(c.config(), other.config()).unwrap();
    let first = refusing_writer(&c, &req, &dir);
    let mut second = other
        .command("--json config write")
        .env("LOCALAPPDATA", &c.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn_owned();
    second
        .stdin
        .take()
        .unwrap()
        .write_all(req.to_string().as_bytes())
        .unwrap();
    let out = second.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(first.wait_with_output().unwrap().status.code(), Some(3));
    assert!(other.text().contains("new.example"));
    assert!(c.text().contains("old.example"));
    assert!(!dir.join("test-password-pc").exists());
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["password_cleared"],
        true
    );
}
#[test]
fn shared_store_explicit_clear_survives_refusal() {
    let (c, req, dir) = guarded();
    let first = refusing_writer(&c, &req, &dir);
    c.run("config clear-password --device-id pc", 0);
    assert_eq!(first.wait_with_output().unwrap().status.code(), Some(3));
    assert!(!dir.join("test-password-pc").exists());
}
#[test]
fn shared_store_timeout_leaves_both_unchanged() {
    let (c, req, dir) = guarded();
    let lock = fs::File::create(dir.join("password.lock")).unwrap();
    lock.lock().unwrap();
    let start = Instant::now();
    let reply = guarded_write(&c, &req, "", 9);
    assert_eq!(reply["code"], "password_busy");
    assert!(start.elapsed() < Duration::from_secs(8));
    assert!(!c.config().with_extension("toml.bak").exists());
    assert!(c.text().contains("old.example"));
    originals(&dir);
}
#[test]
fn shared_store_blocks_set_after_input() {
    let (c, _, dir) = guarded();
    let lock = fs::File::create(dir.join("password.lock")).unwrap();
    lock.lock().unwrap();
    assert_eq!(
        c.pipe("config set-password", b"replacement", 9)["code"],
        "password_busy"
    );
    originals(&dir);
}
#[test]
fn shared_store_identity_changes_clear_automatically() {
    let (c, _, dir) = guarded();
    for (field, value) in [
        ("host", json!("new.example")),
        ("port", json!(1884)),
        ("tls", json!(true)),
        ("username", json!("another")),
        ("device_id", json!("next")),
    ] {
        let mut req = write_request(&c);
        req["settings"]["mqtt"][field] = value;
        let reply = c.edit("config write", req, 0);
        assert!(!dir.join("test-password-pc").exists(), "{field}");
        assert_eq!(reply["password_cleared"], true);
        if field != "device_id" {
            c.pipe("config set-password", b"synthetic-marker", 0);
        }
    }
    assert!(!dir.join("test-password-next").exists());
}
#[test]
fn shared_store_first_broker_clears_even_with_false() {
    let (c, mut req, dir) = guarded();
    fs::write(c.config(), FILE).unwrap();
    req["revision"] = c.read()["revision"].clone();
    req["clear_password"] = json!(false);
    req["confirm_mqtt_change"] = json!(true);
    let reply = c.edit("config write", req, 0);
    assert!(!dir.join("test-password-pc").exists());
    assert_eq!(reply["password_cleared"], true);
}
#[test]
fn shared_store_unrelated_changes_never_read_password() {
    let (c, _, dir) = guarded();
    let mut label = write_request(&c);
    label["settings"]["profiles"]["Zoo"]["display_name"] = json!("Desk");
    let before = c.read();
    let saved = guarded_write(&c, &label, "fail-password-read", 0);
    assert_eq!(saved["restart_required"], false);
    originals(&dir);
    let after = c.read();
    assert_ne!(before["revision"], after["revision"]);
    assert!(after["runtime_revision"].is_string());
    assert_eq!(before["runtime_revision"], after["runtime_revision"]);
    let mut req = write_request(&c);
    let m = &mut req["settings"]["mqtt"];
    m["port"] = json!(1883);
    m["tls"] = json!(false);
    m["discovery"] = json!({"enabled":true});
    m["topic_prefix"] = json!("other");
    req["settings"]["profiles"]["Zoo"]["unattended"] = json!(false);
    req["confirm_mqtt_change"] = json!(true);
    let reply = guarded_write(&c, &req, "fail-password-read", 0);
    assert_eq!(reply["restart_required"], true);
    assert_ne!(after["runtime_revision"], c.read()["runtime_revision"]);
    originals(&dir);
    assert_eq!(reply["password_cleared"], false);
}

#[test]
fn guarded_empty_current_does_not_block_a_broker_change() {
    let (c, req, dir) = guarded();
    let current = dir.join("test-password-pc");
    fs::write(&current, []).unwrap();
    let reply = guarded_write(&c, &req, "", 0);
    assert_eq!(reply["password_cleared"], true);
    assert!(!current.exists());
    assert!(c.text().contains("new.example"));
}

#[test]
fn guarded_oversized_destination_does_not_block_an_id_change() {
    let (c, mut req, dir) = guarded();
    req["settings"]["mqtt"]["device_id"] = json!("next");
    let next = dir.join("test-password-next");
    fs::write(&next, [b'x'; 2561]).unwrap();
    let reply = guarded_write(&c, &req, "", 0);
    assert_eq!(reply["password_cleared"], true);
    assert!(!next.exists() && !dir.join("test-password-pc").exists());
}

#[test]
fn guarded_refusal_restores_only_the_usable_entry() {
    let (c, mut req, dir) = guarded();
    req["settings"]["mqtt"]["device_id"] = json!("next");
    let old = c.text();
    let current = dir.join("test-password-pc");
    let next = dir.join("test-password-next");
    for (bad, good, size) in [(&current, &next, 2561), (&next, &current, 0)] {
        fs::write(bad, vec![b'x'; size]).unwrap();
        fs::write(good, b" synthetic-marker ").unwrap();
        let reply = guarded_write(&c, &req, "refuse-replace", 3);
        assert_eq!(reply["reason"], "replace_refused");
        assert_eq!(c.text(), old);
        assert!(!bad.exists());
        assert!(fs::read(good).unwrap() == b" synthetic-marker ");
    }
}

#[test]
fn guarded_read_error_blocks_clearing_until_the_store_is_readable() {
    let (c, mut req, dir) = guarded();
    req["settings"]["mqtt"]["device_id"] = json!("next");
    let old = c.text();
    let current = dir.join("test-password-pc");
    let next = dir.join("test-password-next");
    fs::write(&current, []).unwrap();
    let saved = dir.join("saved-entry");
    fs::rename(&next, &saved).unwrap();
    fs::create_dir(&next).unwrap();
    assert_eq!(guarded_write(&c, &req, "", 3)["code"], "password_clear_failed");
    assert_eq!(c.text(), old);
    assert!(current.is_file() && next.is_dir());
    assert!(!c.config().with_extension("toml.bak").exists());
    fs::rename(&next, dir.join("unreadable")).unwrap();
    fs::rename(saved, &next).unwrap();
    assert_eq!(guarded_write(&c, &req, "", 0)["password_cleared"], true);
    assert!(!current.exists() && !next.exists());
}

// Hold the store as the winning writer. Once the other process has staged
// its request, publish the winning file and credential before releasing it.
fn changed_during_password_wait(first_save: bool, fault: &str) {
    let (c, mut req, dir) = guarded();
    let winner = c.text().replace("old.example", "winner.example");
    if first_save {
        fs::rename(c.config(), c.0.join("initial")).unwrap();
        req["revision"] = Value::Null;
        req["confirm_mqtt_change"] = json!(true);
    } else {
        req["settings"] = c.read()["settings"].clone();
    }
    let lock = fs::File::options()
        .write(true)
        .open(dir.join("password.lock"))
        .unwrap();
    lock.lock().unwrap();
    let mut child = c
        .command("--json config write")
        .env("DISPLAY2MQTT_SIM_FAULT", fault)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn_owned();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(req.to_string().as_bytes())
        .unwrap();
    let stage = c.config().with_extension("toml.display2mqtt.tmp");
    let start = Instant::now();
    while !stage.metadata().is_ok_and(|m| m.len() > 0) {
        assert!(start.elapsed() < Duration::from_secs(5) && child.try_wait().unwrap().is_none());
        std::thread::sleep(Duration::from_millis(10));
    }
    fs::write(c.config(), &winner).unwrap();
    let password = dir.join("test-password-pc");
    fs::write(&password, b"second-marker").unwrap();
    drop(lock);
    let out = child.wait_with_output().unwrap();
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(c.text(), winner);
    assert!(!stage.exists());
    assert!(fs::read(password).is_ok_and(|v| v == b"second-marker"));
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(reply["code"], "config_changed");
}

#[test]
fn first_save_preserves_the_winner_after_password_wait() {
    changed_during_password_wait(true, "");
    changed_during_password_wait(true, "fail-password-read");
}

#[test]
fn password_only_removal_rechecks_the_file_after_password_wait() {
    changed_during_password_wait(false, "");
    changed_during_password_wait(false, "fail-password-read");
}

#[test]
fn readable_edit_keeps_identity_and_approval() {
    let c = Case::new();
    fs::write(c.config(), FILE).unwrap();
    let mut req = write_request(&c);
    req["settings"]["profiles"]["Zoo"]["display_name"] = json!("Office");
    let result = c.edit("config write", req, 0);
    assert_eq!(result["restart_required"], false);
    assert_eq!(result["password_cleared"], false);
    let read = c.read();
    assert_eq!(
        read["settings"]["profiles"]["Zoo"]["display_name"],
        "Office"
    );
    assert_eq!(read["settings"]["profiles"]["Zoo"]["unattended"], true);
    assert_eq!(c.run("profiles list", 0)["profiles"], json!(["Zoo", "A"]));
    let mut req = write_request(&c);
    req["settings"]["profiles"]["Zoo"]["display_name"] = json!("a");
    assert_eq!(
        c.edit("config write", req, 3)["reason"],
        "duplicate_display_name"
    );
    let rename = json!({"schema_version":1,"revision":read["revision"],"confirm_mqtt_change":true});
    c.edit("profiles rename Zoo study", rename, 0);
    let mut req = write_request(&c);
    let profile = &mut req["settings"]["profiles"]["study"];
    assert_eq!(profile["display_name"], "Office");
    profile.as_object_mut().unwrap().remove("display_name");
    assert_eq!(c.edit("config write", req, 0)["restart_required"], false);
    assert!(!c.text().contains("display_name"));
}

#[test]
fn readable_setup_and_capture() {
    let c = Case::new();
    c.run("config init", 0);
    let doc = c.read();
    for command in ["profiles list", "status", "doctor"] {
        let out = c.command(command).output().unwrap();
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("current — All displays"),
            "{command}"
        );
    }
    for (key, label) in [
        ("current", "All displays"),
        ("dp_only", "DisplayPort only"),
        ("hdmi_only", "HDMI only"),
    ] {
        assert_eq!(doc["settings"]["profiles"][key]["display_name"], label);
    }
    c.run("profiles capture desk --display-name Office", 0);
    c.run("profiles capture desk --force", 0);
    assert_eq!(
        c.read()["settings"]["profiles"]["desk"]["display_name"],
        "Office"
    );
}
