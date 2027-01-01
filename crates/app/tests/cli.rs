#![forbid(unsafe_code)]
#[cfg(feature = "sim")]
mod common;
use std::fs;
use std::process::Command;
const BIN: &str = env!("CARGO_BIN_EXE_display2mqtt");

#[cfg(not(feature = "sim"))]
#[test]
fn default_build() {
    let bytes = fs::read(BIN).unwrap();
    for marker in [
        "simulator",
        "DISPLAY2MQTT_SIM",
        "simulated",
        "SimBackend",
        "--features sim",
    ] {
        assert!(
            !bytes
                .windows(marker.len())
                .any(|w| w.eq_ignore_ascii_case(marker.as_bytes())),
            "{marker}"
        );
    }
    #[cfg(not(windows))]
    for args in [
        "status",
        "doctor",
        "displays list",
        "restore --extend",
        "profiles apply any",
        "config init",
    ] {
        let out = Command::new(BIN)
            .args(args.split_whitespace())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(out.stderr, b"unsupported platform\n");
        assert!(out.stdout.is_empty());
    }
}

#[cfg(all(windows, not(feature = "sim")))]
#[test]
fn native_doctor_reports_launch_without_writing_state() {
    let root = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("probe-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let out = Command::new(BIN)
        .args(["doctor", "--json"])
        .env("LOCALAPPDATA", &root)
        .env("APPDATA", &root)
        .output()
        .unwrap();
    assert!(!root.join("Display2MQTT").exists());
    fs::remove_dir(&root).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    if !v["watchdog"].as_bool().unwrap() {
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("normal console window"));
    }
}

#[cfg(feature = "sim")]
mod sim {
    use crate::common::SpawnOwned;
    mod settings {
        include!("common/settings.rs");
    }
    use super::*;
    use serde_json::Value;
    use std::{
        io::Write,
        path::PathBuf,
        process::Stdio,
        time::{Duration, Instant},
    };
    struct Case(PathBuf);
    impl Drop for Case {
        fn drop(&mut self) {
            common::cleanup(&self.0);
        }
    }
    impl Case {
        fn new() -> Self {
            let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
                "case-{}-{}",
                std::process::id(),
                std::thread::current().name().unwrap().replace(':', "_")
            ));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
        fn config(&self) -> PathBuf {
            self.0.join("config.toml")
        }
        fn command(&self, args: &str) -> Command {
            let mut c = Command::new(BIN);
            c.env("APPDATA", &self.0)
                .env("LOCALAPPDATA", &self.0)
                .env_remove("DISPLAY2MQTT_SIM_FAULT")
                .arg("--config")
                .arg(self.config())
                .args(args.split_whitespace());
            c
        }
        fn run(&self, args: &str, code: i32) -> Value {
            self.fault(args, code, "")
        }
        fn fault(&self, args: &str, code: i32, fault: &str) -> Value {
            let o = self
                .command(args)
                .arg("--json")
                .env("DISPLAY2MQTT_SIM_FAULT", fault)
                .output()
                .unwrap();
            assert_eq!(o.status.code(), Some(code), "{args} {o:?}");
            let v: Value = serde_json::from_slice(&o.stdout).unwrap();
            assert_eq!(v["schema_version"], 1);
            if code != 0 {
                assert!(v["error"].is_string());
                assert!(!o.stderr.is_empty());
            }
            assert!(!format!("{o:?}").contains("OutputKey"));
            v
        }
        fn init(&self) {
            self.run("config init", 0);
        }
        fn text(&self) -> String {
            fs::read_to_string(self.config()).unwrap()
        }
    }
    #[test]
    fn exits() {
        let c = Case::new();
        assert_eq!(
            c.run("config path", 0)["path"],
            c.config().to_string_lossy().as_ref()
        );
        c.run("daemon", 3);
        c.run("startup enable", 3);
        c.run("profiles apply dp --temporary 1 --dry-run", 2);
        c.run("config validate", 3);
        c.init();
        for (f, n) in [
            ("missing", 4),
            ("refused", 5),
            ("rollback", 6),
            ("remote", 8),
            ("busy", 9),
        ] {
            c.fault("profiles apply dp_only", n, f);
        }
        c.run("profiles apply dp_only", 0);
        c.fault("restore --extend", 7, "refuse-extend");
    }
    #[test]
    fn outputs_lost_after_apply_defer_recovery() {
        let c = Case::new();
        c.init();
        let v = c.fault("profiles apply dp_only", 4, "recovery");
        assert_eq!(v["outcome"], "failed");
        let msg = v["error"].as_str().unwrap();
        assert!(
            msg.contains("No display is connected")
                && msg.contains("recovery")
                && msg.contains("return"),
            "{msg}"
        );
        let path = c.0.join("Display2MQTT/sim/journal.json");
        let before = fs::read(&path).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&before).unwrap()["data"]["state"],
            "applying"
        );
        c.run("profiles apply dp_only", 4);
        assert_eq!(fs::read(path).unwrap(), before);
    }
    #[test]
    fn review_apply_exact_revision() {
        let c = Case::new();
        c.init();
        let token = c.run("config read", 0)["revision"]
            .as_str()
            .unwrap()
            .to_owned();
        let apply = format!("profiles apply dp_only --revision {token}");
        c.run(&format!("{apply} --dry-run"), 0);
        fs::write(c.config(), c.text().replace("DisplayPort only", "Desk")).unwrap();
        for flags in [
            "",
            " --dry-run",
            " --confirm 15 --progress",
            " --temporary 1",
        ] {
            assert_eq!(
                c.run(&format!("{apply}{flags}"), 3)["code"],
                "config_changed"
            );
        }
        assert_eq!(c.run("status", 0)["profile"], "current");
        let fresh = c.run("config read", 0)["revision"]
            .as_str()
            .unwrap()
            .to_owned();
        c.run(&format!("profiles apply dp_only --revision {fresh}"), 0);
        for broken in [b"broken [".as_slice(), &[0xff]] {
            fs::write(c.config(), broken).unwrap();
            assert_eq!(c.run(&apply, 3)["code"], "config_changed");
        }
    }
    #[test]
    fn review_capture_revision() {
        let c = Case::new();
        c.init();
        let r = c.run("profiles capture desk", 0);
        assert_eq!(r["revision"], c.run("config read", 0)["revision"]);
    }
    #[test]
    fn review_init_proposals() {
        let c = Case::new();
        c.init();
        let original = c
            .text()
            .replace("hdmi_only", "HDMI ONLY 2")
            .replace("profiles.HDMI ONLY 2", "profiles.\"HDMI ONLY 2\"")
            .replace("HDMI only", "hDmi ONLY");
        fs::write(c.config(), original).unwrap();
        c.run("config validate", 0);
        c.run("config init --force", 0);
        let doc = c.run("config read", 0);
        let profiles = &doc["settings"]["profiles"];
        assert_eq!(profiles["HDMI ONLY 2"]["display_name"], "hDmi ONLY");
        assert_eq!(profiles["hdmi_only"]["display_name"], "HDMI only 3");
        c.run("config init --force", 0);
        assert_eq!(c.run("config read", 0)["settings"]["profiles"], *profiles);
    }
    #[test]
    fn capture() {
        let c = Case::new();
        c.init();
        let before = format!("# first\n{}\n# last\n", c.text());
        let parsed = display2mqtt_core::Config::parse(&before).unwrap();
        assert_eq!(parsed.profiles.len(), 3);
        for p in parsed.profiles.values() {
            assert!(!p.unattended);
            assert!(p.on.iter().all(|o| o.timing.is_some()));
        }
        assert!(!before.contains("device_path"));
        fs::write(c.config(), &before).unwrap();
        c.run("config init", 3);
        c.run("profiles capture current", 3);
        assert_eq!(before, c.text());
        c.run("profiles capture desk", 0);
        let saved = c.text();
        c.run("profiles capture desk --force", 0);
        assert_eq!(
            fs::read_to_string(c.0.join("config.toml.bak")).unwrap(),
            saved
        );
        c.run("config init --force", 0);
        assert!(c.text().contains("# first") && c.text().contains("# last"));
        c.run("config validate", 0);
    }

    fn contenders(c: &Case, command: &str) -> Vec<common::OwnedChild> {
        (0..4)
            .map(|_| {
                c.command(command)
                    .env("DISPLAY2MQTT_SIM_FAULT", "trace-replacement")
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn_owned()
            })
            .collect()
    }

    fn race_round(c: &Case, command: &str, round: usize) {
        let before = fs::read(c.config()).ok();
        let results: Vec<_> = contenders(c, command)
            .into_iter()
            .map(|child| (child.id(), child.wait_with_output().unwrap()))
            .collect();
        let mut codes: Vec<_> = results.iter().map(|(_, o)| o.status.code()).collect();
        codes.sort();
        let stage = c.0.join("config.toml.display2mqtt.tmp");
        let profiles = |path| {
            fs::read_to_string(path).map(|text| {
                display2mqtt_core::Config::parse(&text)
                    .map(|cfg| cfg.profiles.into_keys().collect::<Vec<_>>())
            })
        };
        let saved = profiles(c.config());
        let capture = command == "profiles capture race";
        assert!(
            codes == [Some(0), Some(3), Some(3), Some(3)]
                && matches!(&saved, Ok(Ok(names)) if names.len() == if capture { 4 } else { 3 }
                    && names.iter().any(|n| n.as_str() == "race") == capture)
                && matches!(stage.try_exists(), Ok(false)),
            "round {round} {command} {codes:?} {results:#?} changed={} saved={saved:?} stage={:?}",
            before != fs::read(c.config()).ok(),
            profiles(stage)
        );
    }

    #[test]
    fn race() {
        let start = Instant::now();
        for round in 1.. {
            let c = Case::new();
            race_round(&c, "config init", round);
            c.run("config validate", 0);
            race_round(&c, "profiles capture race", round);
            assert_eq!(
                c.run("profiles list", 0)["profiles"]
                    .as_array()
                    .unwrap()
                    .len(),
                4
            );
            if !cfg!(windows)
                || std::env::var_os("GITHUB_ACTIONS").is_none()
                || start.elapsed() >= Duration::from_secs(30)
            {
                eprintln!("{round} race rounds in {:?}", start.elapsed());
                break;
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn refused_capture_allows_next_save() {
        use std::os::windows::fs::OpenOptionsExt;
        let c = Case::new();
        c.init();
        let original = c.text();
        let reader = fs::File::options()
            .read(true)
            .share_mode(1)
            .open(c.config())
            .unwrap();
        let start = Instant::now();
        let refused = c.run("profiles capture held", 3);
        let elapsed = start.elapsed();
        drop(reader);
        assert!(
            elapsed >= Duration::from_millis(1800) && elapsed < Duration::from_secs(5),
            "{elapsed:?}"
        );
        assert_eq!(
            refused["error"],
            "Settings not saved. Windows refused to replace the file. Close any program using it, check your permissions and try again."
        );
        assert_eq!(c.text(), original);
        assert!(
            !c.0.join("config.toml.display2mqtt.tmp")
                .try_exists()
                .unwrap()
        );
        c.run("profiles capture later", 0);
    }

    #[cfg(windows)]
    #[test]
    fn read_only_config_refuses_before_staging() {
        let c = Case::new();
        c.init();
        let original = c.text();
        let permissions = fs::metadata(c.config()).unwrap().permissions();
        let mut locked = permissions.clone();
        locked.set_readonly(true);
        fs::set_permissions(c.config(), locked).unwrap();
        let result = c.command("profiles capture held --force").output().unwrap();
        fs::set_permissions(c.config(), permissions).unwrap();
        assert_eq!(result.status.code(), Some(3), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stderr).contains("read-only"));
        assert_eq!(c.text(), original);
        for suffix in ["bak", "display2mqtt.tmp"] {
            assert!(
                !c.0.join(format!("config.toml.{suffix}"))
                    .try_exists()
                    .unwrap()
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn edit_during_refusal_preserves_both_files() {
        use std::io::{BufRead, BufReader};
        let c = Case::new();
        c.init();
        let edited = format!("# independent edit\n{}", c.text());
        let mut writer = fs::File::options().write(true).open(c.config()).unwrap();
        let mut child = c
            .command("profiles capture held")
            .env("DISPLAY2MQTT_SIM_FAULT", "trace-replacement")
            .stderr(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn_owned();
        let mut stderr = BufReader::new(child.stderr.take().unwrap());
        let mut first = String::new();
        stderr.read_line(&mut first).unwrap();
        assert!(first.starts_with("replace_config refused"), "{first}");
        writer.write_all(edited.as_bytes()).unwrap();
        drop(writer);
        let messages = stderr
            .lines()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
            .join("\n");
        assert_eq!(child.wait().unwrap().code(), Some(3), "{messages}");
        let stage = c.0.join("config.toml.display2mqtt.tmp");
        assert!(
            messages.contains("Could not confirm whether the settings were saved")
                && messages.contains(&*stage.to_string_lossy()),
            "{messages}"
        );
        assert_eq!(c.text(), edited);
        let candidate = fs::read_to_string(stage).unwrap();
        assert!(
            display2mqtt_core::Config::parse(&candidate)
                .unwrap()
                .profiles
                .contains_key("held")
        );
    }

    #[cfg(windows)]
    fn capture_with_temporary_reader(reader: impl FnOnce(PathBuf) -> fs::File) {
        use std::io::{BufRead, BufReader};
        let c = Case::new();
        c.init();
        let held = std::sync::Mutex::new(Some(reader(c.config())));
        let original = c.text();
        let results = std::thread::scope(|scope| {
            // Any child can win the stage. Release the reader on the first
            // actual replacement refusal, without guessing how long startup takes.
            let jobs: Vec<_> = contenders(&c, "profiles capture race")
                .into_iter()
                .map(|mut child| {
                    let held = &held;
                    scope.spawn(move || {
                        let pid = child.id();
                        let mut messages = Vec::new();
                        for line in BufReader::new(child.stderr.take().unwrap()).lines() {
                            let line = line.unwrap();
                            if line.starts_with("replace_config refused") {
                                held.lock().unwrap().take();
                            }
                            messages.push(line);
                        }
                        (pid, child.wait_with_output().unwrap(), messages)
                    })
                })
                .collect();
            jobs.into_iter()
                .map(|job| job.join().unwrap())
                .collect::<Vec<_>>()
        });
        drop(held);
        let mut codes: Vec<_> = results.iter().map(|(_, o, _)| o.status.code()).collect();
        codes.sort();
        let changed = c.text() != original;
        let staged =
            c.0.join("config.toml.display2mqtt.tmp")
                .try_exists()
                .unwrap();
        let next = c.command("profiles capture later").output().unwrap();
        assert!(
            codes == [Some(0), Some(3), Some(3), Some(3)]
                && changed
                && !staged
                && next.status.success(),
            "{codes:?} {results:#?} changed={changed} staged={staged} next save={next:?}"
        );
        let cfg = display2mqtt_core::Config::parse(&c.text()).unwrap();
        assert!(cfg.profiles.contains_key("race") && cfg.profiles.contains_key("later"));
    }

    #[cfg(windows)]
    #[test]
    fn capture_during_ordinary_read() {
        capture_with_temporary_reader(|path| fs::File::open(path).unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn capture_during_restricted_read() {
        use std::os::windows::fs::OpenOptionsExt;
        capture_with_temporary_reader(|path| {
            fs::File::options()
                .read(true)
                .share_mode(1)
                .open(path)
                .unwrap()
        });
    }

    #[test]
    fn diagnostics() {
        let c = Case::new();
        c.init();
        let o = c.command("displays list").output().unwrap();
        assert!(String::from_utf8_lossy(&o.stdout).contains("Panel"));
        assert!(o.stderr.is_empty());
        let v = c.run("doctor", 0);
        assert_eq!(v["profiles"].as_array().unwrap().len(), 3);
        assert!(!v.to_string().contains("device_path"));
        assert!(
            c.run("doctor --verbose", 0)
                .to_string()
                .contains("device_path")
        );
        fs::write(c.config(), include_str!("../../../config/example.toml")).unwrap();
        let o = c.command("doctor").output().unwrap();
        assert!(o.status.success(), "{o:?}");
        assert!(!c.0.join("Display2MQTT/sim/journal.json").exists());
        assert!(String::from_utf8_lossy(&o.stdout).contains("MQTT password: missing"));
        let mut set = c
            .command("config set-password")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn_owned();
        set.stdin
            .take()
            .unwrap()
            .write_all(b"synthetic-input\n".as_slice())
            .unwrap();
        let result = set.wait_with_output().unwrap();
        assert!(result.status.success());
        assert!(result.stderr.is_empty());
        assert!(
            result.stdout
                == b"MQTT password stored for gaming-pc. Restart the daemon if it is running.\n"
        );
        let o = c.command("doctor").output().unwrap();
        assert!(String::from_utf8_lossy(&o.stdout).contains("MQTT password: stored"));
        assert!(!String::from_utf8_lossy(&o.stdout).contains("synthetic-input"));
        fs::write(c.config(), "password = 'secret-fixture'").unwrap();
        let v = c.fault("doctor", 8, "remote");
        assert!(v["displays"].is_array());
        assert!(!v.to_string().contains("secret-fixture"));
    }
    #[test]
    fn background_duplicate_is_logged_and_rotated() {
        let c = Case::new();
        let dir = c.0.join("Display2MQTT/sim");
        fs::create_dir_all(&dir).unwrap();
        let lock = fs::File::create(dir.join("daemon.lock")).unwrap();
        lock.lock().unwrap();
        let log = dir.join("daemon.log");
        let message = "background start skipped (exit 9)";
        c.run("daemon", 9);
        assert!(!fs::read_to_string(&log).unwrap().contains(message));
        fs::write(&log, vec![b'x'; 65536]).unwrap();
        for count in 1..=2 {
            c.run("daemon --background", 9);
            let text = fs::read_to_string(&log).unwrap();
            assert_eq!(text.matches(message).count(), count);
            assert!(text.len() <= 65536);
            assert_eq!(fs::metadata(dir.join("daemon.log.1")).unwrap().len(), 65536);
        }
    }

    #[test]
    fn background_writer_respects_pending_rotation_and_times_out() {
        let c = Case::new();
        let dir = c.0.join("Display2MQTT/sim");
        fs::create_dir_all(&dir).unwrap();
        let daemon = fs::File::create(dir.join("daemon.lock")).unwrap();
        daemon.lock().unwrap();
        let log = dir.join("daemon.log");
        // Pause the first writer between deciding to rotate and renaming.
        let writer = fs::File::create(dir.join("daemon.log.lock")).unwrap();
        writer.lock().unwrap();
        fs::write(&log, vec![b'x'; 65536]).unwrap();
        let mut child = c
            .command("daemon --background")
            .stderr(Stdio::null())
            .spawn_owned();
        let start = Instant::now();
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert_eq!(status.code(), Some(9));
                break;
            }
            if start.elapsed() > Duration::from_secs(3) {
                let _ = child.kill();
                child.wait().unwrap();
                panic!("background start blocked on the log");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let backup = dir.join("daemon.log.1");
        assert!(!backup.exists());
        assert!(
            fs::read_to_string(&log)
                .unwrap()
                .contains("background start skipped (exit 9)")
        );
        fs::rename(&log, &backup).unwrap();
        fs::write(&log, "1 failed: Missing MQTT settings\n").unwrap();
        drop(writer);
        c.run("daemon --background", 9);
        let text = fs::read_to_string(log).unwrap();
        assert!(text.starts_with("1 failed: Missing MQTT settings\n"));
        assert!(text.contains("background start skipped (exit 9)"));
    }

    fn failure_without_rotation_lock(held: bool) {
        let c = Case::new();
        let dir = c.0.join("Display2MQTT/sim");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("daemon.log.lock");
        let _writer = if held {
            let file = fs::File::create(path).unwrap();
            file.lock().unwrap();
            Some(file)
        } else {
            // Occupy the lock path with a directory so no lock file can be created.
            fs::create_dir(path).unwrap();
            None
        };
        let log = dir.join("daemon.log");
        fs::write(&log, format!("{}\n", "x".repeat(65535))).unwrap();
        c.run("daemon", 3);
        let failure = "Cannot load daemon configuration. Run config validate.";
        assert_eq!(c.run("startup status", 0)["last_failure"], failure);
        let mut text = fs::read_to_string(&log).unwrap();
        assert!(text.contains(failure));
        assert!(text.len() > 65536);
        text.push_str(&"x".repeat(65536 + 4096 - 1 - text.len()));
        fs::write(&log, &text).unwrap();
        c.run("daemon", 3);
        assert_eq!(fs::read_to_string(&log).unwrap().len(), text.len());
        assert!(!dir.join("daemon.log.1").exists());
        assert_eq!(c.run("startup status", 0)["last_failure"], failure);
    }

    #[test]
    fn failure_while_another_process_holds_log_lock() {
        failure_without_rotation_lock(true);
    }

    #[test]
    fn failure_when_log_lock_cannot_be_created() {
        failure_without_rotation_lock(false);
    }

    #[test]
    fn concurrent_fallback_writers_share_the_last_space() {
        let c = Case::new();
        let dir = c.0.join("Display2MQTT/sim");
        fs::create_dir_all(dir.join("daemon.log.lock")).unwrap();
        let daemon = fs::File::create(dir.join("daemon.lock")).unwrap();
        daemon.lock().unwrap();
        let log = dir.join("daemon.log");
        let limit = 65536 + 4096;
        // Room for one lock-wait message, but not two.
        fs::write(&log, format!("{}\n", "x".repeat(limit - 49))).unwrap();
        let children: Vec<_> = (0..8)
            .map(|_| {
                c.command("daemon --background")
                    .stderr(Stdio::null())
                    .spawn_owned()
            })
            .collect();
        let codes: Vec<_> = children
            .into_iter()
            .map(|mut child| child.wait().unwrap().code())
            .collect();
        assert_eq!(codes, vec![Some(9); 8]);
        let text = fs::read_to_string(log).unwrap();
        assert!(text.len() <= limit);
        assert_eq!(text.matches("Waiting for daemon lock").count(), 1);
        assert!(!dir.join("daemon.log.1").exists());
    }

    #[test]
    fn status_keeps_failure_in_slightly_oversized_log() {
        let c = Case::new();
        let dir = c.0.join("Display2MQTT/sim");
        fs::create_dir_all(&dir).unwrap();
        let log = dir.join("daemon.log");
        let text = format!(
            "1 failed: Missing MQTT settings\n{}\n2 background start skipped (exit 9)\n",
            "x".repeat(65504)
        );
        fs::write(&log, &text).unwrap();
        assert_eq!(
            c.run("startup status", 0)["last_failure"],
            "Missing MQTT settings"
        );
        fs::write(&log, format!("{text}3 MQTT agent running\n")).unwrap();
        assert!(c.run("startup status", 0)["last_failure"].is_null());
    }

    #[test]
    fn password_transport_warning() {
        let c = Case::new();
        for (host, tls, user, warn) in [
            ("broker.example", false, true, true),
            ("broker.example", true, true, false),
            ("broker.example", false, false, false),
            ("LocalHost", false, true, false),
            ("127.0.0.2", false, true, false),
            ("::1", false, true, false),
        ] {
            let config = include_str!("../../../config/example.toml")
                .replace("broker.example", host)
                .replace("tls = true", &format!("tls = {tls}"))
                .replace(
                    "username = \"gaming-pc\"",
                    if user {
                        "username = \"synthetic-user\""
                    } else {
                        ""
                    },
                );
            fs::write(c.config(), config).unwrap();
            for json in [false, true] {
                for args in ["config set-password", "startup enable", "doctor"] {
                    if !user && args == "config set-password" {
                        continue;
                    }
                    let mut cmd = c.command(args);
                    if json {
                        cmd.arg("--json");
                    }
                    let mut child = cmd
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::piped())
                        .spawn_owned();
                    if args == "config set-password" {
                        child
                            .stdin
                            .take()
                            .unwrap()
                            .write_all(b"synthetic-input\n")
                            .unwrap();
                    }
                    let out = child.wait_with_output().unwrap();
                    assert!(out.status.success(), "{args}");
                    if json {
                        serde_json::from_slice::<Value>(&out.stdout).unwrap();
                    }
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    assert_eq!(
                        stderr.matches("without TLS").count(),
                        usize::from(warn),
                        "{args} {json}"
                    );
                    for secret in [host, "synthetic-user", "synthetic-input"] {
                        assert!(
                            !stderr.contains(secret)
                                && !String::from_utf8_lossy(&out.stdout).contains(secret)
                        );
                    }
                }
            }
        }
    }

    fn anonymous_case() -> Case {
        let c = Case::new();
        let config =
            include_str!("../../../config/example.toml").replace("username =", "# username =");
        fs::write(c.config(), config).unwrap();
        c
    }

    fn assert_anonymous(c: &Case) {
        let o = c.command("doctor").output().unwrap();
        assert!(o.status.success());
        let text = String::from_utf8(o.stdout).unwrap();
        assert_eq!(
            text.lines()
                .filter(|l| l.starts_with("MQTT password:"))
                .collect::<Vec<_>>(),
            ["MQTT password: not needed (no user name)"]
        );
    }

    #[test]
    fn anonymous_password_status() {
        let c = anonymous_case();
        assert_anonymous(&c);
        assert_eq!(c.run("doctor", 0)["password_stored"], false);
        let dir = c.0.join("Display2MQTT/sim");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("test-password-gaming-pc"), "synthetic-input").unwrap();
        assert_anonymous(&c);
        assert_eq!(c.run("doctor", 0)["password_stored"], true);
    }

    #[test]
    fn anonymous_unreadable_store() {
        let c = anonymous_case();
        fs::create_dir_all(c.0.join("Display2MQTT/sim/test-password-gaming-pc")).unwrap();
        assert_anonymous(&c);
        let v = c.run("doctor", 0);
        assert!(v["errors"].as_array().unwrap().is_empty());
        assert!(v.get("password_stored").is_none());
        fs::write(c.config(), include_str!("../../../config/example.toml")).unwrap();
        assert_eq!(c.run("doctor", 1)["error"], "Cannot read MQTT password");
    }

    #[test]
    fn switches() {
        let c = Case::new();
        c.init();
        c.run("profiles validate dp_only", 0);
        c.run("profiles apply dp_only --dry-run", 0);
        assert_eq!(c.run("status", 0)["profile"], "current");
        assert_eq!(c.run("profiles apply dp_only", 0)["persisted"], true);
        assert_eq!(c.run("profiles apply dp_only", 0)["outcome"], "no_change");
        assert_eq!(c.run("status", 0)["profile"], "dp_only");
        c.run("restore --known-good", 0);
        c.run("restore", 0);
        c.run("restore --extend", 0);
        c.run("profiles apply hdmi_only", 0);
        c.run("config init --force", 0);
        assert!(c.text().contains("rerun"));
    }
    fn restore_committed(disturb: impl FnOnce(PathBuf, Vec<u8>)) {
        let c = Case::new();
        c.init();
        let dir = c.0.join("Display2MQTT/sim");
        let file = dir.join("known-good.json");
        c.run("profiles apply hdmi_only", 0);
        let older = fs::read(&file).unwrap();
        c.run("profiles apply dp_only", 0);
        disturb(file, older);
        // Return the simulated desktop to both outputs without changing the journal.
        fs::remove_file(dir.join("layout.json")).unwrap();
        assert_eq!(c.run("status", 0)["profile"], "current");
        c.run("restore --known-good", 0);
        assert_eq!(c.run("status", 0)["profile"], "dp_only");
    }
    #[test]
    fn committed_over_missing_copy() {
        restore_committed(|file, _| fs::remove_file(file).unwrap());
    }
    #[test]
    fn committed_over_older_copy() {
        restore_committed(|file, older| fs::write(file, older).unwrap());
    }
    #[cfg(unix)]
    #[test]
    fn committed_over_unreadable_copy() {
        use std::os::unix::fs::PermissionsExt;
        restore_committed(|file, _| {
            fs::set_permissions(file, fs::Permissions::from_mode(0o000)).unwrap()
        });
    }
    #[test]
    fn unavailable_never_applies() {
        for fault in ["no-ready", "die-before-apply", "ready-timeout"] {
            let c = Case::new();
            c.init();
            let o = c
                .command("profiles apply dp_only --temporary 1")
                .env("DISPLAY2MQTT_SIM_FAULT", fault)
                .output()
                .unwrap();
            assert!(!c.0.join("Display2MQTT/sim/applied").exists());
            assert!(!o.status.success(), "{fault}");
            assert_eq!(c.run("status", 0)["profile"], "current");
        }
    }
    fn until(mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    #[test]
    fn child_enforces_deadline() {
        let c = Case::new();
        c.init();
        let dir = c.0.join("Display2MQTT/sim");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("watchdog.log"), vec![b'x'; 4096]).unwrap();
        let result = c.fault("profiles apply dp_only --temporary 3", 0, "stall-wait");
        assert_eq!(result["outcome"], "rolled_back");
        let log = fs::read_to_string(dir.join("watchdog.log")).unwrap();
        assert!(log.contains("restored") && log.len() <= 4096);
    }
    #[test]
    fn killed_parent_restores() {
        let c = Case::new();
        c.init();
        let mut parent = c
            .command("profiles apply dp_only --confirm 30")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn_owned();
        until(|| c.run("status", 0)["profile"] == "dp_only");
        parent.kill().unwrap();
        parent.wait().unwrap();
        let dir = c.0.join("Display2MQTT/sim");
        until(|| {
            fs::read_to_string(dir.join("watchdog.log")).is_ok_and(|s| s.contains("restored"))
        });
        assert_eq!(c.run("status", 0)["profile"], "current");
        let log = fs::read_to_string(dir.join("watchdog.log")).unwrap();
        assert!(!log.contains("fixture-") && log.len() <= 4096);
    }
    #[test]
    fn watchdog_dies_during_wait() {
        let c = Case::new();
        c.init();
        let start = Instant::now();
        c.fault("profiles apply dp_only --temporary 6", 0, "die-during-wait");
        assert!(start.elapsed() < Duration::from_secs(4));
        assert_eq!(c.run("status", 0)["profile"], "current");
    }
    #[test]
    fn both_processes_lost() {
        let c = Case::new();
        c.init();
        let status = c
            .command("profiles apply dp_only --temporary 2")
            .env("DISPLAY2MQTT_SIM_FAULT", "lose-both")
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(42));
        assert_eq!(c.run("status", 0)["profile"], "dp_only");
        c.run("profiles apply absent", 3);
        assert_eq!(c.run("status", 0)["profile"], "current");
    }
    #[test]
    fn crashed_lock_owner() {
        let c = Case::new();
        c.init();
        let mut holder = c
            .command("profiles apply dp_only")
            .env("DISPLAY2MQTT_SIM_FAULT", "hold-lock")
            .stdout(Stdio::null())
            .spawn_owned();
        until(|| c.0.join("Display2MQTT/sim/locked").exists());
        c.run("profiles apply dp_only", 9);
        holder.kill().unwrap();
        holder.wait().unwrap();
        c.run("profiles apply dp_only", 0);
    }
    #[test]
    fn doctor_probes_launch() {
        let c = Case::new();
        c.init();
        assert_eq!(c.run("doctor", 0)["watchdog"], true);
        assert_eq!(c.fault("doctor", 1, "no-ready")["watchdog"], false);
        assert!(!c.0.join("Display2MQTT/sim/journal.json").exists());
    }
    #[test]
    fn timed() {
        let c = Case::new();
        c.init();
        let start = Instant::now();
        c.run("profiles apply dp_only --temporary 3", 0);
        assert!(start.elapsed() >= Duration::from_secs(3));
        for input in ["", "\n", "other\n", "silent", "keep\n"] {
            let start = Instant::now();
            let mut child = c
                .command("profiles apply dp_only --confirm 3")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn_owned();
            let mut pipe = child.stdin.take().unwrap();
            if input != "silent" {
                pipe.write_all(input.as_bytes()).unwrap();
                drop(pipe);
            }
            let o = child.wait_with_output().unwrap();
            assert!(o.status.success(), "{o:?}");
            if input == "silent" {
                assert!(start.elapsed() >= Duration::from_secs(3));
            }
            assert_eq!(
                c.run("status", 0)["profile"],
                if input == "keep\n" {
                    "dp_only"
                } else {
                    "current"
                }
            );
        }
    }
    #[test]
    fn unfinished() {
        let c = Case::new();
        c.init();
        c.run("profiles apply dp_only", 0);
        let file = c.0.join("Display2MQTT/sim/journal.json");
        let mut j: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        j["data"]["state"] = Value::from("applying");
        let bytes = serde_json::to_vec(&j).unwrap();
        fs::write(&file, &bytes).unwrap();
        assert_eq!(c.run("doctor", 1)["unfinished"], true);
        assert_eq!(fs::read(&file).unwrap(), bytes);
        c.run("profiles apply current", 0);
        assert_eq!(c.run("doctor", 0)["unfinished"], false);
    }

    #[test]
    fn comments_and_aliases() {
        let c = Case::new();
        c.init();
        let s = c
            .text()
            .replacen("primary = true", "primary = true # keep this", 1)
            .replacen("off = []", "off = [] # also this", 1);
        fs::write(c.config(), s).unwrap();
        c.run("profiles capture current --force", 0);
        let text = c.text();
        assert!(text.contains("# keep this") && text.contains("# also this"));
        assert!(text.find("profiles.current.on").unwrap() < text.find("profiles.dp_only").unwrap());
        c.run("profiles apply dp_only", 0);
        let path = c.0.join("Display2MQTT/sim/layout.json");
        let mut layout: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        layout[1][0] = layout[0][0].clone();
        layout[1][0]["device_path"] = Value::from("second-fixture");
        fs::write(path, serde_json::to_vec(&layout).unwrap()).unwrap();
        let v = c.run("profiles apply current", 4);
        assert!(v["error"].as_str().unwrap().contains("Panel 1 (ABC1234)"));
        let out = Command::new(BIN)
            .env("LOCALAPPDATA", &c.0)
            .args(["config", "init", "--config"])
            .arg(c.0.join("second.toml"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let s = fs::read_to_string(c.0.join("second.toml")).unwrap();
        assert!(s.contains("dp_2") && s.contains("device_path") && s.contains("distinguish"));
    }
    #[test]
    fn missing_and_unsaved() {
        let c = Case::new();
        c.init();
        let v = c.fault("profiles apply dp_only", 4, "missing");
        assert!(v["error"].as_str().unwrap().contains("ABC1234"));
        let v = c.fault("profiles apply dp_only", 0, "unsaved");
        assert_eq!(v["persisted"], false);
        assert_eq!(v["displays"][1]["active"], false);
        let path = c.0.join("Display2MQTT/sim/known-good.json");
        fs::rename(&path, path.with_extension("old")).unwrap();
        fs::create_dir(&path).unwrap();
        let v = c.run("profiles apply current", 0);
        assert!(v["warning"].as_str().unwrap().contains("Storage"));
    }

    #[test]
    fn extended_timings() {
        let c = Case::new();
        c.init();
        c.run("profiles apply dp_only", 0);
        c.run("restore --extend", 0);
        c.run("profiles capture extended", 0);
        let cfg = display2mqtt_core::Config::parse(&c.text()).unwrap();
        assert!(
            cfg.profiles["extended"]
                .on
                .iter()
                .all(|o| o.timing.is_some())
        );
    }
    #[test]
    fn recovery_before_invalid_config() {
        let c = Case::new();
        c.init();
        c.run("profiles apply dp_only", 0);
        let file = c.0.join("Display2MQTT/sim/journal.json");
        let mut j: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        j["data"]["kind"] = Value::from("confirm");
        // An old boot can leave a deadline far ahead of the new clock.
        j["data"]["state"] =
            serde_json::json!({"pending":{"deadline":{"secs":9000000000u64,"nanos":0}}});
        fs::write(&file, serde_json::to_vec(&j).unwrap()).unwrap();
        fs::write(c.config(), "bad input").unwrap();
        c.run("profiles apply current", 3);
        assert_eq!(c.run("status", 0)["displays"][1]["active"], true);
    }
    #[cfg(unix)]
    #[test]
    fn failed_extension_reads_disk() {
        use std::os::unix::fs::PermissionsExt;
        let c = Case::new();
        c.init();
        c.run("profiles apply dp_only", 0);
        let dir = c.0.join("Display2MQTT/sim");
        let before = c.run("status", 0);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
        let out = c.command("restore --extend --json").output().unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let actual: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(out.status.code(), Some(7), "{actual}");
        assert_eq!(actual["displays"], before["displays"]);
        assert_eq!(actual["displays"], c.run("status", 0)["displays"]);
    }

    #[test]
    fn confirmation_checks_stored_layout() {
        use std::io::{BufRead, BufReader};
        let c = Case::new();
        c.init();
        c.run("restore --extend", 0);
        let layout = c.0.join("Display2MQTT/sim/layout.json");
        let old = fs::read(&layout).unwrap();
        let mut child = c
            .command("profiles apply dp_only --confirm 10 --json")
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn_owned();
        let mut prompt = String::new();
        BufReader::new(child.stderr.take().unwrap())
            .read_line(&mut prompt)
            .unwrap();
        fs::write(layout, old).unwrap();
        child.stdin.take().unwrap().write_all(b"keep\n").unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(6));
        assert_eq!(c.run("status", 0)["profile"], "current");
    }

    #[test]
    fn terminal_text() {
        let c = Case::new();
        c.init();
        c.run("restore --extend", 0);
        let path = c.0.join("Display2MQTT/sim/layout.json");
        let evil = "Panel\n\x1b[2J\x07\r\u{2066}\u{202e}\u{200b}\u{2028}\u{feff}";
        let mut layout: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        layout[0][0]["friendly_name"] = Value::from(evil);
        fs::write(&path, serde_json::to_vec(&layout).unwrap()).unwrap();
        let out = c.command("displays list").output().unwrap();
        let human = String::from_utf8(out.stdout).unwrap();
        assert_eq!(human.lines().count(), 2);
        assert!(human.contains("\\n") && human.contains("\\u{202e}"));
        assert_eq!(c.run("displays list", 0)["displays"][0]["name"], evil);
        layout[1][0] = layout[0][0].clone();
        fs::write(&path, serde_json::to_vec(&layout).unwrap()).unwrap();
        for args in ["doctor", "doctor --json", "profiles apply current --json"] {
            let out = c.command(args).output().unwrap();
            let human = String::from_utf8(out.stderr).unwrap();
            assert!(human.contains("\\u{202e}") && !human.contains('\x1b'));
            if args.contains("--json") {
                let result: Value = serde_json::from_slice(&out.stdout).unwrap();
                assert!(result["error"].as_str().unwrap().contains(evil));
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn symlink_write() {
        let c = Case::new();
        c.init();
        let real = c.0.join("actual.toml");
        fs::rename(c.config(), &real).unwrap();
        std::os::unix::fs::symlink(&real, c.config()).unwrap();
        c.run("config validate", 0);
        for args in [
            "profiles capture extra",
            "profiles capture current --force",
            "config init --force",
        ] {
            let v = c.run(args, 3);
            let msg = v["error"].as_str().unwrap();
            assert!(msg.contains("--config") && msg.contains("actual.toml"));
            assert!(c.config().is_symlink());
        }
        assert!(!c.0.join("config.toml.bak").exists());
    }
    #[test]
    fn independent_backup() {
        let c = Case::new();
        c.init();
        let old = c.0.join("old");
        fs::hard_link(c.config(), &old).unwrap();
        let before = c.text();
        c.run("config init --force", 0);
        fs::write(old, "changed").unwrap();
        assert_eq!(
            fs::read_to_string(c.0.join("config.toml.bak")).unwrap(),
            before
        );
    }
    #[cfg(unix)]
    #[test]
    fn private_files() {
        use std::os::unix::fs::PermissionsExt;
        let c = Case::new();
        c.init();
        let mode = |p: PathBuf| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(c.config()), 0o600);
        fs::set_permissions(c.config(), fs::Permissions::from_mode(0o400)).unwrap();
        c.run("config init --force", 0);
        assert_eq!(mode(c.config()), 0o400);
        assert_eq!(mode(c.0.join("config.toml.bak")), 0o400);
    }
    #[test]
    fn invalid_journal_read_only() {
        let c = Case::new();
        c.init();
        c.run("profiles apply dp_only", 0);
        let file = c.0.join("Display2MQTT/sim/journal.json");
        let mut j: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        j["data"]["previous"]["outputs"] = serde_json::json!([]);
        for bytes in [
            serde_json::to_vec(&j).unwrap(),
            b"{".to_vec(),
            vec![b' '; 1024 * 1024 + 1],
        ] {
            fs::write(&file, &bytes).unwrap();
            c.run("doctor", 1);
            assert_eq!(fs::read(&file).unwrap(), bytes);
        }
    }
    #[test]
    fn array_comments() {
        let c = Case::new();
        c.init();
        let text = c
            .text()
            .replacen(
                "position = [0, 0]",
                "position = [0, # inside\n 0] # outside",
                1,
            )
            .replacen("off = []", "off = [ # trailing\n]", 1);
        fs::write(c.config(), text).unwrap();
        c.run("config init --force", 0);
        assert!(c.text().contains("# inside") && c.text().contains("# outside"));
        c.run("profiles apply dp_only", 0);
        let v = c.run("profiles capture current --force", 0);
        assert!(v["warnings"].to_string().contains("profiles.current.off"));
        assert!(c.text().contains("# trailing"));
        c.run("config validate", 0);
    }
    #[test]
    fn leftover_stage() {
        let c = Case::new();
        let stage = c.0.join("config.toml.display2mqtt.tmp");
        fs::write(&stage, "pending").unwrap();
        let v = c.run("config init", 3);
        let message = v["error"].as_str().unwrap();
        assert!(message.contains("config.toml.display2mqtt.tmp") && message.contains("writer"));
        assert_eq!(fs::read_to_string(stage).unwrap(), "pending");
    }

    #[test]
    fn inline_array_comments() {
        let c = Case::new();
        c.init();
        let data = c.text()
            + r#"
[profiles.inline]
on = [
  # first output
  { display="dp", primary=true, resolution="1920x1080", refresh="60", position=[0, # origin
  0] },
  # second output
  { display="hdmi", resolution="1920x1080", refresh="60", position=[1920,0] },
]
"#;
        fs::write(c.config(), data).unwrap();
        c.run("profiles capture inline --force", 0);
        for comment in ["# first output", "# second output", "# origin"] {
            assert!(c.text().contains(comment), "{comment}");
        }
        c.run("profiles apply dp_only", 0);
        let v = c.run("profiles capture inline --force", 0);
        assert!(v["warnings"].to_string().contains("profiles.inline.on"));
        assert!(c.text().contains("# first output"));
        c.run("config validate", 0);
    }
}
