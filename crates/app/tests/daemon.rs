#![cfg(all(unix, feature = "sim"))]
#![forbid(unsafe_code)]
#[path = "../../mqtt/tests/broker/mod.rs"]
#[allow(dead_code)]
mod broker;
mod common;
use broker::{Broker, Packet};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader},
    net::{TcpListener, TcpStream},
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
const BASE: &str = "display2mqtt/gaming-pc/";
const WAIT: Duration = Duration::from_secs(8);
const SECRET: &str = "synthetic-private-value";
fn wait(mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < WAIT, "deadline");
        thread::sleep(Duration::from_millis(15))
    }
}
fn accept(l: &TcpListener) -> TcpStream {
    let mut socket = None;
    wait(|| {
        socket = l.accept().ok();
        socket.is_some()
    });
    let (s, peer) = socket.unwrap();
    assert!(peer.ip().is_loopback());
    s.set_nonblocking(false).unwrap();
    s.set_read_timeout(Some(WAIT)).unwrap();
    s.set_write_timeout(Some(WAIT)).unwrap();
    s.set_nodelay(true).unwrap();
    s
}
type Wire = Broker<TcpStream>;
impl Wire {
    fn next_message(&mut self) -> (String, Value) {
        loop {
            match self.recv() {
                Packet::PubAck(_) => continue,
                Packet::Publish(p) => {
                    self.ack(p.pkid);
                    let topic = p.topic.strip_prefix(BASE).unwrap_or(&p.topic);
                    assert_eq!(p.retain, topic != "result");
                    let v = serde_json::from_slice(&p.payload)
                        .unwrap_or_else(|_| Value::String(String::from_utf8(p.payload).unwrap()));
                    return (topic.into(), v);
                }
                _ => panic!("expected publication"),
            }
        }
    }
    fn expect(&mut self, topic: &str) -> Value {
        let (actual, v) = self.next_message();
        assert_eq!(actual, topic);
        v
    }
    fn online(&mut self) -> Value {
        self.online_messages().0
    }
    fn online_messages(&mut self) -> (Value, Value) {
        let state = self.expect("state");
        let diagnostics = self.expect("diagnostics");
        assert_eq!(self.expect("availability"), "online");
        (state, diagnostics)
    }
    fn request(&mut self, action: &str, id: &str) -> Value {
        if action == "plain" {
            self.publish(&format!("{BASE}profile/set"), "kvm", false)
        } else {
            let mut v = json!({"action":action,"request_id":id});
            if action == "apply" {
                v["profile"] = json!(match id {
                    "private" => "kvm",
                    "unknown" => "absent",
                    _ => "gaming",
                })
            }
            self.publish(&format!("{BASE}command"), &v.to_string(), false);
        }
        let mut verified = None;
        loop {
            let (topic, v) = self.next_message();
            match topic.as_str() {
                "result" => {
                    if action != "plain" {
                        assert_eq!(v["request_id"], id)
                    }
                    if v["changed"] == true && v["success"] == true {
                        let state: Value = verified.expect("state before success");
                        assert_eq!(state["last_request_id"], id);
                        assert_eq!(state["profile"], v["actual_profile"]);
                    }
                    return v;
                }
                "state" if v["transitioning"] == false => verified = Some(v),
                "state" | "diagnostics" => (),
                _ => panic!("unexpected topic"),
            }
        }
    }
}
use common::{OwnedChild, SpawnOwned};
struct Case {
    root: PathBuf,
    l: TcpListener,
    child: Option<OwnedChild>,
}
impl Drop for Case {
    fn drop(&mut self) {
        drop(self.child.take());
        // Read-only recovery tests may unwind before restoring permissions.
        if thread::panicking() {
            let _ = fs::set_permissions(self.dir(), fs::Permissions::from_mode(0o700));
        }
        common::cleanup(&self.root);
    }
}
impl Case {
    fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "daemon-{}-{}",
            std::process::id(),
            thread::current().name().unwrap()
        ));
        fs::create_dir(&root).unwrap();
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        l.set_nonblocking(true).unwrap();
        let c = Self {
            root,
            l,
            child: None,
        };
        fs::create_dir_all(c.dir()).unwrap();
        c.configure(true);
        c
    }
    fn dir(&self) -> PathBuf {
        self.root.join("Display2MQTT/sim")
    }
    fn configure(&self, approved: bool) {
        let s = include_str!("../../../config/example.toml")
            .replace("broker.example", "127.0.0.1")
            .replace("8883", &self.l.local_addr().unwrap().port().to_string())
            .replace("tls = true", "tls = false")
            .replace("unattended = true", "unattended = false");
        let s = if approved {
            s.replacen("unattended = false", "unattended = true", 1)
                .replace("allow_restore = false", "allow_restore = true")
        } else {
            s
        };
        fs::write(self.root.join("Display2MQTT/config.toml"), s).unwrap();
    }
    fn cmd(&self, args: &str) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_display2mqtt"));
        c.env("APPDATA", &self.root)
            .env("LOCALAPPDATA", &self.root)
            .env_remove("DISPLAY2MQTT_SIM_FAULT")
            .env_remove("DISPLAY2MQTT_SIM_DESKTOP")
            .env("DISPLAY2MQTT_MQTT_PASSWORD", SECRET)
            .args(args.split_whitespace())
            .arg("--json")
            .arg("--verbose")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }
    fn launch(&mut self, r: &Child, path: &std::path::Path, fault: &str) {
        wait(|| self.dir().join("sim-launch").exists());
        self.child = Some(
            self.cmd("daemon --background")
                .arg("--config")
                .arg(path)
                .env("DISPLAY2MQTT_LAUNCH_ID", r.id().to_string())
                .env("DISPLAY2MQTT_SIM_FAULT", fault)
                .spawn_owned(),
        );
    }
    fn start(&mut self) {
        assert!(self.child.is_none());
        self.child = Some(self.cmd("daemon").spawn_owned());
        wait(|| {
            assert!(
                self.child.as_mut().unwrap().try_wait().unwrap().is_none(),
                "early daemon exit"
            );
            self.log().contains("started") || self.dir().join("daemon.log").is_symlink()
        })
    }
    fn log(&self) -> String {
        fs::read_to_string(self.dir().join("daemon.log")).unwrap_or_default()
    }
    fn connect(&self) -> Wire {
        let mut w = Wire::new(accept(&self.l));
        w.connect(0);
        let Packet::Subscribe(id, topics) = w.recv() else {
            panic!()
        };
        assert_eq!(topics.len(), 3);
        w.suback(id, 3);
        w
    }
    fn discovery(&self) -> Wire {
        let mut w = self.connect();
        w.expect("homeassistant/device/display2mqtt_gaming-pc/config");
        w
    }
    fn interrupt(&self) {
        assert!(
            Command::new("kill")
                .args(["-INT", &self.child.as_ref().unwrap().id().to_string()])
                .status()
                .unwrap()
                .success()
        )
    }
    fn finish(&mut self) {
        wait(|| self.child.as_mut().unwrap().try_wait().unwrap().is_some());
        let o = self.child.take().unwrap().wait_with_output().unwrap();
        assert!(o.status.success());
        let rotated = fs::read(self.dir().join("daemon.log.1")).unwrap_or_default();
        for text in [o.stdout, o.stderr, self.log().into_bytes(), rotated] {
            let s = String::from_utf8(text).unwrap();
            for private in [
                SECRET,
                "fixture-",
                "gaming-pc",
                "127.0.0.1",
                "gaming",
                "kvm",
            ] {
                assert!(!s.contains(private), "private text in daemon output");
            }
        }
    }
    fn stop(&mut self, mut w: Wire) {
        self.interrupt();
        loop {
            let (t, v) = w.next_message();
            if t == "availability" {
                assert_eq!(v, "offline");
                break;
            }
        }
        assert!(matches!(w.recv(), Packet::Disconnect));
        self.finish()
    }
}
#[test]
fn status_cannot_confirm_a_cached_profile_after_read_failure() {
    let mut c = Case::new();
    assert!(c.cmd("profiles apply gaming").status().unwrap().success());
    c.start();
    let mut w = c.discovery();
    assert_eq!(w.online()["profile"], "gaming");
    let path = c.dir().join("layout.json");
    let layout = fs::read(&path).unwrap();
    fs::write(&path, "unreadable").unwrap();
    let failed = w.request("status", "failed");
    assert_eq!(failed["success"], false);
    assert_eq!(failed["error"]["code"], "internal");
    assert_eq!(failed.get("actual_profile"), Some(&Value::Null));
    fs::write(path, layout).unwrap();
    let recovered = w.request("status", "fresh");
    assert_eq!(recovered["success"], true);
    assert_eq!(recovered["actual_profile"], "gaming");
    c.stop(w)
}

#[test]
fn commands_reconnect_and_stop() {
    let mut c = Case::new();
    c.start();
    let mut w = c.discovery();
    assert_eq!(w.online()["active_display_count"], 2);
    assert_eq!(w.request("status", "s")["success"], true);
    for action in ["apply", "plain"] {
        assert_eq!(
            w.request(action, "private")["error"]["code"],
            "profile_not_allowed"
        )
    }
    assert_eq!(
        w.request("apply", "unknown")["error"]["code"],
        "unknown_profile"
    );
    assert!(!c.dir().join("journal.json").exists());
    assert_eq!(w.request("apply", "a")["changed"], true);
    assert_eq!(w.request("apply", "same")["changed"], false);
    drop(w);
    let mut w = c.discovery();
    assert_eq!(w.online()["profile"], "gaming");
    fs::remove_file(c.dir().join("layout.json")).unwrap();
    let restored = w.request("restore", "r");
    assert_eq!(restored["success"], true);
    assert_eq!(restored["changed"], true);
    assert_eq!(restored["actual_profile"], "gaming");
    c.stop(w)
}
#[test]
fn singleton_kill_and_discovery_removal() {
    let mut c = Case::new();
    c.start();
    let mut w = c.discovery();
    let (_, diagnostics) = w.online_messages();
    assert_eq!(diagnostics["profiles"], json!(["gaming"]));
    assert_eq!(diagnostics["allow_restore"], true);
    assert_eq!(diagnostics["discovery"], true);
    let mut second = c.cmd("daemon --config absent.toml").spawn_owned();
    wait(|| second.try_wait().unwrap().is_some());
    let o = second.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(9));
    assert!(
        String::from_utf8(o.stderr)
            .unwrap()
            .contains("already running")
    );
    let mut p = c.child.take().unwrap();
    p.kill().unwrap();
    p.wait().unwrap();
    drop(w);
    c.configure(false);
    c.start();
    let mut w = c.connect();
    let topic = "homeassistant/device/display2mqtt_gaming-pc/config";
    let removed = w.expect(topic);
    assert_eq!(
        removed["components"]["profile"],
        json!({"platform":"select"})
    );
    assert!(w.expect(topic)["components"].get("profile").is_none());
    let (_, diagnostics) = w.online_messages();
    assert_eq!(diagnostics["profiles"], json!([]));
    assert_eq!(diagnostics["allow_restore"], false);
    assert_eq!(diagnostics["discovery"], true);
    assert_eq!(
        w.request("restore", "disabled")["error"]["code"],
        "action_not_allowed"
    );
    c.stop(w)
}
#[test]
fn busy_and_session() {
    let mut c = Case::new();
    c.start();
    let mut w = c.discovery();
    w.online();
    let lock = fs::File::open(c.dir().join("fixture.lock")).unwrap();
    lock.lock().unwrap();
    assert_eq!(w.request("apply", "locked")["error"]["code"], "busy");
    drop(lock);
    let mut local = c
        .cmd("profiles apply kvm --confirm 10")
        .stdin(Stdio::piped())
        .spawn_owned();
    let mut line = String::new();
    BufReader::new(local.stderr.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert!(line.contains("keep"));
    let journal = c.dir().join("journal.json");
    let before = fs::read(&journal).unwrap();
    assert_eq!(w.request("restore", "test")["error"]["code"], "busy");
    assert_eq!(before, fs::read(journal).unwrap());
    drop(local.stdin.take());
    assert!(local.wait().unwrap().success());
    wait(|| common::slot_free(&c.root).unwrap());
    fs::write(c.dir().join("session-unavailable"), []).unwrap();
    assert_eq!(
        w.request("apply", "remote")["error"]["code"],
        "session_unavailable"
    );
    assert_eq!(w.expect("diagnostics")["session"], "remote");
    c.stop(w)
}
#[test]
fn stop_during_retry() {
    let mut c = Case::new();
    let slot = fs::File::create(c.dir().join("guard.slot")).unwrap();
    slot.lock().unwrap();
    c.start();
    wait(|| c.log().contains("busy"));
    thread::sleep(Duration::from_millis(1200));
    assert_eq!(c.log().matches("busy").count(), 1);
    assert!(c.l.accept().is_err());
    c.interrupt();
    c.finish()
}
fn pending_test(c: &Case) {
    assert!(c.cmd("profiles apply gaming").status().unwrap().success());
    let path = c.dir().join("journal.json");
    let mut j: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    j["data"]["kind"] = json!("confirm");
    j["data"]["state"] = json!({"pending":{"deadline":{"secs":1,"nanos":0}}});
    fs::write(path, j.to_string()).unwrap();
}

#[test]
fn pending_waits_for_displays_before_online() {
    let mut c = Case::new();
    assert!(c.cmd("profiles apply kvm").status().unwrap().success());
    pending_test(&c);
    let journal = c.dir().join("journal.json");
    let pending = fs::read(&journal).unwrap();
    let layout = c.dir().join("layout.json");
    let unconfirmed = fs::read(&layout).unwrap();
    fs::write(&layout, "[]").unwrap();
    c.start();
    wait(|| {
        assert!(
            fs::read(&journal).unwrap() == pending,
            "recovery consumed without displays"
        );
        c.log().contains("display missing")
    });
    assert!(c.l.accept().is_err());
    fs::write(layout, unconfirmed).unwrap();
    let mut w = c.discovery();
    let state = w.online();
    assert_eq!(state["profile"], "kvm");
    assert_eq!(state["active_display_count"], 1);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(journal).unwrap()).unwrap()["data"]["state"],
        "rolled_back"
    );
    c.stop(w)
}

#[test]
fn idle_console_without_displays_is_online() {
    let mut c = Case::new();
    fs::write(c.dir().join("layout.json"), "[]").unwrap();
    c.start();
    let mut w = c.discovery();
    assert_eq!(w.online()["active_display_count"], 0);
    assert_eq!(
        w.request("apply", "absent")["error"]["code"],
        "display_missing"
    );
    assert!(!c.dir().join("journal.json").exists());
    c.stop(w)
}

#[test]
fn mqtt_after_failed_close_keeps_manual_layout() {
    let mut c = Case::new();
    c.start();
    let mut w = c.discovery();
    assert_eq!(w.online()["active_display_count"], 2);
    pending_test(&c);
    let path = c.dir().join("layout.json");
    let manual = fs::read(&path).unwrap();
    // The local test already returned to the original two-output desktop.
    fs::remove_file(&path).unwrap();
    let perms = c.dir().metadata().unwrap().permissions();
    fs::set_permissions(c.dir(), fs::Permissions::from_mode(0o500)).unwrap();
    let blocked = w.request("apply", "blocked");
    fs::set_permissions(c.dir(), perms).unwrap();
    assert_eq!(blocked["error"]["code"], "internal");
    // A user selected gaming by hand. Requesting it again must be a no-op,
    // even when a fresh engine is constructed on the worker for this job.
    fs::write(&path, &manual).unwrap();
    let repeated = w.request("apply", "manual");
    assert_eq!(repeated["success"], true);
    assert_eq!(
        repeated["changed"], false,
        "obsolete rollback before the requested apply"
    );
    assert_eq!(fs::read(path).unwrap(), manual);
    let j: Value =
        serde_json::from_slice(&fs::read(c.dir().join("journal.json")).unwrap()).unwrap();
    assert_eq!(j["data"]["state"], "rolled_back");
    c.stop(w)
}

#[test]
fn publication_warning_after_manual_change() {
    let mut c = Case::new();
    assert!(c.cmd("profiles apply gaming").status().unwrap().success());
    let path = c.dir().join("journal.json");
    let mut j: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    j["data"]["state"] = json!({"committing":{"persisted":true}});
    fs::write(path, j.to_string()).unwrap();
    fs::remove_file(c.dir().join("layout.json")).unwrap();
    let known = c.dir().join("known-good.json");
    fs::remove_file(&known).unwrap();
    fs::create_dir(known).unwrap();
    c.start();
    let mut w = c.discovery();
    assert_eq!(w.online()["active_display_count"], 2);
    assert!(c.log().contains("storage warning"));
    assert!(!c.log().contains("applied"));
    fs::write(c.dir().join("session-unavailable"), []).unwrap();
    assert_eq!(
        w.request("apply", "remote")["error"]["code"],
        "session_unavailable"
    );
    assert_eq!(c.log().matches("storage warning").count(), 2);
    c.stop(w)
}

#[test]
fn recover_before_online() {
    let mut c = Case::new();
    pending_test(&c);
    let remote = c.dir().join("session-unavailable");
    fs::write(&remote, []).unwrap();
    c.start();
    wait(|| c.log().contains("session"));
    assert!(c.l.accept().is_err());
    fs::remove_file(remote).unwrap();
    let mut w = c.discovery();
    assert_eq!(w.online()["active_display_count"], 2);
    c.stop(w)
}
#[test]
fn damaged_journal_is_preserved_and_logged() {
    let mut c = Case::new();
    fs::write(c.dir().join("journal.json"), "broken").unwrap();
    c.start();
    let mut w = c.discovery();
    w.online();
    assert!(c.log().contains("damaged journal"));
    assert!(
        fs::read_dir(c.dir()).unwrap().flatten().any(|e| e
            .path()
            .extension()
            .is_some_and(|x| x == "corrupt")
            && fs::read(e.path()).unwrap() == b"broken")
    );
    c.stop(w)
}
#[test]
fn journal_read_failure_retries() {
    let mut c = Case::new();
    let path = c.dir().join("journal.json");
    fs::create_dir(&path).unwrap();
    c.start();
    wait(|| c.log().contains("journal unavailable"));
    assert!(c.l.accept().is_err());
    fs::remove_dir(path).unwrap();
    let mut w = c.discovery();
    w.online();
    c.stop(w)
}
#[test]
fn cannot_close_stays_offline() {
    let mut c = Case::new();
    assert!(c.cmd("profiles apply gaming").status().unwrap().success());
    let path = c.dir().join("journal.json");
    let mut j: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    j["data"]["state"] = json!("applying");
    fs::write(&path, j.to_string()).unwrap();
    // The original layout is back. Only the journal needs to change.
    fs::remove_file(c.dir().join("layout.json")).unwrap();
    for file in ["daemon.lock", "daemon.log"] {
        fs::File::create(c.dir().join(file)).unwrap();
    }
    let permissions = c.dir().metadata().unwrap().permissions();
    fs::set_permissions(c.dir(), fs::Permissions::from_mode(0o500)).unwrap();
    c.start();
    wait(|| c.log().contains("journal") || c.log().contains("rolled back"));
    fs::set_permissions(c.dir(), permissions).unwrap();
    assert!(
        c.log().contains("journal"),
        "announced completion without closing"
    );
    assert!(c.l.accept().is_err());
    let mut w = c.discovery();
    w.online();
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap()["data"]["state"],
        "rolled_back"
    );
    c.stop(w)
}
#[test]
fn private_files_and_nonfatal_writes() {
    let mut c = Case::new();
    let target = c.root.join("untouched");
    fs::write(&target, "safe").unwrap();
    for file in ["daemon.log", "entities.json"] {
        symlink(&target, c.dir().join(file)).unwrap()
    }
    c.start();
    let mut w = c.discovery();
    w.online();
    assert_eq!(w.request("apply", "a")["changed"], true);
    c.stop(w);
    assert_eq!(fs::read_to_string(target).unwrap(), "safe");
    for file in ["daemon.log", "entities.json"] {
        assert!(c.dir().join(file).is_symlink());
        fs::remove_file(c.dir().join(file)).unwrap()
    }
    fs::write(c.dir().join("daemon.log"), vec![b'x'; 65536]).unwrap();
    fs::write(c.dir().join("entities.json"), "broken").unwrap();
    c.start();
    let mut w = c.discovery();
    w.online();
    c.stop(w);
    assert!(c.log().contains("entities unreadable"));
    assert_eq!(
        c.dir().join("daemon.log.1").metadata().unwrap().len(),
        65536
    );
}
#[test]
fn stop_drains_running_apply() {
    let mut c = Case::new();
    c.child = Some(
        c.cmd("daemon")
            .env("DISPLAY2MQTT_SIM_FAULT", "pause-apply")
            .spawn_owned(),
    );
    let mut w = c.discovery();
    w.online();
    w.publish(
        &format!("{BASE}command"),
        r#"{"action":"apply","profile":"gaming","request_id":"running"}"#,
        false,
    );
    assert_eq!(w.expect("state")["transitioning"], true);
    // Interrupt inside apply, without racing the display mutex timeout.
    wait(|| c.dir().join("apply-paused").exists());
    c.interrupt();
    assert_eq!(w.expect("state")["profile"], "gaming");
    assert_eq!(w.expect("result")["success"], true);
    w.expect("diagnostics");
    assert_eq!(w.expect("availability"), "offline");
    assert!(matches!(w.recv(), Packet::Disconnect));
    c.finish()
}
#[test]
fn empty_password_is_absent() {
    let mut c = Case::new();
    let path = c.root.join("Display2MQTT/config.toml");
    let s = fs::read_to_string(&path)
        .unwrap()
        .replace("username =", "# username =");
    fs::write(path, s).unwrap();
    assert_eq!(c.cmd("daemon").output().unwrap().status.code(), Some(3));
    c.child = Some(
        c.cmd("daemon")
            .env("DISPLAY2MQTT_MQTT_PASSWORD", "")
            .spawn_owned(),
    );
    let mut w = c.discovery();
    w.online();
    c.stop(w)
}

#[test]
fn idle_remote_without_outputs_is_online() {
    let mut c = Case::new();
    fs::write(c.dir().join("layout.json"), "[]").unwrap();
    fs::write(c.dir().join("session-unavailable"), []).unwrap();
    c.start();
    let mut w = c.discovery();
    assert_eq!(w.expect("state")["active_display_count"], 0);
    assert_eq!(w.expect("diagnostics")["session"], "remote");
    assert_eq!(w.expect("availability"), "online");
    assert_eq!(
        w.request("apply", "a")["error"]["code"],
        "session_unavailable"
    );
    c.stop(w)
}

#[test]
fn broker_absent_then_returns() {
    let mut c = Case::new();
    let addr = c.l.local_addr().unwrap();
    drop(std::mem::replace(
        &mut c.l,
        TcpListener::bind(("127.0.0.1", 0)).unwrap(),
    ));
    c.start();
    thread::sleep(Duration::from_secs(2));
    c.l = TcpListener::bind(addr).unwrap();
    c.l.set_nonblocking(true).unwrap();
    let mut w = c.discovery();
    w.online();
    assert_eq!(w.request("status", "s")["success"], true);
    c.stop(w);
    assert_eq!(c.log().matches("MQTT connection failed").count(), 1);
    assert!(!c.log().contains("login refused"));
}

#[test]
fn refused_login_is_distinct_and_private() {
    let mut c = Case::new();
    c.start();
    for code in [4, 5] {
        Wire::new(accept(&c.l)).connect(code);
    }
    let mut w = c.discovery();
    w.online();
    assert_eq!(w.request("apply", "a")["changed"], true);
    let path = c.dir().join("daemon.log");
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_len(65536)
        .unwrap();
    c.stop(w);
    let rotated = fs::read_to_string(c.dir().join("daemon.log.1")).unwrap();
    assert_eq!(rotated.matches("MQTT login refused").count(), 1);
    assert!(rotated.contains("check user name and password"));
    assert!(!rotated.contains("MQTT connection failed"));
}

#[test]
fn stop_drains_running_rollback() {
    let mut c = Case::new();
    assert!(c.cmd("profiles apply kvm").status().unwrap().success());
    let layout = c.dir().join("layout.json");
    let before = fs::read(&layout).unwrap();
    c.child = Some(
        c.cmd("daemon")
            .env("DISPLAY2MQTT_SIM_FAULT", "recovery")
            .spawn_owned(),
    );
    let mut w = c.discovery();
    w.online();
    w.publish(
        &format!("{BASE}command"),
        r#"{"action":"apply","profile":"gaming","request_id":"rollback"}"#,
        false,
    );
    assert_eq!(w.expect("state")["transitioning"], true);
    // Empty topology pauses the engine. Return only the inactive DP
    // output so verification fails while the previous HDMI is missing.
    wait(|| fs::read(&layout).unwrap() == b"[]");
    let mut partial: Vec<Value> = serde_json::from_slice(&before).unwrap();
    partial.truncate(1);
    let temp = layout.with_extension("partial");
    fs::write(&temp, serde_json::to_vec(&partial).unwrap()).unwrap();
    fs::rename(&temp, &layout).unwrap();
    let journal = c.dir().join("journal.json");
    wait(|| {
        serde_json::from_slice::<Value>(&fs::read(&journal).unwrap()).unwrap()["data"]["state"]
            == "recovering"
    });
    c.interrupt();
    thread::sleep(Duration::from_millis(100));
    c.interrupt();
    // Return the missing displays during the engine's rollback retry budget.
    fs::write(&temp, before).unwrap();
    fs::rename(temp, layout).unwrap();
    assert_eq!(w.expect("state")["profile"], "kvm");
    assert_eq!(w.expect("result")["error"]["code"], "rolled_back");
    w.expect("diagnostics");
    assert_eq!(w.expect("availability"), "offline");
    assert!(matches!(w.recv(), Packet::Disconnect));
    c.finish();
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(journal).unwrap()).unwrap()["data"]["state"],
        "rolled_back"
    );
}

#[test]
fn extension_marker_must_be_removed_before_online() {
    let mut c = Case::new();
    assert!(c.cmd("profiles apply gaming").status().unwrap().success());
    let path = c.dir().join("journal.json");
    let mut j: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    j["data"]["kind"] = json!("extend");
    j["data"]["state"] = json!("extending");
    for snapshot in ["previous", "target"] {
        j["data"][snapshot] = json!({"outputs":[]});
    }
    fs::write(&path, j.to_string()).unwrap();
    // Display changes still work when only the state folder is read-only.
    fs::rename(c.dir().join("layout.json"), c.root.join("layout.json")).unwrap();
    for file in ["daemon.lock", "daemon.log"] {
        fs::File::create(c.dir().join(file)).unwrap();
    }
    let permissions = c.dir().metadata().unwrap().permissions();
    fs::set_permissions(c.dir(), fs::Permissions::from_mode(0o500)).unwrap();
    c.child = Some(
        c.cmd("daemon")
            .env("DISPLAY2MQTT_SIM_DESKTOP", &c.root)
            .spawn_owned(),
    );
    wait(|| c.log().contains("journal") || c.log().contains("applied"));
    fs::set_permissions(c.dir(), permissions).unwrap();
    assert!(
        c.log().contains("journal"),
        "announced completion with a live extension marker"
    );
    assert!(c.l.accept().is_err());
    let mut w = c.discovery();
    assert_eq!(w.online()["active_display_count"], 2);
    assert!(!path.exists());
    c.stop(w)
}

impl Case {
    fn password_cmd(&self, args: &str, input: &[u8], code: i32) -> Value {
        use std::io::Write;
        let mut p = self.cmd(args).stdin(Stdio::piped()).spawn_owned();
        let _ = p.stdin.take().unwrap().write_all(input);
        let o = p.wait_with_output().unwrap();
        for bytes in [&o.stdout, &o.stderr] {
            assert!(!String::from_utf8_lossy(bytes).contains(SECRET));
        }
        assert_eq!(o.status.code(), Some(code));
        serde_json::from_slice(&o.stdout).unwrap()
    }
    fn login(&mut self, override_value: &str, expected: &str) {
        self.child = Some(
            self.cmd("daemon")
                .env("DISPLAY2MQTT_MQTT_PASSWORD", override_value)
                .spawn_owned(),
        );
        self.check_login(expected);
    }
    fn check_login(&mut self, expected: &str) {
        // These short MQTT 3.1.1 CONNECT fixtures have a one-byte remaining length.
        let s = accept(&self.l);
        let mut buf = [0; 130];
        wait(|| {
            let n = s.peek(&mut buf).unwrap();
            n >= 2 && n >= 2 + usize::from(buf[1])
        });
        let end = 2 + usize::from(buf[1]);
        assert_eq!(buf[9] & 0xc0, 0xc0);
        let start = end - expected.len();
        assert!(buf[start..end] == *expected.as_bytes());
        assert_eq!(buf[start - 2..start], (expected.len() as u16).to_be_bytes());
        let mut w = Wire::new(s);
        w.connect(0);
        let Packet::Subscribe(id, _) = w.recv() else {
            panic!()
        };
        w.suback(id, 3);
        w.expect("homeassistant/device/display2mqtt_gaming-pc/config");
        w.online();
        self.stop(w);
    }
}

#[test]
fn password_commands_guard_the_file_revision() {
    let c = Case::new();
    let revision = || {
        control(&c, "config read", 0)["revision"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let old = revision();
    let command = |action: &str, token: &str| {
        format!("config {action}-password --device-id gaming-pc --revision {token}")
    };
    c.password_cmd(&command("set", &old), SECRET.as_bytes(), 0);
    let path = c.root.join("Display2MQTT/config.toml");
    let source = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("# edited\n{source}")).unwrap();
    for action in ["clear", "set"] {
        assert_eq!(
            c.password_cmd(&command(action, &old), &[], 3)["code"],
            "config_changed"
        );
    }
    assert_eq!(control(&c, "config read", 0)["password_stored"], true);
    c.password_cmd(&command("clear", &revision()), &[], 0);
    assert_eq!(control(&c, "config read", 0)["password_stored"], false);
    fs::remove_file(path).unwrap();
    assert_eq!(
        control(&c, &command("clear", &old), 3)["code"],
        "config_changed"
    );
}

#[test]
fn password_lifecycle() {
    let mut c = Case::new();
    assert_eq!(c.password_cmd("doctor", &[], 0)["password_stored"], false);
    c.password_cmd(
        "config set-password",
        format!("{SECRET}\r\nignored").as_bytes(),
        0,
    );
    assert_eq!(c.password_cmd("doctor", &[], 0)["password_stored"], true);
    assert!(c.l.accept().is_err());
    c.login("", SECRET);
    let next = format!(" {SECRET}é ");
    c.password_cmd("config set-password", next.as_bytes(), 0);
    c.login("", &next);
    c.login(SECRET, SECRET);
    let path = c.root.join("Display2MQTT/config.toml");
    let cfg = fs::read_to_string(&path).unwrap();
    fs::write(&path, cfg.replace("gaming-pc", "other")).unwrap();
    assert_eq!(c.password_cmd("doctor", &[], 0)["password_stored"], false);
    fs::write(path, cfg).unwrap();
    for _ in 0..2 {
        c.password_cmd("config clear-password", &[], 0);
    }
    assert_eq!(c.password_cmd("doctor", &[], 0)["password_stored"], false);
}

#[test]
fn password_missing() {
    let mut c = Case::new();
    c.child = Some(
        c.cmd("daemon")
            .env_remove("DISPLAY2MQTT_MQTT_PASSWORD")
            .spawn_owned(),
    );
    wait(|| {
        assert!(c.l.accept().is_err(), "connected without a password");
        c.child.as_mut().unwrap().try_wait().unwrap().is_some()
    });
    let o = c.child.take().unwrap().wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(3));
    assert!(
        String::from_utf8_lossy(&o.stderr)
            .contains("No MQTT password stored. Run display2mqtt config set-password.")
    );
}

#[test]
fn password_retry() {
    let mut c = Case::new();
    let path = c.dir().join("test-password-gaming-pc");
    fs::create_dir(&path).unwrap();
    c.child = Some(
        c.cmd("daemon")
            .env_remove("DISPLAY2MQTT_MQTT_PASSWORD")
            .spawn_owned(),
    );
    wait(|| {
        assert!(c.l.accept().is_err(), "connected with unreadable store");
        c.log().contains("Cannot read MQTT password")
    });
    thread::sleep(Duration::from_millis(1300));
    assert!(c.l.accept().is_err());
    assert_eq!(c.log().matches("Cannot read MQTT password").count(), 1);
    fs::remove_dir(path).unwrap();
    c.password_cmd("config set-password", SECRET.as_bytes(), 0);
    c.check_login(SECRET);
}

#[test]
fn password_bounds() {
    let c = Case::new();
    let max = "é".repeat(1280);
    c.password_cmd("config set-password", format!("{max}\r\n").as_bytes(), 0);
    for bad in [
        b"".as_slice(),
        b"\n",
        b"\xff",
        b"x\0y",
        format!("{max}x").as_bytes(),
    ] {
        c.password_cmd("config set-password", bad, 3);
    }
    c.password_cmd(&format!("config set-password {SECRET}"), &[], 2);
    let p = c.dir().join("test-password-gaming-pc");
    assert!(fs::read(&p).unwrap() == max.as_bytes());
    assert_eq!(fs::metadata(p).unwrap().permissions().mode() & 0o077, 0);
}

#[test]
fn password_config_first() {
    let c = Case::new();
    fs::write(c.root.join("Display2MQTT/config.toml"), "[displays]\n").unwrap();
    assert!(
        c.password_cmd("doctor", &[], 0)
            .get("password_stored")
            .is_none()
    );
    assert_eq!(
        c.password_cmd("config set-password", &[], 3)["error"],
        "Missing MQTT settings"
    );
}

#[test]
fn startup_registration() {
    let c = Case::new();
    let run = |args: &str, code| {
        let o = c.cmd(args).output().unwrap();
        assert_eq!(o.status.code(), Some(code), "{o:?}");
        assert!(!format!("{o:?}").contains(SECRET));
        serde_json::from_slice::<Value>(&o.stdout).unwrap()
    };
    assert_eq!(run("startup status", 0)["registered"], false);
    assert!(
        run("startup enable", 3)["error"]
            .as_str()
            .unwrap()
            .contains("set-password")
    );
    let file = c.root.join("Display2MQTT/config.toml");
    let good = fs::read_to_string(&file).unwrap();
    fs::write(&file, "invalid").unwrap();
    run("startup enable", 3);
    fs::write(&file, good).unwrap();
    fs::write(c.dir().join("test-password-gaming-pc"), SECRET).unwrap();
    run("startup enable", 0);
    run("startup enable", 0);
    let s = run("startup status", 0);
    assert_eq!(s["config_path"], json!(file));
    assert_eq!(s["registered"], true);
    assert_eq!(s["moved"], false);
    assert_eq!(s["running"], false);
    let registration = c.dir().join("test-run");
    let original = fs::read_to_string(&registration).unwrap();
    fs::write(&registration, original.to_ascii_uppercase()).unwrap();
    assert_eq!(run("startup status", 0)["moved"], false);
    fs::write(
        c.dir().join("test-run"),
        r#""/old folder/display2mqtt-launcher.exe""#,
    )
    .unwrap();
    assert_eq!(run("startup status", 0)["moved"], true);
    c.cmd("startup disable").status().unwrap();
    assert_eq!(run("startup disable", 0)["registered"], false);
}

#[test]
fn background_failure_and_retry() {
    let mut c = Case::new();
    let path = c.root.join("Display2MQTT/config.toml");
    fs::write(&path, "bad config").unwrap();
    let out = c.cmd("daemon --background").output().unwrap();
    assert_eq!(out.status.code(), Some(3));
    let out = c.cmd("startup status").output().unwrap();
    let data: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        data["last_failure"]
            .as_str()
            .unwrap()
            .contains("config validate")
    );
    assert!(!c.log().contains("bad config"));
    fs::remove_file(path).unwrap();
    c.child = Some(c.cmd("daemon --background").spawn_owned());
    wait(|| c.log().contains("Retrying file access"));
    wait(|| control(&c, "daemon status", 0)["started"] == false);
    c.configure(true);
    let mut w = c.discovery();
    w.online();
    let out = c.cmd("startup disable").output().unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["running"],
        true
    );
    c.stop(w);
}

#[test]
fn startup_bad_password() {
    let c = Case::new();
    let path = c.dir().join("test-password-gaming-pc");
    fs::write(&path, SECRET).unwrap();
    let custom = c.root.join("custom file.toml");
    fs::copy(c.root.join("Display2MQTT/config.toml"), &custom).unwrap();
    assert!(
        c.cmd("startup enable")
            .arg("--config")
            .arg(&custom)
            .status()
            .unwrap()
            .success()
    );
    let registration = fs::read_to_string(c.dir().join("test-run")).unwrap();
    assert!(registration.ends_with(&format!(r#" --config "{}""#, custom.display())));
    fs::write(&path, b"bad\npassword").unwrap();
    assert_eq!(c.cmd("startup enable").status().unwrap().code(), Some(3));
    assert_eq!(
        fs::read_to_string(c.dir().join("test-run")).unwrap(),
        registration
    );
}

fn startup_status(c: &Case) -> Value {
    let out = c.cmd("startup status").output().unwrap();
    assert!(out.status.success());
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn failure_time_and_rotation() {
    let c = Case::new();
    fs::write(
        c.dir().join("daemon.log.1"),
        "1709210096 failed: Missing MQTT settings\n",
    )
    .unwrap();
    fs::write(
        c.dir().join("daemon.log"),
        "1709210097 started\n1709210098 failed: untrusted text\n",
    )
    .unwrap();
    let status = startup_status(&c);
    assert_eq!(status["last_failure"], "Missing MQTT settings");
    assert_eq!(status["last_failure_utc"], "2024-02-29 12:34:56 UTC");
    fs::write(
        c.dir().join("daemon.log"),
        "1709210099 MQTT agent running\n1709210100 stopped\n",
    )
    .unwrap();
    assert!(startup_status(&c)["last_failure"].is_null());
}

#[test]
fn good_start_clears_failure() {
    let mut c = Case::new();
    fs::write(
        c.dir().join("daemon.log"),
        "1 failed: Missing MQTT settings\n",
    )
    .unwrap();
    c.start();
    let mut w = c.discovery();
    w.online();
    assert!(startup_status(&c)["last_failure"].is_null());
    c.stop(w);
    assert!(startup_status(&c)["last_failure"].is_null());
}

#[test]
fn duplicate_is_not_a_failure() {
    let mut c = Case::new();
    c.start();
    let mut w = c.discovery();
    w.online();
    assert_eq!(
        c.cmd("daemon --background").status().unwrap().code(),
        Some(9)
    );
    assert!(startup_status(&c)["last_failure"].is_null());
    assert!(!c.log().contains("failed:"));
    c.stop(w);
}

#[test]
fn short_status_lock_does_not_prevent_start() {
    for mode in ["daemon", "daemon --background"] {
        let mut c = Case::new();
        let lock = fs::File::create(c.dir().join("daemon.lock")).unwrap();
        lock.lock().unwrap();
        c.child = Some(c.cmd(mode).spawn_owned());
        wait(|| {
            assert!(
                c.child.as_mut().unwrap().try_wait().unwrap().is_none(),
                "{mode} exited during probe"
            );
            c.log().contains("Waiting for daemon lock")
        });
        drop(lock);
        assert!(
            c.child.as_mut().unwrap().try_wait().unwrap().is_none(),
            "{mode} exited during probe"
        );
        let mut w = c.discovery();
        w.online();
        c.stop(w);
    }
}
#[test]
fn stop_waiting_for_startup_lock() {
    let mut c = Case::new();
    let lock = fs::File::create(c.dir().join("daemon.lock")).unwrap();
    lock.lock().unwrap();
    c.child = Some(c.cmd("daemon --background").spawn_owned());
    wait(|| {
        assert!(c.child.as_mut().unwrap().try_wait().unwrap().is_none());
        c.log().contains("Waiting for daemon lock")
    });
    c.interrupt();
    c.finish();
    assert!(c.log().contains("stopped"));
    assert!(!c.log().contains("failed:"));
}
#[test]
fn moved_launcher_keeps_config() {
    let mut c = Case::new();
    let custom = c.root.join("Custom 設定.toml");
    fs::rename(c.root.join("Display2MQTT/config.toml"), &custom).unwrap();
    fs::write(
        c.dir().join("test-run"),
        format!(
            r#""/missing/display2mqtt-launcher.exe" --config "{}""#,
            custom.display()
        ),
    )
    .unwrap();
    assert_eq!(startup_status(&c)["moved"], true);
    c.child = Some(c.cmd("daemon --background").spawn_owned());
    let mut w = c.discovery();
    w.online();
    c.stop(w);
}
#[test]
fn invalid_mqtt_preserves_registration() {
    let c = Case::new();
    let path = c.root.join("Display2MQTT/config.toml");
    let good = fs::read_to_string(&path).unwrap();
    fs::write(c.dir().join("test-password-gaming-pc"), SECRET).unwrap();
    let previous = r#""/old/display2mqtt-launcher.exe""#;
    let registration = c.dir().join("test-run");
    fs::write(&registration, previous).unwrap();
    for invalid in [
        good.replace(
            "username = \"gaming-pc\"",
            &format!("username = \"{}\"", "é".repeat(32768)),
        ),
        good.replace(
            "topic_prefix = \"display2mqtt\"",
            "topic_prefix = \"bad+#\"",
        ),
    ] {
        fs::write(&path, invalid).unwrap();
        for args in ["startup enable", "config validate", "doctor", "daemon"] {
            let out = c.cmd(args).output().unwrap();
            assert_eq!(out.status.code(), Some(3), "{args}");
            let json: Value = serde_json::from_slice(&out.stdout).unwrap();
            if args == "doctor" {
                assert_eq!(json["config_valid"], false)
            }
            assert_eq!(fs::read_to_string(&registration).unwrap(), previous);
        }
    }
}

fn control(c: &Case, args: &str, exit: i32) -> Value {
    let o = c.cmd(args).output().unwrap();
    assert!(!format!("{o:?}").contains(SECRET));
    assert_eq!(o.status.code(), Some(exit), "{o:?}");
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["exit_code"], exit);
    v
}

#[test]
fn daemon_status_ignores_crashed_snapshot() {
    let c = Case::new();
    fs::write(c.dir().join("daemon-status.json"), "stale").unwrap();
    let v = control(&c, "daemon status", 0);
    assert_eq!(v["running"], false);
    assert_eq!(v["connected"], false);
    assert!(v["profile"].is_null());
}

#[test]
fn daemon_status_tracks_ready_disconnect_and_profile() {
    let mut c = Case::new();
    c.start();
    let mut w = c.discovery();
    w.online();
    w.request("apply", "a");
    wait(|| control(&c, "daemon status", 0)["profile"] == "gaming");
    let v = control(&c, "daemon status", 0);
    assert_eq!(v["connected"], true);
    assert_eq!(
        v["config_path"],
        json!(c.root.join("Display2MQTT/config.toml"))
    );
    let path = c.dir().join("daemon-status.json");
    let at = path.metadata().unwrap().modified().unwrap();
    w.request("status", "s");
    thread::sleep(Duration::from_millis(150));
    assert_eq!(path.metadata().unwrap().modified().unwrap(), at);
    drop(w);
    wait(|| control(&c, "daemon status", 0)["connected"] == false);
    assert!(control(&c, "daemon status", 0)["last_error"].is_string());
    let mut p = c.child.take().unwrap();
    p.kill().unwrap();
    p.wait().unwrap();
    assert_eq!(control(&c, "daemon status", 0)["running"], false);
}

#[test]
fn broker_test_explains_delivery_limit() {
    use std::io::Write;
    let c = Case::new();
    let mut p = Command::new(env!("CARGO_BIN_EXE_display2mqtt"))
        .args(["config", "test-mqtt"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn_owned();
    let draft = json!({"schema_version":1,"mqtt":{
        "host":"127.0.0.1","port":c.l.local_addr().unwrap().port(),"device_id":"desk"
    }});
    writeln!(p.stdin.take().unwrap(), "{draft}").unwrap();
    let mut w = Wire::new(accept(&c.l));
    assert!(matches!(w.recv(), Packet::Connect(_, None)));
    w.io.write_all(&[0x20, 2, 0, 0]).unwrap();
    let Packet::Subscribe(id, _) = w.recv() else {
        panic!()
    };
    let [hi, lo] = id.to_be_bytes();
    w.io.write_all(&[0x90, 4, hi, lo, 1, 1]).unwrap();
    assert!(matches!(w.recv(), Packet::Disconnect));
    let o = p.wait_with_output().unwrap();
    assert!(o.status.success());
    assert!(
        String::from_utf8(o.stdout)
            .unwrap()
            .contains("Message delivery was not tested")
    );
}

#[test]
fn test_mqtt_uses_distinct_client_without_will_or_publish() {
    use std::io::Write;
    let c = Case::new();
    for (login, grants, wrong_id, code) in [
        (0, &[1, 1][..], false, ""),
        (5, &[], false, "login_refused"),
        (0, &[1], false, "broker_protocol"),
        (0, &[1, 1, 1], false, "broker_protocol"),
        (0, &[1, 1], true, "broker_protocol"),
        (0, &[1, 0x80], false, "subscription_refused"),
        (0, &[0, 1], false, "broker_protocol"),
        (0, &[0x80, 0], false, "subscription_refused"),
        (0, &[0, 0x80], false, "subscription_refused"),
        (1, &[], false, "broker_protocol"),
        (2, &[], false, "client_id_refused"),
        (3, &[], false, "broker_unavailable"),
    ] {
        let mut p = c
            .cmd("config test-mqtt")
            .stdin(Stdio::piped())
            .spawn_owned();
        let draft = json!({"schema_version":1,"mqtt":{
            "host":"127.0.0.1","port":c.l.local_addr().unwrap().port(),
            "username":"test","device_id":"gaming-pc"
        }});
        writeln!(p.stdin.take().unwrap(), "{draft}\n{SECRET}").unwrap();
        let mut w = Wire::new(accept(&c.l));
        let Packet::Connect(id, None) = w.recv() else {
            panic!()
        };
        assert_ne!(id, "display2mqtt-gaming-pc");
        w.io.write_all(&[0x20, 2, 0, login]).unwrap();
        if login == 0 {
            let Packet::Subscribe(id, topics) = w.recv() else {
                panic!()
            };
            assert_eq!(
                topics,
                [format!("{BASE}command"), format!("{BASE}profile/set")]
            );
            if code.is_empty() {
                w.publish(&topics[1], "gaming", true);
                assert!(matches!(w.recv(), Packet::PubAck(_)));
            }
            let [hi, lo] = (id + u16::from(wrong_id)).to_be_bytes();
            w.io.write_all(&[0x90, 2 + grants.len() as u8, hi, lo])
                .unwrap();
            w.io.write_all(grants).unwrap();
            if code.is_empty() {
                assert!(matches!(w.recv(), Packet::Disconnect));
            }
        }
        let o = p.wait_with_output().unwrap();
        assert!(!format!("{o:?}").contains(SECRET));
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        let fixtures: Value =
            serde_json::from_str(include_str!("fixtures/daemon-control.json")).unwrap();
        assert_eq!(v, fixtures[if code.is_empty() { "plain" } else { code }]);
    }
    assert!(!c.dir().join("daemon.lock").exists());
    assert!(!c.dir().join("journal.json").exists());
}

#[test]
fn mqtt_approval_limit_preserves_settings_and_running_daemon() {
    let mut c = Case::new();
    let path = c.root.join("Display2MQTT/config.toml");
    let mut original = fs::read_to_string(&path).unwrap();
    // gaming is approved and kvm is private.
    for i in 1..128 {
        original.push_str(&format!(
            "[profiles.p{i}]\nunattended=true\non=[{{display='direct_dp',primary=true,resolution='100x50',refresh='60'}}]\n"
        ));
    }
    fs::write(&path, &original).unwrap();
    c.start();
    let mut w = c.discovery();
    let (_, d) = w.online_messages();
    status_ready(&c);
    assert_eq!(d["profiles"].as_array().unwrap().len(), 128);

    let read = control(&c, "config read", 0);
    let mut request = json!({"schema_version":1,"revision":read["revision"]});
    let check = |v: Value| {
        assert_eq!(v["code"], "invalid_settings");
        assert_eq!(v["field"], "profiles");
        assert_eq!(v["reason"], "too_many_approved_profiles");
        assert!(v["error"].as_str().unwrap().contains("128"));
    };
    check(c.password_cmd(
        "profiles allow-mqtt kvm --enable",
        request.to_string().as_bytes(),
        3,
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    request["settings"] = read["settings"].clone();
    request["settings"]["profiles"]["kvm"]["unattended"] = json!(true);
    request["confirm_mqtt_change"] = json!(true);
    check(c.password_cmd("config write", request.to_string().as_bytes(), 3));
    assert_eq!(fs::read_to_string(&path).unwrap(), original);

    let invalid = original.replace("unattended = false", "unattended = true");
    fs::write(&path, &invalid).unwrap();
    check(control(&c, "config read", 3));
    check(control(&c, "daemon restart", 3));
    assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
    assert_eq!(w.request("status", "still-running")["success"], true);
    c.stop(w);
    for command in ["config validate", "daemon"] {
        let v = control(&c, command, 3);
        assert!(v["error"].as_str().unwrap().contains("128"));
    }
    assert!(c.log().contains("unattended = false"));
}

#[test]
fn restart_validates_before_stop() {
    let mut c = Case::new();
    c.start();
    let mut w = c.discovery();
    w.online();
    status_ready(&c);
    fs::write(c.root.join("Display2MQTT/config.toml"), "bad").unwrap();
    assert_eq!(control(&c, "daemon restart", 3)["code"], "invalid_settings");
    assert_eq!(w.request("status", "ok")["success"], true);
    c.stop(w);
}

// The daemon can be online over MQTT shortly before its first status is on disk.
fn status_ready(c: &Case) {
    wait(|| control(c, "daemon status", 0)["config_path"].is_string());
}

fn restart_fault(c: &Case, fault: &str) -> OwnedChild {
    c.cmd("daemon restart")
        .env("DISPLAY2MQTT_SIM_FAULT", fault)
        .spawn_owned()
}
fn released(c: &Case) {
    for name in ["fixture.lock", "restart.lock"] {
        fs::File::open(c.dir().join(name))
            .unwrap()
            .try_lock()
            .unwrap();
    }
    assert!(c.cmd("profiles apply gaming").status().unwrap().success());
}
#[test]
fn restart_busy_preserves_daemon_test_and_journal() {
    let c = Case::new();
    let mut guard = c
        .cmd("profiles apply gaming --confirm 10")
        .stdin(Stdio::piped())
        .spawn_owned();
    let mut prompt = String::new();
    BufReader::new(guard.stderr.take().unwrap())
        .read_line(&mut prompt)
        .unwrap();
    assert!(prompt.contains("keep"));
    let journal = c.dir().join("journal.json");
    let before = fs::read(&journal).unwrap();
    let o = restart_fault(&c, "restart-short")
        .wait_with_output()
        .unwrap();
    assert_eq!(o.status.code(), Some(9));
    assert_eq!(fs::read(journal).unwrap(), before);
    assert!(guard.wait_with_output().unwrap().status.success());
    released(&c);
}
#[test]
fn restart_failure_and_timeout_release_both_locks() {
    for (fault, code) in [
        ("restart-launch-failed", "start_failed"),
        ("restart-start-timeout", "start_timeout"),
    ] {
        let c = Case::new();
        let o = restart_fault(&c, fault).wait_with_output().unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&o.stdout).unwrap()["code"],
            code
        );
        released(&c);
    }
}
#[test]
fn restart_crash_releases_mutex_for_guard_rollback() {
    let c = Case::new();
    let mut r = restart_fault(&c, "restart-pause");
    wait(|| c.dir().join("restart-held").exists());
    assert_eq!(control(&c, "daemon restart", 9)["code"], "restart_busy");
    r.kill().unwrap();
    r.wait().unwrap();
    assert!(
        c.cmd("profiles apply gaming --temporary 3")
            .status()
            .unwrap()
            .success()
    );
    released(&c);
}
#[test]
fn restart_drains_admitted_apply_while_holding_mutex() {
    let mut c = Case::new();
    c.start();
    let mut w = c.discovery();
    w.online();
    status_ready(&c);
    let r = restart_fault(&c, "restart-pause");
    wait(|| c.dir().join("restart-held").exists());
    w.publish(
        &format!("{BASE}command"),
        r#"{"action":"apply","profile":"gaming","request_id":"running"}"#,
        false,
    );
    assert_eq!(w.expect("state")["transitioning"], true);
    w.publish(
        &format!("{BASE}command"),
        r#"{"action":"apply","profile":"gaming","request_id":"queued"}"#,
        false,
    );
    fs::write(c.dir().join("restart-go"), []).unwrap();
    wait(|| c.dir().join("sim-stop").exists());
    c.interrupt();
    let mut results = Vec::new();
    loop {
        let (topic, v) = w.next_message();
        if topic == "result" {
            results.push((v["request_id"].clone(), v["error"]["code"].clone()));
        }
        if topic == "availability" {
            assert_eq!(v, "offline");
            break;
        }
    }
    assert!(results.contains(&(json!("running"), json!("busy"))));
    assert!(results.contains(&(json!("queued"), json!("cancelled"))));
    assert!(matches!(w.recv(), Packet::Disconnect));
    c.finish();
    let o = r.wait_with_output().unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&o.stdout).unwrap()["code"],
        "start_failed"
    );
    released(&c);
}

#[test]
fn restart_stop_timeout_releases_mutex_and_leaves_agent_running() {
    let mut c = Case::new();
    c.start();
    let mut w = c.discovery();
    w.online();
    status_ready(&c);
    let start = Instant::now();
    let o = restart_fault(&c, "restart-stop-timeout")
        .wait_with_output()
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&o.stdout).unwrap()["code"],
        "stop_timeout"
    );
    assert!(start.elapsed() < Duration::from_secs(3));
    released(&c);
    assert_eq!(control(&c, "daemon status", 0)["running"], true);
    c.stop(w);
}

#[test]
fn restart_starts_stopped_agent_and_honours_registered_path() {
    let mut c = Case::new();
    let saved = c.root.join("alternate file.toml");
    fs::rename(c.root.join("Display2MQTT/config.toml"), &saved).unwrap();
    fs::write(c.dir().join("test-password-gaming-pc"), SECRET).unwrap();
    assert!(
        c.cmd("startup enable")
            .arg("--config")
            .arg(&saved)
            .status()
            .unwrap()
            .success()
    );
    let r = restart_fault(&c, "restart-managed");
    c.launch(&r, &saved, "");
    let o = r.wait_with_output().unwrap();
    assert!(o.status.success(), "{o:?}");
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    let mut w = c.discovery();
    w.online();
    c.stop(w);
    assert_eq!(v["restarted"], false);
    assert_eq!(v["config_path"], json!(saved));
}
#[test]
fn daemon_status_rejects_malformed_and_redirected_current_file() {
    let c = Case::new();
    let lock = fs::File::create(c.dir().join("daemon.lock")).unwrap();
    lock.lock().unwrap();
    let path = c.dir().join("daemon-status.json");
    let invalid = json!({"schema_version":1,"started":true,"config_path":"/example","connected":true,"last_error":"syntheticsecret"});
    for data in [SECRET.to_owned(), " ".repeat(262145), invalid.to_string()] {
        fs::write(&path, data).unwrap();
        assert_eq!(
            control(&c, "daemon status", 1)["code"],
            "status_unavailable"
        );
    }
    fs::remove_file(&path).unwrap();
    symlink(c.root.join("Display2MQTT/config.toml"), path).unwrap();
    assert_eq!(
        control(&c, "daemon status", 1)["code"],
        "status_unavailable"
    );
}

#[test]
fn daemon_control_answers_match_fixtures() {
    let c = Case::new();
    let fixtures: Value =
        serde_json::from_str(include_str!("fixtures/daemon-control.json")).unwrap();
    assert_eq!(control(&c, "daemon status", 0), fixtures["stopped"]);
    assert_eq!(control(&c, "startup status", 0), fixtures["unregistered"]);
    for (name, v) in fixtures.as_object().unwrap() {
        assert_eq!(v["schema_version"], 1, "{name}");
        if name != "progress" {
            assert!(v["exit_code"].is_number());
        }
        if let Some(code) = v["code"].as_str() {
            assert_eq!(code, name);
            assert!(v["error"].is_string());
        }
    }
}

#[test]
fn restart_waits_for_recovery_over_malformed_old_status() {
    for outcome in ["ready", "exit", "other"] {
        let mut c = Case::new();
        pending_test(&c);
        let remote = c.dir().join("session-unavailable");
        fs::write(&remote, []).unwrap();
        fs::write(c.dir().join("daemon-status.json"), "broken").unwrap();
        assert_eq!(control(&c, "daemon status", 0)["running"], false);
        let mut r = restart_fault(&c, "restart-managed");
        if outcome == "other" {
            wait(|| c.dir().join("sim-launch").exists());
            c.start(); // A foreground daemon wins the lease without the launch ID.
        } else {
            c.launch(&r, &c.root.join("Display2MQTT/config.toml"), "");
        }
        wait(|| c.log().contains("session"));
        thread::sleep(Duration::from_millis(100));
        assert!(r.try_wait().unwrap().is_none(), "answered during recovery");
        if outcome == "exit" {
            c.interrupt();
            c.finish();
        } else {
            fs::remove_file(remote).unwrap();
        }
        let o = r.wait_with_output().unwrap();
        let reply: Value = serde_json::from_slice(&o.stdout).unwrap();
        if outcome == "ready" {
            assert!(o.status.success(), "{o:?}");
            assert_eq!(reply["restarted"], false);
        } else {
            assert_eq!(reply["code"], "start_failed");
        }
        if outcome != "exit" {
            wait(|| control(&c, "daemon status", 0)["started"] == true);
            let mut w = c.discovery();
            w.online();
            c.stop(w);
        }
    }
}

#[test]
fn restart_times_out_on_unreadable_status_and_preserves_live_agent() {
    let mut c = Case::new();
    fs::create_dir(c.dir().join("daemon-status.json")).unwrap();
    let r = restart_fault(&c, "restart-late");
    c.launch(&r, &c.root.join("Display2MQTT/config.toml"), "");
    let o = r.wait_with_output().unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&o.stdout).unwrap()["code"],
        "start_timeout"
    );
    let mut w = c.discovery();
    w.online();
    assert_eq!(
        control(&c, "daemon restart", 1)["code"],
        "status_unavailable"
    );
    let explicit = c
        .cmd("daemon restart")
        .arg("--config")
        .arg(c.root.join("Display2MQTT/config.toml"))
        .output()
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&explicit.stdout).unwrap()["code"],
        "status_unavailable"
    );
    assert!(!c.dir().join("sim-stop").exists());
    c.stop(w);
}

#[test]
fn restart_readiness_timeout_can_be_followed_by_late_start() {
    let mut c = Case::new();
    let gate = fs::File::create(c.dir().join("startup-gate")).unwrap();
    gate.lock().unwrap();
    let r = restart_fault(&c, "restart-late");
    c.launch(&r, &c.root.join("Display2MQTT/config.toml"), "restart-late");
    let o = r.wait_with_output().unwrap();
    let answer: Value = serde_json::from_slice(&o.stdout).unwrap();
    let unlocked = fs::File::open(c.dir().join("fixture.lock"))
        .unwrap()
        .try_lock()
        .is_ok();
    drop(gate);
    let mut w = c.discovery();
    w.online();
    c.stop(w);
    assert_eq!(answer["code"], "start_timeout");
    assert!(
        answer["error"]
            .as_str()
            .unwrap()
            .contains("may still come up")
    );
    assert!(unlocked);
    released(&c);
}

#[test]
fn unwind_reaps_daemon_before_fixture_cleanup() {
    let mut c = Case::new();
    c.start();
    let lease = fs::File::open(c.dir().join("daemon.lock")).unwrap();
    assert!(matches!(
        lease.try_lock(),
        Err(fs::TryLockError::WouldBlock)
    ));
    let child = c.child.take().unwrap();
    assert!(
        std::panic::catch_unwind(move || {
            let _owned = child;
            panic!("simulated broker assertion");
        })
        .is_err()
    );
    lease.try_lock().unwrap();
}

#[test]
fn restart_uses_running_path_and_waits_for_offline_before_launch() {
    let mut c = Case::new();
    let path = c.root.join("running.toml");
    fs::rename(c.root.join("Display2MQTT/config.toml"), &path).unwrap();
    c.child = Some(c.cmd("daemon").arg("--config").arg(&path).spawn_owned());
    let mut w = c.discovery();
    w.online();
    status_ready(&c);
    let r = restart_fault(&c, "restart-managed");
    wait(|| c.dir().join("sim-stop").exists());
    assert!(!c.dir().join("sim-launch").exists());
    c.stop(w);
    c.launch(&r, &path, "");
    let o = r.wait_with_output().unwrap();
    assert!(o.status.success(), "{o:?}");
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["restarted"], true);
    assert_eq!(v["config_path"], json!(path));
    let mut w = c.discovery();
    w.online();
    c.stop(w);
}

#[test]
fn recovery_ignores_status_obstacles() {
    for obstacle in ["held", "invalid", "snapshot"] {
        let mut c = Case::new();
        pending_test(&c);
        let gate = c.dir().join("daemon-status.lock");
        let _held = match obstacle {
            "held" => {
                let f = fs::File::create(gate).unwrap();
                f.lock().unwrap();
                Some(f)
            }
            "invalid" => {
                fs::create_dir(gate).unwrap();
                None
            }
            _ => {
                symlink(
                    c.dir().join("journal.json"),
                    c.dir().join("daemon-status.json"),
                )
                .unwrap();
                None
            }
        };
        c.start();
        let mut w = c.discovery();
        assert_eq!(w.online()["active_display_count"], 2);
        let j: Value =
            serde_json::from_slice(&fs::read(c.dir().join("journal.json")).unwrap()).unwrap();
        assert_eq!(j["data"]["state"], "rolled_back");
        c.stop(w);
    }
}

#[test]
fn old_snapshot_is_ignored_during_recovery() {
    let mut c = Case::new();
    pending_test(&c);
    fs::write(c.dir().join("session-unavailable"), []).unwrap();
    c.start();
    wait(|| c.log().contains("session"));
    let old = json!({"schema_version":1,"started":true,"connected":true,"config_path":"/old","profile":"Desk","last_error":null,"launch":null,"publication":1});
    fs::write(c.dir().join("daemon-status.json"), old.to_string()).unwrap();
    let v = control(&c, "daemon status", 0);
    assert_eq!(v["connected"], false);
    assert_eq!(v.get("started"), Some(&Value::Null));
    c.interrupt();
    c.finish();
}

#[test]
fn status_retries_after_failed_disconnect_write() {
    let mut c = Case::new();
    c.start();
    let mut w = c.discovery();
    w.online();
    wait(|| control(&c, "daemon status", 0)["connected"] == true);
    fs::set_permissions(c.dir(), fs::Permissions::from_mode(0o500)).unwrap();
    let disconnected = Instant::now();
    drop(w);
    let failures = || c.log().matches("daemon status write failed").count();
    wait(|| failures() > 0);
    assert_eq!(control(&c, "daemon status", 0)["connected"], false);
    // Observe at least the original interval, but let a delayed writer
    // catch up. Bound retries by the actual elapsed backoff intervals.
    let observed = Instant::now();
    wait(|| observed.elapsed() >= Duration::from_millis(450) && failures() >= 2);
    let count = failures();
    let elapsed = disconnected.elapsed();
    let mut earliest = Duration::ZERO;
    let mut delay = Duration::from_millis(100);
    for _ in 1..count {
        earliest += delay;
        delay = (delay * 2).min(Duration::from_secs(5));
    }
    assert!(
        count >= 2 && elapsed >= earliest,
        "{count} failures in {elapsed:?}"
    );
    fs::set_permissions(c.dir(), fs::Permissions::from_mode(0o700)).unwrap();
    wait(|| control(&c, "daemon status", 0)["last_error"].is_string());
    let v = control(&c, "daemon status", 0);
    assert_eq!(v["started"], true);
    assert_eq!(v["connected"], false);
    c.interrupt();
    c.finish();
}

#[test]
fn invalid_registration_is_rejected_by_both_commands() {
    let c = Case::new();
    fs::write(
        c.dir().join("test-run"),
        r#""relative.exe" --config "/missing""#,
    )
    .unwrap();
    assert_eq!(control(&c, "startup status", 0)["config_path"], Value::Null);
    assert_eq!(
        control(&c, "daemon restart", 1)["code"],
        "startup_unavailable"
    );
}

#[test]
fn status_requires_complete_consistent_fields() {
    let mut c = Case::new();
    c.start();
    let mut w = c.discovery();
    w.online();
    wait(|| control(&c, "daemon status", 0)["connected"] == true);
    let path = c.dir().join("daemon-status.json");
    let good: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for field in [
        "profile",
        "last_error",
        "launch",
        "started",
        "config_path",
        "connected",
        "schema_version",
        "publication",
    ] {
        let mut bad = good.clone();
        bad.as_object_mut().unwrap().remove(field);
        fs::write(&path, bad.to_string()).unwrap();
        assert_eq!(
            control(&c, "daemon status", 1)["code"],
            "status_unavailable"
        );
    }
    for (field, value) in [
        ("started", json!(false)),
        ("launch", json!(-1)),
        ("last_error", json!("login_refused")),
    ] {
        let mut bad = good.clone();
        bad[field] = value;
        fs::write(&path, bad.to_string()).unwrap();
        assert_eq!(
            control(&c, "daemon status", 1)["code"],
            "status_unavailable"
        );
    }
    fs::write(path, good.to_string()).unwrap();
    assert_eq!(control(&c, "daemon status", 0)["started"], true);
    c.stop(w);
}

#[test]
fn handwritten_profile_reactivates_without_mqtt_scaling_warning() {
    let mut c = Case::new();
    control(&c, "profiles apply kvm", 0);
    c.start();
    let mut w = c.discovery();
    assert_eq!(w.online()["active_display_count"], 1);
    let answer = w.request("apply", "handwritten");
    assert_eq!(answer["success"], true);
    assert_eq!(answer["changed"], true);
    assert!(answer.get("warning").is_none());
    assert!(!c.log().to_lowercase().contains("scaling"));
    c.stop(w);
}

#[test]
fn custom_scaling_warning_stays_in_the_log() {
    let mut c = Case::new();
    let path = c.root.join("Display2MQTT/config.toml");
    let config = fs::read_to_string(&path).unwrap().replace(
        "refresh = \"144\"",
        r#"refresh = "144"
timing = { resolution = "3440x1440", refresh = "144", value = "v2:custom:fixture" }"#,
    );
    fs::write(path, config).unwrap();
    c.start();
    let mut w = c.discovery();
    w.online();
    let answer = w.request("apply", "custom");
    assert_eq!(answer["success"], true);
    assert!(answer.get("warning").is_none());
    assert!(c.log().contains("graphics driver"));
    c.stop(w);
}

impl Case {
    fn owner(&self) -> fs::File {
        let f = fs::File::create(self.root.join("owner-1")).unwrap();
        f.try_lock().unwrap();
        f
    }
    fn hold(&self) -> Command {
        let mut cmd = self.cmd("maintenance hold --owner-pid 1");
        cmd.arg("--session");
        cmd.arg(&self.root);
        cmd
    }
    fn ready(&self, helper: &mut Child) -> Value {
        let path = self.root.join("ready.json");
        wait(|| {
            assert_eq!(helper.try_wait().unwrap(), None, "hold exited before ready");
            path.exists()
        });
        let v: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(v["schema_version"], 1);
        assert_eq!(v["exit_code"], 0);
        assert_eq!(v["ready"], true);
        v
    }
    fn release(&self, mut helper: OwnedChild) {
        fs::write(self.root.join("release"), []).unwrap();
        wait(|| helper.try_wait().unwrap().is_some());
        assert!(helper.wait().unwrap().success());
    }
}

#[test]
fn maintenance_owner_exit_releases_and_blocks_new_work() {
    let c = Case::new();
    let owner = c.owner();
    let mut helper = c.hold().spawn_owned();
    let v = c.ready(&mut helper);
    assert_eq!(v["running"], false);
    assert_eq!(v["recovery_pending"], false);
    for args in [
        "daemon --background",
        "daemon",
        "daemon restart",
        "profiles apply gaming",
        "restore",
        "restore --extend",
    ] {
        control(&c, args, 9);
    }
    let invalid = c.root.join("unavailable");
    fs::write(&invalid, []).unwrap();
    let status = c
        .cmd("restore --extend")
        .env("LOCALAPPDATA", invalid)
        .env("DISPLAY2MQTT_SIM_DESKTOP", c.dir())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(9));
    assert!(c.log().contains("maintenance"));
    assert!(!c.dir().join("journal.json").exists());
    drop(owner);
    wait(|| helper.try_wait().unwrap().is_some());
    released(&c);
}

#[test]
fn maintenance_stops_running_path_and_leaves_damaged_journal() {
    let mut c = Case::new();
    let _owner = c.owner();
    let path = c.root.join("running.toml");
    fs::copy(c.root.join("Display2MQTT/config.toml"), &path).unwrap();
    c.child = Some(c.cmd("daemon").arg("--config").arg(&path).spawn_owned());
    let mut w = c.discovery();
    w.online();
    let journal = c.dir().join("journal.json");
    fs::write(&journal, b"broken").unwrap();
    let mut h = c.hold().spawn_owned();
    wait(|| c.dir().join("sim-stop").exists());
    assert!(!c.root.join("ready.json").exists());
    c.stop(w);
    let v = c.ready(&mut h);
    assert_eq!(v["running"], true);
    assert_eq!(v["config_path"], json!(path));
    assert_eq!(v["recovery_pending"], true);
    c.release(h);
    assert_eq!(fs::read(journal).unwrap(), b"broken");
    assert_eq!(c.hold().status().unwrap().code(), Some(1));
}

#[test]
fn maintenance_kill_releases_each_reservation() {
    for step in ["reserved", "idle", "sealed", "stopped", "ready"] {
        let mut c = Case::new();
        let _owner = c.owner();
        let mut h = c.hold().env("DISPLAY2MQTT_SIM_FAULT", step).spawn_owned();
        wait(|| {
            assert_eq!(h.try_wait().unwrap(), None);
            c.root.join(step).exists()
        });
        let other = c.root.join("second");
        fs::create_dir(&other).unwrap();
        fs::hard_link(c.root.join("owner-1"), other.join("owner-1")).unwrap();
        assert_eq!(
            c.cmd("maintenance hold --owner-pid 1")
                .arg("--session")
                .arg(other)
                .status()
                .unwrap()
                .code(),
            Some(9)
        );
        h.kill().unwrap();
        h.wait().unwrap();
        c.start();
        let mut w = c.discovery();
        w.online();
        c.stop(w);
        released(&c);
    }
}

#[test]
fn maintenance_waits_for_both_guards() {
    let c = Case::new();
    let _owner = c.owner();
    let mut guard = c
        .cmd("profiles apply gaming --confirm 10")
        .stdin(Stdio::piped())
        .spawn_owned();
    let mut prompt = String::new();
    BufReader::new(guard.stderr.take().unwrap())
        .read_line(&mut prompt)
        .unwrap();
    assert!(prompt.contains("keep"));
    let journal = c.dir().join("journal.json");
    let before = fs::read(&journal).unwrap();
    let o = c
        .hold()
        .env("DISPLAY2MQTT_SIM_FAULT", "hold-short")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(9));
    assert_eq!(fs::read(journal).unwrap(), before);
    assert!(guard.wait_with_output().unwrap().status.success());
    let mut h = c.hold().spawn_owned();
    c.ready(&mut h);
    c.release(h);
}

#[test]
fn maintenance_preserves_pending_until_next_start() {
    let mut c = Case::new();
    let _owner = c.owner();
    pending_test(&c);
    let path = c.dir().join("journal.json");
    let before = fs::read(&path).unwrap();
    let mut h = c.hold().spawn_owned();
    assert_eq!(c.ready(&mut h)["recovery_pending"], true);
    c.release(h);
    assert_eq!(fs::read(&path).unwrap(), before);
    c.start();
    let mut w = c.discovery();
    w.online();
    let j: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(j["data"]["state"], "rolled_back");
    c.stop(w);
}

#[test]
fn maintenance_refuses_old_daemon_and_survives_kill_during_stop() {
    let mut c = Case::new();
    let _owner = c.owner();
    c.start();
    let mut w = c.discovery();
    w.online();
    wait(|| control(&c, "daemon status", 0)["connected"] == true);
    let path = c.dir().join("daemon-status.json");
    let good = fs::read(&path).unwrap();
    let mut old: Value = serde_json::from_slice(&good).unwrap();
    old.as_object_mut().unwrap().remove("maintenance");
    fs::write(&path, old.to_string()).unwrap();
    let o = c.hold().output().unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&o.stdout).unwrap()["code"],
        "incompatible_version"
    );
    assert!(!c.dir().join("sim-stop").exists());
    fs::write(&path, good).unwrap();
    let mut h = c.hold().spawn_owned();
    wait(|| c.dir().join("sim-stop").exists());
    h.kill().unwrap();
    h.wait().unwrap();
    c.stop(w);
    c.start();
    let mut w = c.discovery();
    w.online();
    c.stop(w);
}

#[test]
fn removal_password_targets_only_explicit_id_during_hold() {
    let c = Case::new();
    let _owner = c.owner();
    let mut h = c.hold().spawn_owned();
    c.ready(&mut h);
    fs::remove_file(c.root.join("Display2MQTT/config.toml")).unwrap();
    let previous = c.dir().join("test-password-old");
    let other = c.dir().join("test-password-gaming-pc");
    fs::write(&previous, SECRET).unwrap();
    fs::write(&other, SECRET).unwrap();
    control(&c, "config clear-password --device-id ../old", 3);
    for _ in 0..2 {
        assert_eq!(
            control(&c, "config clear-password --device-id old", 0)["device_id"],
            "old"
        );
    }
    assert!(other.exists() && !previous.exists());
    c.release(h);
}

#[test]
fn removal_refuses_live_daemon_and_moved_topic() {
    let mut c = Case::new();
    c.start();
    let mut w = c.discovery();
    w.online();
    assert_eq!(
        control(&c, "config remove-discovery", 9)["code"],
        "daemon_running"
    );
    c.stop(w);
    let path = c.dir().join("entities.json");
    for data in [
        r#"{"schema_version":1,"topic":"old/config","components":{}}"#,
        "bad",
    ] {
        fs::write(&path, data).unwrap();
        let v = control(&c, "config remove-discovery", 1);
        assert!(v["error"].as_str().unwrap().contains("device stays"));
        assert_eq!(
            v["topic"],
            "homeassistant/device/display2mqtt_gaming-pc/config"
        );
        assert!(c.l.accept().is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), data);
    }
}

#[test]
fn removal_needs_matching_puback_inside_hold() {
    use std::io::Write;
    let c = Case::new();
    let _owner = c.owner();
    let mut h = c.hold().spawn_owned();
    c.ready(&mut h);
    let record = c.record_for(CURRENT);
    fs::write(c.dir().join("entities.json"), record.to_string()).unwrap();
    let preview = control(&c, "config remove-discovery --dry-run", 0);
    for mode in ["wrong", "drop", "ok"] {
        let mut cmd = c.cmd("config remove-discovery");
        if mode == "ok" {
            cmd.arg("--revision")
                .arg(preview["revision"].as_str().unwrap());
        }
        let mut p = cmd.spawn_owned();
        let mut w = Wire::new(accept(&c.l));
        let Packet::Connect(id, None) = w.recv() else {
            panic!()
        };
        assert_ne!(id, "display2mqtt-gaming-pc");
        w.io.write_all(&[0x20, 2, 0, 0]).unwrap();
        let Packet::Publish(msg) = w.recv() else {
            panic!()
        };
        assert!(msg.retain && msg.payload.is_empty() && msg.pkid != 0);
        assert_eq!(
            msg.topic,
            "homeassistant/device/display2mqtt_gaming-pc/config"
        );
        assert!(p.try_wait().unwrap().is_none());
        match mode {
            "ok" => w.ack(msg.pkid),
            "wrong" => w.io.write_all(&[0x40, 2, 0, 99]).unwrap(),
            _ => drop(w),
        }
        let o = p.wait_with_output().unwrap();
        assert_eq!(o.status.success(), mode == "ok");
        assert!(!format!("{o:?}").contains(SECRET));
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        assert_eq!(v["topic"], msg.topic);
        assert_eq!(v["acknowledged"], mode == "ok");
        assert!(v.get("removed").is_none());
        assert_eq!(v["host"], "127.0.0.1");
        assert_eq!(v["port"], c.l.local_addr().unwrap().port());
    }
    c.release(h);
}

impl Case {
    fn remove_data(&self) -> Value {
        fs::write(self.root.join("remove-data"), []).unwrap();
        let reply = self.root.join("removed.json");
        wait(|| reply.exists());
        let v: Value = serde_json::from_slice(&fs::read(reply).unwrap()).unwrap();
        assert_eq!(v["schema_version"], 1);
        v
    }
}
#[test]
fn remove_data_only_owned_files() {
    let c = Case::new();
    let _owner = c.owner();
    let cfg = c.root.join("Display2MQTT");
    let known = [
        "config.toml",
        "config.toml.bak",
        "config.toml.bak.1",
        "config.toml.bak.132",
    ];
    let kept = [
        "config.toml.bak.0",
        "config.toml.bak.01",
        "config.toml.bak.2x",
        "other.toml",
        "config.toml.display2mqtt.tmp",
        "ca.pem",
    ];
    for name in known.into_iter().chain(kept) {
        fs::write(cfg.join(name), "keep").unwrap();
    }
    let locks = ["ui.lock", "ui.show.lock", "daemon.lock", "daemon.log.lock"];
    for name in locks {
        fs::write(c.dir().join(name), []).unwrap();
    }
    let state = [
        "ui.json",
        "ui.show",
        "daemon.log",
        "daemon.log.1",
        "watchdog.log",
        "entities.json",
        "known-good.json",
        "daemon-status.json",
    ];
    for name in state {
        fs::write(c.dir().join(name), "test").unwrap();
    }
    fs::write(c.dir().join("journal.json.corrupt"), "keep").unwrap();
    let mut h = c.hold().spawn_owned();
    c.ready(&mut h);
    let v = c.remove_data();
    assert_eq!(v["exit_code"], 0);
    for name in known {
        assert!(!cfg.join(name).exists())
    }
    for name in kept {
        assert!(cfg.join(name).exists())
    }
    for name in state {
        assert!(!c.dir().join(name).exists())
    }
    for name in locks {
        assert!(c.dir().join(name).exists());
    }
    assert!(c.dir().join("journal.json.corrupt").exists());
    control(&c, "restore --extend", 9);
    c.release(h);
}

#[test]
fn remove_data_refuses_pending_and_damage_before_deletion() {
    for phase in [
        "pending",
        "applying",
        "recovering",
        "extending",
        "committing",
        "unpublished",
        "damaged",
    ] {
        let c = Case::new();
        let _owner = c.owner();
        pending_test(&c);
        let path = c.dir().join("journal.json");
        let mut j: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        match phase {
            "pending" => (),
            "damaged" => j = json!(null),
            "applying" => {
                j["data"]["kind"] = json!("apply");
                j["data"]["state"] = json!("applying");
            }
            "committing" => j["data"]["state"] = json!({"committing":{"persisted":true}}),
            "unpublished" => {
                j["data"]["state"] = json!("rolled_back");
                j["data"]["unpublished"] = j["data"]["target"].clone();
            }
            _ => j["data"]["state"] = json!(phase),
        }
        fs::write(&path, j.to_string()).unwrap();
        let mut h = c.hold().spawn_owned();
        assert_eq!(c.ready(&mut h)["recovery_pending"], true, "{phase}");
        assert_eq!(c.remove_data()["code"], "recovery_pending");
        c.release(h);
        assert!(c.root.join("Display2MQTT/config.toml").exists());
        assert_eq!(fs::read_to_string(path).unwrap(), j.to_string());
    }
}

#[test]
fn remove_data_refuses_redirected_files_and_parents() {
    for link in ["ui-12.quit", "ui.pid", "file", "parent", "directory"] {
        let c = Case::new();
        let _owner = c.owner();
        let cfg = c.root.join("Display2MQTT");
        let outside = c.root.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("config.toml"), "keep").unwrap();
        let mut cmd = c.hold();
        match link {
            "ui-12.quit" | "ui.pid" => {
                symlink(outside.join("config.toml"), c.dir().join(link)).unwrap()
            }
            "file" => symlink(outside.join("config.toml"), cfg.join("config.toml.bak.1")).unwrap(),
            "parent" => {
                let alternate = c.root.join("alternate");
                fs::create_dir(&alternate).unwrap();
                symlink(&outside, alternate.join("Display2MQTT")).unwrap();
                cmd.env("APPDATA", alternate);
            }
            _ => fs::create_dir(c.dir().join("daemon.log")).unwrap(),
        }
        let mut h = cmd.spawn_owned();
        c.ready(&mut h);
        assert_eq!(c.remove_data()["exit_code"], 1);
        c.release(h);
        assert_eq!(
            fs::read_to_string(outside.join("config.toml")).unwrap(),
            "keep"
        );
        assert!(cfg.join("config.toml").exists());
    }
}

#[test]
fn maintenance_state_write_failure_never_signals_stop() {
    let mut c = Case::new();
    let _owner = c.owner();
    c.start();
    let mut w = c.discovery();
    w.online();
    wait(|| control(&c, "daemon status", 0)["connected"] == true);
    fs::set_permissions(&c.root, fs::Permissions::from_mode(0o500)).unwrap();
    let o = c
        .hold()
        .env("DISPLAY2MQTT_SIM_FAULT", "hold-short")
        .output();
    fs::set_permissions(&c.root, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!c.dir().join("sim-stop").exists());
    assert_eq!(
        serde_json::from_slice::<Value>(&o.unwrap().stdout).unwrap()["code"],
        "invalid_session"
    );
    assert!(!c.root.join("ready.json").exists());
    c.stop(w);
}

fn failed_hold(reason: &str) {
    let mut c = Case::new();
    let owner = c.owner();
    let path = c.root.join("custom.toml");
    fs::copy(c.root.join("Display2MQTT/config.toml"), &path).unwrap();
    c.child = Some(c.cmd("daemon").arg("--config").arg(&path).spawn_owned());
    let mut w = c.discovery();
    w.online();
    wait(|| control(&c, "daemon status", 0)["connected"] == true);
    fs::write(c.dir().join("journal.json"), "damaged").unwrap();
    let mut cmd = c.hold();
    if reason == "timeout" {
        cmd.env("DISPLAY2MQTT_SIM_FAULT", "hold-short");
    }
    let mut h = cmd.spawn_owned();
    wait(|| c.dir().join("sim-stop").exists());
    let state = c.root.join("state.json");
    let before = fs::read(&state).expect("restart state before stop");
    let v: Value = serde_json::from_slice(&before).unwrap();
    assert_eq!(v["config_path"], json!(path));
    assert_eq!(v["running"], true);
    assert_eq!(v["recovery_pending"], true);
    assert_eq!(v["ready"], false);
    let ready = c.root.join("ready.json");
    assert!(!ready.exists());
    let expected = match reason {
        "owner" => {
            drop(owner);
            Some("owner_unavailable")
        }
        "kill" => {
            h.kill().unwrap();
            None
        }
        "ready" => {
            fs::create_dir(&ready).unwrap();
            Some("invalid_session")
        }
        _ => Some("stop_timeout"),
    };
    if reason == "ready" {
        c.stop(w)
    } else {
        wait(|| h.try_wait().unwrap().is_some());
        c.stop(w)
    }
    let o = h.wait_with_output().unwrap();
    assert!(!o.status.success());
    if let Some(code) = expected {
        assert_eq!(
            serde_json::from_slice::<Value>(&o.stdout).unwrap()["code"],
            code
        )
    }
    assert_eq!(fs::read(state).unwrap(), before);
    assert!(!ready.is_file());
}
#[test]
fn maintenance_state_survives_timeout() {
    failed_hold("timeout")
}
#[test]
fn maintenance_state_survives_owner_loss() {
    failed_hold("owner")
}
#[test]
fn maintenance_state_survives_helper_kill() {
    failed_hold("kill")
}
#[test]
fn maintenance_state_survives_unwritable_ready() {
    failed_hold("ready")
}

#[test]
fn removal_missing_publication_never_connects() {
    let c = Case::new();
    let mut p = c.cmd("config remove-discovery").spawn_owned();
    wait(|| {
        assert!(c.l.accept().is_err(), "unexpected MQTT connection");
        p.try_wait().unwrap().is_some()
    });
    let o = p.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(1));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["code"], "discovery_unknown");
    assert_eq!(v["acknowledged"], false);
    assert!(v["error"].as_str().unwrap().contains("Delete"));
    assert_eq!(v["host"], "127.0.0.1");
    assert_eq!(v["port"], c.l.local_addr().unwrap().port());
    assert_eq!(
        v["topic"],
        "homeassistant/device/display2mqtt_gaming-pc/config"
    );
}
#[test]
fn removal_preview_only_discloses_destination_and_revision() {
    let c = Case::new();
    let path = c.root.join("Display2MQTT/config.toml");
    let config = fs::read_to_string(&path)
        .unwrap()
        .replace("username = \"gaming-pc\"", "username = \"private-name\"");
    assert!(config.contains("private-name"));
    fs::write(path, config).unwrap();
    let v = control(&c, "config remove-discovery --dry-run", 0);
    let revision = control(&c, "config read", 0)["revision"].clone();
    assert!(revision.is_string());
    assert_eq!(
        v,
        json!({"schema_version":1,"exit_code":0,"host":"127.0.0.1","port":c.l.local_addr().unwrap().port(),
        "topic":"homeassistant/device/display2mqtt_gaming-pc/config","revision":revision})
    );
    assert!(c.l.accept().is_err());
    assert!(!c.dir().join("daemon.lock").exists());
}

#[test]
fn maintenance_documented_tray_order() {
    let docs = include_str!("../../../docs/cli.md")
        .split_once("## Installer maintenance")
        .unwrap()
        .1;
    let (_, after_first) = docs.split_once("display2mqtt-ui.exe --quit").unwrap();
    let (_, after_hold) = after_first.split_once("maintenance hold").unwrap();
    let (_, after_ready) = after_hold.split_once("ready.json").unwrap();
    assert!(after_ready.contains("display2mqtt-ui.exe --quit"));
}

#[test]
fn removal_rejects_changed_broker_before_connecting() {
    let c = Case::new();
    let alternate = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    alternate.set_nonblocking(true).unwrap();
    let path = c.root.join("Display2MQTT/config.toml");
    let original = fs::read_to_string(&path).unwrap();
    let record = json!({"schema_version":1,"topic":"homeassistant/device/display2mqtt_gaming-pc/config","components":{}});
    fs::write(c.dir().join("entities.json"), record.to_string()).unwrap();
    let settings = control(&c, "config read", 0);
    let revision = settings["revision"].as_str().unwrap();
    let moved = original.replace(
        &c.l.local_addr().unwrap().port().to_string(),
        &alternate.local_addr().unwrap().port().to_string(),
    );
    assert_ne!(original, moved);
    for text in [
        Some(moved),
        Some(format!("{original}\n# edited")),
        Some("invalid =".into()),
        None,
    ] {
        match text {
            Some(contents) => fs::write(&path, contents).unwrap(),
            None => fs::remove_file(&path).unwrap(),
        }
        let mut child = c
            .cmd("config remove-discovery")
            .arg("--revision")
            .arg(revision)
            .spawn_owned();
        wait(|| {
            assert!(
                alternate.accept().is_err() && c.l.accept().is_err(),
                "unexpected connection with stale revision"
            );
            child.try_wait().unwrap().is_some()
        });
        let o = child.wait_with_output().unwrap();
        assert_eq!(o.status.code(), Some(3));
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        assert_eq!(v["code"], "config_changed");
        assert!(!c.dir().join("daemon.lock").exists());
    }
}

#[test]
fn remove_data_matches_exact_ui_names() {
    let c = Case::new();
    let _owner = c.owner();
    let owned = [
        "ui.pid",
        "ui-0.pid",
        "ui-003.quit",
        "ui-54.busy",
        "ui-99999999999999999999999.tmp",
    ];
    let kept = [
        "ui-.tmp",
        "ui-1x.pid",
        "ui-+2.busy",
        "ui-٣.quit",
        "ui-42.tmp.old",
        "ui-12.lock",
        "UI-77.pid",
        "ui-8.PID",
        "ui--2.quit",
        "ui.pid.old",
        "ui-7.pid.tmp",
        "xui-19.tmp",
    ];
    for name in owned.into_iter().chain(kept) {
        fs::write(c.dir().join(name), "test").unwrap();
    }
    let mut h = c.hold().spawn_owned();
    c.ready(&mut h);
    assert_eq!(c.remove_data()["exit_code"], 0);
    for name in owned {
        assert!(!c.dir().join(name).exists(), "{name}");
    }
    for name in kept {
        assert!(c.dir().join(name).exists(), "{name}");
    }
    c.release(h);
}

const CURRENT: &str = "homeassistant/device/display2mqtt_gaming-pc/config";
const OLD: &str = "previous/device/display2mqtt_gaming-pc/config";
impl Case {
    fn entities(&self) -> PathBuf {
        self.dir().join("entities.json")
    }
    fn record_for(&self, topic: &str) -> Value {
        json!({"schema_version":1,"topic":topic,"components":{},
            "host":"127.0.0.1","port":self.l.local_addr().unwrap().port(),"pending":[]})
    }
    fn cache(&self) -> Value {
        serde_json::from_slice(&fs::read(self.entities()).unwrap()).unwrap()
    }
}
impl Wire {
    fn cleanup(&mut self, topic: &str) -> u16 {
        let Packet::Publish(p) = self.recv() else {
            panic!()
        };
        assert_eq!(p.topic, topic);
        assert!(p.retain && p.payload.is_empty());
        p.pkid
    }
}

#[test]
fn discovery_move_after_online_retries_only_on_restart() {
    let mut c = Case::new();
    fs::write(c.entities(), c.record_for(OLD).to_string()).unwrap();
    c.start();
    let mut w = c.connect();
    let Packet::Publish(discovery) = w.recv() else {
        panic!()
    };
    assert_eq!(discovery.topic, CURRENT);
    assert_eq!(c.cache()["topic"], OLD);
    w.ack(discovery.pkid);
    w.online();
    assert_eq!(c.cache()["pending"], json!([OLD]));
    w.cleanup(OLD);
    drop(w);
    let mut w = c.discovery();
    w.online();
    assert_eq!(w.request("status", "alive")["success"], true);
    c.stop(w);
    assert_eq!(c.cache()["pending"], json!([OLD]));
    c.start();
    let mut w = c.discovery();
    w.online();
    let id = w.cleanup(OLD);
    w.publish(
        &format!("{BASE}command"),
        r#"{"action":"status","request_id":"during"}"#,
        false,
    );
    assert!(matches!(w.recv(), Packet::PubAck(_)));
    assert_eq!(c.cache()["pending"], json!([OLD]));
    w.ack(id);
    assert_eq!(w.expect("result")["request_id"], "during");
    assert_eq!(c.cache()["pending"], json!([]));
    c.stop(w);
    c.start();
    let mut w = c.discovery();
    w.online();
    assert_eq!(w.request("status", "clean")["success"], true);
    c.stop(w);
}

#[test]
fn discovery_move_disabled_survives_crash() {
    let mut c = Case::new();
    let path = c.root.join("Display2MQTT/config.toml");
    fs::write(
        &path,
        fs::read_to_string(&path)
            .unwrap()
            .replace("enabled = true", "enabled = false"),
    )
    .unwrap();
    fs::write(c.entities(), c.record_for(CURRENT).to_string()).unwrap();
    for attempt in 0..3 {
        c.start();
        let mut w = Wire::new(accept(&c.l));
        w.connect(0);
        let Packet::Subscribe(id, topics) = w.recv() else {
            panic!()
        };
        assert_eq!(topics.len(), 2);
        w.suback(id, 2);
        let (_, diagnostics) = w.online_messages();
        assert_eq!(diagnostics["profiles"], json!(["gaming"]));
        assert_eq!(diagnostics["allow_restore"], true);
        assert_eq!(diagnostics["discovery"], false);
        if attempt == 0 {
            w.cleanup(CURRENT);
            let mut child = c.child.take().unwrap();
            child.kill().unwrap();
            child.wait().unwrap();
            assert!(c.entities().exists());
            continue;
        }
        if attempt == 1 {
            assert_eq!(w.expect(CURRENT), "");
            wait(|| !c.entities().exists());
        }
        assert_eq!(w.request("status", "ok")["success"], true);
        c.stop(w);
    }
}

#[test]
fn discovery_move_caps_deduplicates_and_protects_active_topics() {
    let mut c = Case::new();
    let old_id = "homeassistant/device/display2mqtt_other/config";
    let mut record = c.record_for(old_id);
    let mut pending: Vec<_> = (0..8)
        .map(|i| format!("ha/device/display2mqtt_{i}/config"))
        .collect();
    record["pending"] = json!(pending);
    fs::write(c.entities(), record.to_string()).unwrap();
    c.start();
    let mut w = c.discovery();
    w.online();
    pending.remove(0);
    pending.push(old_id.into());
    assert_eq!(c.cache()["pending"], json!(pending));
    assert!(c.log().contains("Dropped the oldest discovery topic"));
    for topic in pending {
        assert_eq!(w.expect(&topic), "");
    }
    assert_eq!(w.request("status", "ok")["success"], true);
    c.stop(w);
    let path = c.root.join("Display2MQTT/config.toml");
    fs::write(
        &path,
        fs::read_to_string(&path)
            .unwrap()
            .replace("homeassistant/status", OLD),
    )
    .unwrap();
    record["pending"] = json!([CURRENT, OLD, old_id, old_id]);
    fs::write(c.entities(), record.to_string()).unwrap();
    c.start();
    let mut w = c.discovery();
    w.online();
    assert_eq!(w.expect(old_id), "");
    assert_eq!(w.request("status", "ok")["success"], true);
    c.stop(w);
}

#[test]
fn discovery_move_legacy_components_and_broker_guard() {
    let mut c = Case::new();
    let legacy: Value = serde_json::from_str(include_str!("fixtures/entities-v1.json")).unwrap();
    fs::write(c.entities(), legacy.to_string()).unwrap();
    c.start();
    let mut w = c.connect();
    assert_eq!(
        w.expect(CURRENT)["components"]["obsolete"],
        json!({"platform":"sensor"})
    );
    assert!(w.expect(CURRENT)["components"].get("obsolete").is_none());
    w.online();
    c.stop(w);
    let cache = c.cache();
    assert_eq!(cache["schema_version"], 1);
    assert_eq!(cache["topic"], CURRENT);
    assert!(cache["components"]["profile"] == "select");
    assert_eq!(cache["host"], "127.0.0.1");
    assert_eq!(cache["port"], c.l.local_addr().unwrap().port());
    for key in ["host", "port", "legacy", "topic"] {
        let mut v = c.record_for(OLD);
        match key {
            "host" => v["host"] = json!("another.example"),
            "port" => v["port"] = json!(1),
            "legacy" => {
                v = legacy.clone();
                v["topic"] = json!(OLD);
            }
            _ => v["topic"] = json!("unrelated/config"),
        }
        let before = c.log().len();
        fs::write(c.entities(), v.to_string()).unwrap();
        c.start();
        let mut w = c.discovery();
        w.online();
        assert_eq!(w.request("status", "ok")["success"], true);
        c.stop(w);
        assert!(c.log()[before..].contains("Devices & services"));
    }
}

#[test]
fn discovery_move_cli_requires_known_matching_broker() {
    let c = Case::new();
    for key in ["host", "port", "legacy"] {
        let mut record = c.record_for(CURRENT);
        match key {
            "host" => record["host"] = json!("another.example"),
            "port" => record["port"] = json!(1),
            _ => {
                record.as_object_mut().unwrap().remove("host");
                record.as_object_mut().unwrap().remove("port");
            }
        }
        fs::write(c.entities(), record.to_string()).unwrap();
        let mut child = c.cmd("config remove-discovery").spawn_owned();
        wait(|| {
            assert!(c.l.accept().is_err());
            child.try_wait().unwrap().is_some()
        });
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        let response: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(response["code"], "broker_changed");
        assert!(
            response["error"]
                .as_str()
                .unwrap()
                .contains("Devices & services")
        );
        assert_eq!(c.cache(), record);
    }
}

#[test]
fn discovery_move_intent_survives_failed_ack_write_and_another_move() {
    let mut c = Case::new();
    fs::write(c.entities(), c.record_for(OLD).to_string()).unwrap();
    c.start();
    let mut w = c.connect();
    let Packet::Publish(b) = w.recv() else {
        panic!()
    };
    assert_eq!(b.topic, CURRENT);
    fs::set_permissions(c.dir(), fs::Permissions::from_mode(0o500)).unwrap();
    w.ack(b.pkid);
    w.online();
    w.cleanup(OLD);
    let mut child = c.child.take().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    fs::set_permissions(c.dir(), fs::Permissions::from_mode(0o700)).unwrap();
    verify_cleanup_after_move_to_c(c);
}

#[test]
fn discovery_move_retries_failed_intent_before_reconnected_publish() {
    let mut c = Case::new();
    fs::write(c.entities(), c.record_for(OLD).to_string()).unwrap();
    c.start();
    let mut w = Wire::new(accept(&c.l));
    w.connect(0);
    let Packet::Subscribe(id, _) = w.recv() else {
        panic!()
    };
    fs::set_permissions(c.dir(), fs::Permissions::from_mode(0o500)).unwrap();
    w.suback(id, 3);
    w.expect(CURRENT);
    w.online();
    w.cleanup(OLD);
    assert_eq!(c.cache(), c.record_for(OLD));
    fs::set_permissions(c.dir(), fs::Permissions::from_mode(0o700)).unwrap();
    drop(w);

    let mut w = c.connect();
    let Packet::Publish(b) = w.recv() else {
        panic!()
    };
    assert_eq!(b.topic, CURRENT);
    // Crash before the broker acknowledges B on the writable connection.
    let mut child = c.child.take().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(c.log().matches("Devices & services").count(), 1);
    verify_cleanup_after_move_to_c(c);
}

fn verify_cleanup_after_move_to_c(mut c: Case) {
    assert_eq!(c.cache()["topic"], OLD);
    assert_eq!(c.cache()["intent"], CURRENT);
    let config = c.root.join("Display2MQTT/config.toml");
    fs::write(
        &config,
        fs::read_to_string(&config)
            .unwrap()
            .replace("homeassistant", "third"),
    )
    .unwrap();
    c.start();
    let mut w = c.connect();
    w.expect("third/device/display2mqtt_gaming-pc/config");
    w.online();
    assert_eq!(w.expect(OLD), "");
    assert_eq!(w.expect(CURRENT), "");
    assert_eq!(w.request("status", "finished")["success"], true);
    assert!(c.cache().get("intent").is_none());
    c.stop(w);
}

#[test]
fn discovery_move_first_publish_crash_and_unchanged_restart() {
    use std::os::unix::fs::MetadataExt;
    let mut c = Case::new();
    c.start();
    let mut w = c.connect();
    assert!(matches!(w.recv(), Packet::Publish(_)));
    let mut child = c.child.take().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(c.cache()["intent"], CURRENT);
    assert!(c.cache().get("topic").is_none());
    c.start();
    let mut w = c.discovery();
    w.online();
    c.stop(w);
    let mut record = c.cache();
    record.as_object_mut().unwrap().remove("pending");
    fs::write(c.entities(), record.to_string()).unwrap();
    let file = fs::File::open(c.entities()).unwrap();
    c.start();
    let mut w = c.discovery();
    w.online();
    c.stop(w);
    assert_eq!(
        file.metadata().unwrap().ino(),
        c.entities().metadata().unwrap().ino()
    );
}

#[test]
fn discovery_move_failed_intent_warns_once_and_still_publishes() {
    let mut c = Case::new();
    fs::write(c.entities(), c.record_for(OLD).to_string()).unwrap();
    c.start();
    let mut w = Wire::new(accept(&c.l));
    w.connect(0);
    let Packet::Subscribe(id, _) = w.recv() else {
        panic!()
    };
    fs::set_permissions(c.dir(), fs::Permissions::from_mode(0o500)).unwrap();
    w.suback(id, 3);
    w.expect(CURRENT);
    w.online();
    w.cleanup(OLD);
    drop(w);
    let mut w = c.discovery();
    w.online();
    fs::set_permissions(c.dir(), fs::Permissions::from_mode(0o700)).unwrap();
    c.stop(w);
    assert_eq!(c.log().matches("Devices & services").count(), 1);
    // Neither write succeeded. C can only recover A. B needs the manual advice.
    assert_eq!(c.cache()["topic"], OLD);
    let config = c.root.join("Display2MQTT/config.toml");
    fs::write(
        &config,
        fs::read_to_string(&config)
            .unwrap()
            .replace("homeassistant", "third"),
    )
    .unwrap();
    c.start();
    let mut w = c.connect();
    w.expect("third/device/display2mqtt_gaming-pc/config");
    w.online();
    assert_eq!(w.expect(OLD), "");
    assert_eq!(w.request("status", "finished")["success"], true);
    c.stop(w);
}

#[test]
fn discovery_move_cli_rejects_damaged_history() {
    let c = Case::new();
    for (field, bad) in [
        ("components", json!({"bad":"unknown"})),
        ("components", json!([])),
        ("pending", json!([123])),
        ("pending", json!(["unrelated/config"])),
        ("intent", json!("invalid")),
        ("intent", json!(null)),
    ] {
        let mut record = c.record_for(CURRENT);
        record[field] = bad;
        fs::write(c.entities(), record.to_string()).unwrap();
        let mut child = c.cmd("config remove-discovery").spawn_owned();
        wait(|| {
            assert!(c.l.accept().is_err(), "{field}");
            child.try_wait().unwrap().is_some()
        });
        let out = child.wait_with_output().unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["code"], "discovery_unavailable");
        assert_eq!(c.cache(), record);
    }
}

#[test]
fn discovery_move_huge_component_cache_does_not_block_online() {
    let mut c = Case::new();
    let mut record = c.record_for(CURRENT);
    let entries: serde_json::Map<_, _> = (0..40000)
        .map(|i| (format!("old_{i}"), json!("sensor")))
        .collect();
    record["components"] = Value::Object(entries);
    assert!(record.to_string().len() < 1024 * 1024);
    fs::write(c.entities(), record.to_string()).unwrap();
    c.start();
    let mut w = c.discovery();
    w.online();
    c.stop(w);
    assert!(c.log().contains("entities unreadable"));
}

#[test]
fn discovery_move_oversized_extension_sends_only_current_components() {
    let mut c = Case::new();
    let mut record = c.record_for(CURRENT);
    let entries: serde_json::Map<_, _> = (0..1024)
        .map(|i| (format!("{i:080}"), json!("binary_sensor")))
        .collect();
    record["components"] = Value::Object(entries);
    fs::write(c.entities(), record.to_string()).unwrap();
    let config = c.root.join("Display2MQTT/config.toml");
    let prefix = "p".repeat(19200);
    fs::write(
        &config,
        fs::read_to_string(&config).unwrap().replace(
            "topic_prefix = \"display2mqtt\"",
            &format!("topic_prefix = \"{prefix}\""),
        ),
    )
    .unwrap();
    c.start();
    let mut w = Wire::new(accept(&c.l));
    use std::io::Write;
    assert!(matches!(w.recv(), Packet::Connect(_, Some(_))));
    w.io.write_all(&[0x20, 2, 0, 0]).unwrap();
    let Packet::Subscribe(id, _) = w.recv() else {
        panic!()
    };
    w.suback(id, 3);
    let current = w.expect(CURRENT);
    assert!(current["components"].get(format!("{:080}", 0)).is_none());
    for name in ["state", "diagnostics", "availability"] {
        w.expect(&format!("{prefix}/gaming-pc/{name}"));
    }
    assert!(c.log().contains("discovery update too large"));
    c.interrupt();
    w.expect(&format!("{prefix}/gaming-pc/availability"));
    assert!(matches!(w.recv(), Packet::Disconnect));
    c.finish();
}

mod installer {
    use super::*;
    const CLI: &str = "display2mqtt.exe";
    const UI: &str = "display2mqtt-ui.exe";
    const LAUNCHER: &str = "display2mqtt-launcher.exe";
    const TERMS: &str = "MICROSOFT-TERMS.txt";

    struct Install {
        c: Case,
        app: PathBuf,
        tmp: PathBuf,
        _owner: fs::File,
    }
    impl Install {
        fn new() -> Self {
            let c = Case::new();
            let app = c.root.join("Programs/Display2MQTT");
            let tmp = c.root.join("incoming");
            let session = c.dir().join("installer-1");
            fs::create_dir_all(&app).unwrap();
            fs::create_dir(&tmp).unwrap();
            fs::create_dir(&session).unwrap();
            let owner = fs::File::create(session.join("owner-1")).unwrap();
            owner.try_lock().unwrap();
            fs::copy(env!("CARGO_BIN_EXE_display2mqtt"), tmp.join(CLI)).unwrap();
            for name in [
                LAUNCHER,
                "LICENSE",
                "THIRD-PARTY-NOTICES.txt",
                "Inno-LICENSE.txt",
                TERMS,
            ] {
                fs::write(tmp.join(name), name).unwrap();
            }
            fs::write(tmp.join("Display2MQTT.version"), "1.10.0").unwrap();
            fs::write(tmp.join(UI),r#"#!/bin/sh
if [ "$1" = --tray ]; then pwd > "$LOCALAPPDATA/resumed"; exit 0; fi
cd "$LOCALAPPDATA" || exit 1
echo quit >> calls
was=false
if [ -f tray ] || { [ -f race ] && [ -f Display2MQTT/sim/installer-1/ready.json ]; }; then was=true; fi
if [ -f busy ]; then echo '{"schema_version":1,"exit_code":9,"was_running":true}'; exit 9; fi
echo "{\"schema_version\":1,\"exit_code\":0,\"was_running\":$was}"
"#).unwrap();
            fs::set_permissions(tmp.join(UI), fs::Permissions::from_mode(0o700)).unwrap();
            Self {
                c,
                app,
                tmp,
                _owner: owner,
            }
        }
        fn installed(&self) {
            for file in fs::read_dir(&self.tmp).unwrap().flatten() {
                fs::copy(file.path(), self.app.join(file.file_name())).unwrap();
            }
            fs::write(self.app.join("Display2MQTT.version"), "1.9.9").unwrap();
            fs::write(self.app.join(LAUNCHER), "previous").unwrap();
        }
        fn run(&self, args: &str, code: i32) -> Value {
            let out = self.invoke(args, true);
            assert_eq!(
                out.status.code(),
                Some(code),
                "{args}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            serde_json::from_slice(&out.stdout).unwrap()
        }
        fn invoke(&self, args: &str, json: bool) -> std::process::Output {
            Command::new(self.tmp.join(CLI))
                .env("LOCALAPPDATA", &self.c.root)
                .env("APPDATA", &self.c.root)
                .args(json.then_some("--json"))
                .arg("maintenance")
                .args(args.split_whitespace())
                .args(["--owner-pid", "1", "--app"])
                .arg(&self.app)
                .output()
                .unwrap()
        }
        fn text(&self, args: &str) -> String {
            let out = self.invoke(args, false);
            assert!(out.status.success());
            assert!(out.stderr.is_empty());
            String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
        }
    }

    #[test]
    fn uninstall_without_mqtt_skips_preview_consent() {
        let i = Install::new();
        let path = i.c.root.join("Display2MQTT/config.toml");
        let text = fs::read_to_string(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert_eq!(i.text("preview"), "No MQTT");
        fs::write(&path, text.split_once("[mqtt]").unwrap().0).unwrap();
        assert_eq!(control(&i.c, "daemon", 3)["error"], "Missing MQTT settings");
        assert!(!i.c.entities().try_exists().unwrap());
        assert_eq!(i.text("preview"), "No MQTT");
        assert!(!i.c.dir().join("installer-1/preview.json").exists());
    }

    #[test]
    fn uninstall_intent_alone_can_survive_a_publication() {
        let i = Install::new();
        fs::remove_file(i.c.root.join("Display2MQTT/config.toml")).unwrap();
        let mut record = i.c.record_for(CURRENT);
        record.as_object_mut().unwrap().remove("topic");
        record["intent"] = json!(CURRENT);
        fs::write(i.c.entities(), record.to_string()).unwrap();
        assert_eq!(i.text("preview"), "Previous discovery");
        assert!(!i.c.dir().join("installer-1/preview.json").exists());
        record["pending"] = json!([OLD]);
        fs::write(i.c.entities(), record.to_string()).unwrap();
        assert_eq!(i.text("preview"), "Previous discovery");
    }

    fn unknown_history(contents: Option<&[u8]>) {
        let i = Install::new();
        i.installed();
        fs::write(i.c.root.join("Display2MQTT/config.toml"), "[displays]\n").unwrap();
        let path = i.c.entities();
        if let Some(bytes) = contents {
            fs::write(&path, bytes).unwrap();
        } else {
            // A redirected file is refused even when running with elevated permissions.
            symlink(i.c.root.join("unrelated"), &path).unwrap();
        }
        assert_eq!(i.text("preview"), "Discovery unknown");
        assert_eq!(
            i.run("preview", 0).get("previous_discovery"),
            Some(&Value::Null)
        );
        assert!(!i.c.dir().join("installer-1/preview.json").exists());
        assert_eq!(i.text("remove"), "Done");
        assert!(path.symlink_metadata().is_ok());
        assert!(!i.app.join(CLI).exists());
    }

    #[test]
    fn uninstall_damaged_history() {
        unknown_history(Some(b"{"));
    }

    #[test]
    fn uninstall_oversized_history() {
        let mut bytes = Case::new().record_for(OLD).to_string().into_bytes();
        bytes.resize(1024 * 1024 + 1, b' ');
        unknown_history(Some(&bytes));
    }

    #[test]
    fn uninstall_unreadable_history() {
        unknown_history(None);
    }

    #[test]
    fn uninstall_previous_discovery_is_only_a_reminder() {
        let i = Install::new();
        i.installed();
        fs::remove_file(i.c.root.join("Display2MQTT/config.toml")).unwrap();
        fs::write(i.c.entities(), i.c.record_for(OLD).to_string()).unwrap();
        let credential = i.c.dir().join("test-password-gaming-pc");
        fs::write(&credential, SECRET).unwrap();
        assert_eq!(i.text("preview"), "Previous discovery");
        assert!(!i.c.dir().join("installer-1/preview.json").exists());
        assert_eq!(i.text("remove --data"), "Done");
        assert_eq!(fs::read_to_string(credential).unwrap(), SECRET);
        assert!(i.c.l.accept().is_err());
    }

    #[test]
    fn uninstall_unreadable_or_invalid_settings_give_safe_advice() {
        let i = Install::new();
        let path = i.c.root.join("Display2MQTT/config.toml");
        let text = fs::read_to_string(&path).unwrap();
        let check = || {
            let out = i.invoke("preview", false);
            assert!(!out.status.success());
            assert!(out.stdout.is_empty());
            assert_eq!(
                String::from_utf8(out.stderr).unwrap().trim_end(),
                "Cannot check MQTT cleanup. Check file permissions and MQTT settings, then retry before deleting data."
            );
        };
        for bad in [
            vec![255],
            b"[".to_vec(),
            text.replace("gaming-pc", "invalid/id").into_bytes(),
        ] {
            fs::write(&path, bad).unwrap();
            check();
        }
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        check();
    }

    #[test]
    fn uninstall_panic_log_follows_data_choice() {
        for delete in [false, true] {
            let i = Install::new();
            i.installed();
            let log = i.c.dir().join("ui-panic.log");
            let other = i.c.dir().join("ui-panic.log.old");
            fs::write(&log, "fixture").unwrap();
            fs::write(&other, "keep").unwrap();
            let result = i.run(if delete { "remove --data" } else { "remove" }, 0);
            assert_eq!(result["warning"], false);
            assert_eq!(log.exists(), !delete);
            assert!(other.exists());
        }
    }

    #[test]
    fn uninstall_only_routine_success_is_done() {
        let i = Install::new();
        i.installed();
        assert!(i.text("preview").starts_with("Device "));
        let detail = i.text("remove --discovery");
        assert!(detail.starts_with("Discovery unconfirmed."));
        drop(i);
        let i = Install::new();
        i.installed();
        assert_eq!(i.text("remove"), "Done");
    }

    #[test]
    fn undo_upgrade_removes_terms_absent_from_previous_version() {
        let i = Install::new();
        i.installed();
        let terms = i.app.join(TERMS);
        fs::remove_file(&terms).unwrap();
        i.run("prepare", 0);
        let installed = fs::read_to_string(&terms);
        i.run("undo", 0);
        assert_eq!(installed.unwrap(), TERMS);
        assert!(!terms.try_exists().unwrap());
        assert_eq!(
            fs::read_to_string(i.app.join(LAUNCHER)).unwrap(),
            "previous"
        );
    }
    #[test]
    fn quit_twice_and_undo_restores_old_set() {
        let i = Install::new();
        i.installed();
        fs::write(i.c.root.join("race"), []).unwrap();
        i.run("prepare", 0);
        assert_eq!(
            fs::read_to_string(i.c.root.join("calls")).unwrap(),
            "quit\nquit\n"
        );
        assert_eq!(fs::read_to_string(i.app.join(LAUNCHER)).unwrap(), LAUNCHER);
        i.run("undo", 0);
        assert_eq!(
            fs::read_to_string(i.app.join(LAUNCHER)).unwrap(),
            "previous"
        );
        wait(|| i.c.root.join("resumed").exists());
    }
    #[test]
    fn downgrade_before_quit_then_same_version_repair() {
        let i = Install::new();
        i.installed();
        fs::write(i.app.join("Display2MQTT.version"), "2.0.0").unwrap();
        i.run("prepare", 1);
        assert!(!i.c.root.join("calls").exists());
        fs::write(i.app.join("Display2MQTT.version"), "1.10.0").unwrap();
        fs::remove_file(i.app.join(UI)).unwrap();
        fs::write(i.app.join(TERMS), "damaged").unwrap();
        i.run("prepare", 0);
        i.run("finish", 0);
        assert!(i.app.join(UI).exists());
        assert_eq!(fs::read_to_string(i.app.join(TERMS)).unwrap(), TERMS);
        assert!(!i.c.root.join("resumed").exists());
    }
    #[test]
    fn busy_tray_leaves_installation_alone() {
        let i = Install::new();
        i.installed();
        fs::write(i.c.root.join("busy"), []).unwrap();
        i.run("prepare", 9);
        assert_eq!(
            fs::read_to_string(i.app.join(LAUNCHER)).unwrap(),
            "previous"
        );
    }
    #[test]
    fn stale_ready_cannot_undo() {
        let i = Install::new();
        i.installed();
        i.run("prepare", 0);
        let s = i.c.dir().join("installer-1");
        fs::write(s.join("release"), []).unwrap();
        wait(|| fs::File::open(s.join("live.lock")).is_ok_and(|f| f.try_lock_shared().is_ok()));
        i.run("undo", 1);
        assert_eq!(fs::read_to_string(i.app.join(LAUNCHER)).unwrap(), LAUNCHER);
    }
    #[test]
    fn changed_discovery_keeps_password_and_data_but_removes_programs() {
        let i = Install::new();
        i.installed();
        let credential = i.c.dir().join("test-password-gaming-pc");
        fs::write(&credential, SECRET).unwrap();
        let reply = i.run("preview", 0);
        assert!(reply["topic"].as_str().unwrap().contains("gaming-pc"));
        i.c.configure(false);
        let cfg = i.c.root.join("Display2MQTT/config.toml");
        let result = i.run("remove --discovery --password --data", 0);
        assert_eq!(result["warning"], true);
        assert!(cfg.exists());
        assert!(credential.exists());
        assert!(!i.app.join(TERMS).exists());
        assert!(!i.app.join(CLI).exists());
    }
    #[test]
    fn removal_only_cleans_known_free_empty_locks() {
        let i = Install::new();
        i.installed();
        let dir = i.c.dir();
        for n in [
            "ui.lock",
            "ui.show.lock",
            "other.lock",
            "watchdog.log.lock",
            "daemon-status-123.lock",
        ] {
            fs::write(dir.join(n), []).unwrap();
        }
        fs::write(dir.join("daemon.log.lock"), "keep").unwrap();
        let held = fs::File::open(dir.join("ui.show.lock")).unwrap();
        held.try_lock_shared().unwrap();
        i.run("remove", 0);
        for n in [
            "ui.show.lock",
            "other.lock",
            "watchdog.log.lock",
            "daemon.log.lock",
        ] {
            assert!(dir.join(n).exists());
        }
        for n in ["ui.lock", "daemon-status-123.lock"] {
            assert!(!dir.join(n).exists());
        }
        assert!(i.c.root.join("Display2MQTT/config.toml").exists());
    }

    #[test]
    fn zip_override_is_preserved_and_undo_restores_registration() {
        let i = Install::new();
        let reg = i.c.dir().join("test-run");
        let old = format!(
            r#""{}" --config "{}""#,
            i.tmp.join(LAUNCHER).display(),
            "/custom file.toml"
        );
        fs::write(&reg, &old).unwrap();
        i.run("prepare", 0);
        assert_eq!(
            fs::read_to_string(&reg).unwrap(),
            old.replace("incoming", "Programs/Display2MQTT")
        );
        i.run("undo", 0);
        assert_eq!(fs::read_to_string(&reg).unwrap(), old);
        assert!(!i.app.join(CLI).exists());
    }
    #[test]
    fn invalid_registration_refused_before_shutdown() {
        let i = Install::new();
        fs::write(i.c.dir().join("test-run"), "unknown").unwrap();
        i.run("prepare", 1);
        assert!(!i.c.root.join("calls").exists());
    }
    #[test]
    fn changed_installed_file_blocks_resume() {
        let i = Install::new();
        i.installed();
        fs::write(i.c.root.join("tray"), []).unwrap();
        i.run("prepare", 0);
        fs::write(i.app.join(LAUNCHER), "mixed").unwrap();
        i.run("finish", 1);
        assert!(!i.c.root.join("resumed").exists());
    }
    #[test]
    fn selected_data_removal_preserves_custom_files() {
        let i = Install::new();
        i.installed();
        let cfg = i.c.root.join("Display2MQTT/config.toml");
        fs::write(i.c.dir().join("custom"), "keep").unwrap();
        i.run("remove --data", 0);
        assert!(!cfg.exists());
        assert!(i.c.dir().join("custom").exists());
    }

    #[test]
    fn lost_backup_never_launches_partial_restore() {
        let i = Install::new();
        i.installed();
        fs::write(i.c.root.join("tray"), []).unwrap();
        i.run("prepare", 0);
        fs::remove_file(i.c.dir().join("installer-1/previous").join(LAUNCHER)).unwrap();
        i.run("undo", 1);
        assert!(i.app.join(LAUNCHER).exists());
        assert!(!i.c.root.join("resumed").exists());
    }
    #[test]
    fn pending_recovery_preserves_password_and_settings() {
        let i = Install::new();
        i.installed();
        let credential = i.c.dir().join("test-password-gaming-pc");
        fs::write(&credential, SECRET).unwrap();
        fs::write(i.c.dir().join("journal.json"), "damaged").unwrap();
        i.run("preview", 0);
        assert_eq!(i.run("remove --data --password", 0)["warning"], true);
        assert!(credential.exists());
        assert!(i.c.root.join("Display2MQTT/config.toml").exists());
    }
    #[test]
    fn restore_daemon_after_late_stop_without_ready() {
        let mut i = Install::new();
        i.installed();
        let path = i.c.root.join("custom.toml");
        fs::copy(i.c.root.join("Display2MQTT/config.toml"), &path).unwrap();
        i.c.child = Some(i.c.cmd("daemon").arg("--config").arg(&path).spawn_owned());
        let mut w = i.c.discovery();
        w.online();
        wait(|| control(&i.c, "daemon status", 0)["connected"] == true);
        let cli = i.app.join(CLI);
        fs::write(
            &cli,
            r#"#!/bin/sh
if [ "$2" = maintenance ]; then
 echo '{"schema_version":1,"exit_code":0,"maintenance":1}'
else
 pwd > "$LOCALAPPDATA/daemon-cwd"
 echo "$3" > "$LOCALAPPDATA/restarted"
 echo "{\"schema_version\":1,\"exit_code\":0,\"running\":true,\"config_path\":\"$3\"}"
fi
"#,
        )
        .unwrap();
        let mut command = i.c.cmd("maintenance prepare --owner-pid 1");
        command.arg("--app").arg(&i.app);
        let mut h = Command::new(i.tmp.join(CLI))
            .args(command.get_args())
            .env("LOCALAPPDATA", &i.c.root)
            .env("APPDATA", &i.c.root)
            .env("DISPLAY2MQTT_SIM_FAULT", "hold-short")
            .env("DISPLAY2MQTT_MQTT_PASSWORD", SECRET)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn_owned();
        wait(|| i.c.dir().join("sim-stop").exists());
        thread::sleep(Duration::from_millis(450));
        assert!(h.try_wait().unwrap().is_none());
        i.c.stop(w);
        assert!(!h.wait_with_output().unwrap().status.success());
        assert_eq!(
            fs::read_to_string(i.c.root.join("daemon-cwd"))
                .unwrap()
                .trim(),
            i.app.to_str().unwrap()
        );
        assert_eq!(
            fs::read_to_string(i.c.root.join("restarted"))
                .unwrap()
                .trim(),
            path.to_str().unwrap()
        );
    }

    #[test]
    fn unsafe_data_file_keeps_password() {
        let i = Install::new();
        i.installed();
        let credential = i.c.dir().join("test-password-gaming-pc");
        fs::write(&credential, SECRET).unwrap();
        symlink(i.c.root.join("unrelated"), i.c.dir().join("ui.json")).unwrap();
        i.run("preview", 0);
        assert_eq!(i.run("remove --data --password", 0)["warning"], true);
        assert!(credential.exists());
    }
    #[test]
    fn ambiguous_install_folder_is_not_owned() {
        let i = Install::new();
        fs::write(i.app.join("version.txt"), "1.0.0").unwrap();
        fs::write(i.app.join("LICENSE"), "other").unwrap();
        i.run("prepare", 1);
        assert_eq!(fs::read_to_string(i.app.join("LICENSE")).unwrap(), "other");
    }

    #[test]
    fn stale_session_never_replays_or_deletes_stop_record() {
        let i = Install::new();
        i.installed();
        let state = i.c.dir().join("installer-1/state.json");
        fs::write(&state, r#"{"running":false}"#).unwrap();
        i.run("prepare", 1);
        assert!(state.exists());
        assert!(!i.c.root.join("calls").exists());
    }
    #[test]
    fn failed_restart_still_returns_tray_after_commit() {
        let i = Install::new();
        i.installed();
        fs::write(i.c.root.join("tray"), []).unwrap();
        i.run("prepare", 0);
        let state = i.c.dir().join("installer-1/state.json");
        fs::write(&state, r#"{"running":true,"config_path":"/missing.toml"}"#).unwrap();
        i.run("finish", 1);
        assert_eq!(fs::read_to_string(i.app.join(LAUNCHER)).unwrap(), LAUNCHER);
        assert!(state.exists());
        wait(|| i.c.root.join("resumed").exists());
    }

    #[test]
    fn locked_third_file_restores_first_two() {
        let i = Install::new();
        i.installed();
        let old = r#"#!/bin/sh
echo '{"schema_version":1,"exit_code":0,"maintenance":1}'
"#;
        fs::write(i.app.join(CLI), old).unwrap();
        let held = fs::File::open(i.app.join(LAUNCHER)).unwrap();
        held.try_lock().unwrap();
        let r = i.run("prepare", 1);
        assert!(!r["error"].as_str().unwrap().contains("incomplete"));
        assert_eq!(
            fs::read_to_string(i.app.join("Display2MQTT.version")).unwrap(),
            "1.9.9"
        );
        assert_eq!(fs::read_to_string(i.app.join(CLI)).unwrap(), old);
        assert_eq!(
            fs::read_to_string(i.app.join(LAUNCHER)).unwrap(),
            "previous"
        );
        assert!(!i.c.dir().join("installer-1/previous").exists());
    }
    #[test]
    fn undo_continues_after_one_broken_backup() {
        let i = Install::new();
        i.installed();
        i.run("prepare", 0);
        fs::remove_file(i.c.dir().join("installer-1/previous").join(LAUNCHER)).unwrap();
        i.run("undo", 1);
        assert_eq!(
            fs::read_to_string(i.app.join("Display2MQTT.version")).unwrap(),
            "1.9.9"
        );
        assert!(i.c.dir().join("installer-1/previous").exists());
    }
    #[test]
    fn user_example_and_checksums_survive_update_and_removal() {
        let i = Install::new();
        i.installed();
        let example = i.app.join("example.toml");
        let sums = i.app.join("SHA256SUMS");
        fs::write(&example, "user example").unwrap();
        fs::write(&sums, "user checksums").unwrap();
        i.run("prepare", 0);
        assert_eq!(fs::read_to_string(&example).unwrap(), "user example");
        assert_eq!(fs::read_to_string(&sums).unwrap(), "user checksums");
        fs::write(&example, "edited during setup").unwrap();
        i.run("finish", 0);
        i.run("remove", 0);
        assert_eq!(fs::read_to_string(example).unwrap(), "edited during setup");
        assert_eq!(fs::read_to_string(sums).unwrap(), "user checksums");
    }
    #[test]
    fn refused_first_hold_keeps_reason_before_zip_restart_advice() {
        let i = Install::new();
        fs::write(i.c.root.join("tray"), []).unwrap();
        let other = fs::File::create(i.c.dir().join("restart.lock")).unwrap();
        other.try_lock().unwrap();
        let r = i.run("prepare", 9);
        assert_eq!(
            r["error"],
            concat!(
                "Finish or undo the current display change and wait for other maintenance to finish, then retry. ",
                "Open Display2MQTT from your ZIP folder to start it again."
            )
        );
        assert!(!i.app.join(CLI).exists());
        assert!(!i.c.root.join("resumed").exists());
    }
    #[test]
    fn missing_zip_is_repointed_on_install_update_and_repair() {
        for existing in [None, Some("1.9.9"), Some("1.10.0")] {
            let i = Install::new();
            if let Some(v) = existing {
                i.installed();
                fs::write(i.app.join("Display2MQTT.version"), v).unwrap();
            }
            let reg = i.c.dir().join("test-run");
            fs::write(
                &reg,
                r#""/gone/display2mqtt-launcher.exe" --config "/custom.toml""#,
            )
            .unwrap();
            i.run("prepare", 0);
            i.run("finish", 0);
            assert_eq!(
                fs::read_to_string(&reg).unwrap(),
                format!(
                    r#""{}" --config "/custom.toml""#,
                    i.app.join(LAUNCHER).display()
                )
            );
        }
    }
    #[test]
    fn registration_can_already_point_to_fresh_destination() {
        let i = Install::new();
        let reg = i.c.dir().join("test-run");
        let value = format!(r#""{}""#, i.app.join(LAUNCHER).display());
        fs::write(&reg, &value).unwrap();
        i.run("prepare", 0);
        i.run("finish", 0);
        assert_eq!(fs::read_to_string(reg).unwrap(), value);
    }
    #[test]
    fn cancelled_zip_move_asks_for_manual_start() {
        let i = Install::new();
        fs::write(i.c.root.join("tray"), []).unwrap();
        fs::write(
            i.c.dir().join("test-run"),
            format!(r#""{}""#, i.tmp.join(LAUNCHER).display()),
        )
        .unwrap();
        i.run("prepare", 0);
        let r = i.run("undo", 1);
        assert_eq!(
            r["error"],
            "Open Display2MQTT from your ZIP folder to start it again."
        );
        assert!(!i.c.root.join("resumed").exists());
    }
    #[test]
    fn repair_replaces_damaged_cli_without_running_it() {
        let i = Install::new();
        i.installed();
        fs::write(i.app.join(CLI), "broken").unwrap();
        i.run("prepare", 0);
        i.run("finish", 0);
        assert_eq!(
            fs::read(i.app.join(CLI)).unwrap(),
            fs::read(i.tmp.join(CLI)).unwrap()
        );
    }
    #[test]
    fn removal_failure_includes_completed_cleanup() {
        let i = Install::new();
        i.installed();
        let lock = fs::File::open(i.app.join(UI)).unwrap();
        lock.try_lock().unwrap();
        let r = i.run("remove --data", 1);
        let msg = r["error"].as_str().unwrap();
        assert!(
            msg.contains("Settings and state removed.") && msg.contains(UI),
            "{msg}"
        );
    }
    #[test]
    fn tray_resumes_in_installed_folder() {
        let i = Install::new();
        i.installed();
        fs::write(i.c.root.join("tray"), []).unwrap();
        i.run("prepare", 0);
        i.run("finish", 0);
        let record = i.c.root.join("resumed");
        wait(|| record.metadata().is_ok_and(|m| m.len() > 0));
        assert_eq!(
            fs::read_to_string(record).unwrap().trim(),
            i.app.to_str().unwrap()
        );
    }
}
