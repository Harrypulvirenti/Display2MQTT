use super::*;
use std::{fs, os::unix::fs::PermissionsExt};

// Only the copy process opens the new executable for writing. A concurrent
// fork in the test runner can inherit a writer to the source, never to the
// executable (which would make Linux reject exec with ETXTBSY).
fn install_wrapper(exe: &std::path::Path, script: &str) {
    let source = exe.with_extension("source");
    let next = exe.with_extension("new");
    fs::write(&source, script).unwrap();
    assert!(
        std::process::Command::new("/bin/cp")
            .arg(&source)
            .arg(&next)
            .status()
            .unwrap()
            .success()
    );
    fs::set_permissions(&next, fs::Permissions::from_mode(0o700)).unwrap();
    fs::rename(next, exe).unwrap();
}

struct Harness {
    app: Rc<App>,
    tray: ComponentInstance,
    events: mpsc::Receiver<Event>,
    dir: tempfile::TempDir,
}
impl Harness {
    fn new() -> Self {
        crate::pictures::headless();
        Self::with_platform()
    }
    fn with_platform() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let exe = root.join("sibling");
        let sim = std::env::current_dir()
            .unwrap()
            .join("../../target/debug/display2mqtt");
        std::os::unix::fs::symlink(sim, root.join("sim")).unwrap();
        install_wrapper(
            &exe,
            r#"#!/bin/sh
cd "${0%/*}" || exit 1
export LOCALAPPDATA="$PWD" APPDATA="$PWD"
unset DISPLAY2MQTT_SIM_DESKTOP DISPLAY2MQTT_SIM_FAULT
if [ "$2" = daemon ] && [ "$3" = stop ]; then
    touch stopping
    while [ -e hold-stop ]; do sleep 0.1; done
    exit 1
fi
if [ "$2" = restore ]; then
    echo "$$" >> calls
    if [ -f hang ] && mkdir first 2>/dev/null; then
        while [ -e hang ]; do sleep 0.2; done
        exit 1
    fi
    ./sim "$@"
    code=$?
    echo "$code" >> replies
    exit "$code"
fi
exec ./sim "$@"
"#,
        );
        adapter::run(
            adapter::command(&exe, None, &["config", "init"]),
            1048576,
            10,
            adapter::Deadline::Changing(&|| {}),
        )
        .unwrap();
        let tray = compile(crate::TRAY)
            .unwrap()
            .component("Tray")
            .unwrap()
            .create()
            .unwrap();
        let (app, events) = create(&tray, None, None, exe).unwrap();
        app.state.borrow_mut().profiles.push("dp_only".into());
        app.state.borrow_mut().path = Some(root.join("Display2MQTT/config.toml"));
        app.wire(&tray).unwrap();
        app.update().unwrap();
        Self {
            app,
            tray,
            events,
            dir,
        }
    }
    fn press(&self, id: &str) {
        self.tray
            .invoke("perform", &[view::text(id), view::text("dp_only")])
            .unwrap();
    }
    fn until(&self, seconds: u64, ready: impl Fn() -> bool) {
        let start = Instant::now();
        while !ready() {
            self.app.tick(false);
            assert!(
                start.elapsed() < Duration::from_secs(seconds),
                "{}",
                self.app.message.get()
            );
            if let Ok(e) = self.events.recv_timeout(Duration::from_millis(20)) {
                self.app.event(e).unwrap();
            }
        }
    }
    fn count(&self, name: &str) -> usize {
        fs::read_to_string(self.dir.path().join(name))
            .unwrap_or_default()
            .lines()
            .count()
    }
}
#[test]
fn emergency_withdraws_keep_before_closing_pipe() {
    let h = Harness::new();
    h.read_setup();
    h.press("profile");
    h.until(5, || h.app.prompt.borrow().is_some());
    let pipe = h
        .app
        .prompt
        .borrow()
        .as_ref()
        .unwrap()
        .ticket
        .observe_pipe();
    h.press("extend");
    assert!(h.app.prompt.borrow().is_none());
    let open = pipe();
    h.until(6, || !h.app.busy.get() && !h.app.extending.get());
    assert!(open, "closed stdin before starting extension");
    assert!(!pipe());
    assert_eq!(h.app.message.get(), "All displays are on.");
}
#[test]
fn emergency_retries_after_display_lock() {
    let h = Harness::new();
    h.read_setup();
    h.press("profile");
    h.until(5, || h.app.prompt.borrow().is_some());
    let lock = fs::File::open(h.dir.path().join("Display2MQTT/sim/fixture.lock")).unwrap();
    // The simulator watchdog also takes this lock while the question is open.
    h.until(2, || match lock.try_lock() {
        Ok(()) => true,
        Err(fs::TryLockError::WouldBlock) => false,
        Err(fs::TryLockError::Error(e)) => panic!("{e}"),
    });
    let start = Instant::now();
    h.press("extend");
    h.until(3, || h.count("replies") >= 1);
    let first = fs::read_to_string(h.dir.path().join("replies")).unwrap();
    lock.unlock().unwrap();
    h.until(6, || !h.app.busy.get() && !h.app.extending.get());
    assert!(first.starts_with("9"));
    assert!(h.count("calls") >= 2);
    assert!(start.elapsed() >= Duration::from_millis(500));
    assert_eq!(h.app.message.get(), "All displays are on.");
    let status = adapter::run(
        adapter::command(&h.app.exe, None, &["status"]),
        1048576,
        10,
        adapter::Deadline::ReadOnly,
    )
    .unwrap();
    assert!(
        status["displays"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["active"] == true)
    );
}
#[test]
fn extension_refreshes_while_daemon_stop_is_stuck() {
    let h = Harness::new();
    let mut poll = adapter::Poll::default();
    assert!(poll.due(0, adapter::change_hint(None, &h.app.exe), false));
    h.app.refresh.set(false);
    let hold = h.dir.path().join("hold-stop");
    fs::write(&hold, "").unwrap();
    h.app.state.borrow_mut().running = Some(true);
    h.press("pause");
    h.until(3, || h.dir.path().join("stopping").exists());
    h.press("extend");
    h.until(4, || h.app.message.get() == "All displays are on.");
    h.app.poll(&mut poll, 2);
    h.until(4, || h.app.state.borrow().displays.len() >= 2);
    assert!(
        h.app
            .state
            .borrow()
            .displays
            .iter()
            .all(|d| d["active"] == true)
    );
    assert_eq!(h.tray.get_property("busy").unwrap(), Value::Bool(true));
    assert_eq!(
        h.tray.get_property("extending").unwrap(),
        Value::Bool(false)
    );
    fs::remove_file(hold).unwrap();
    h.until(3, || !h.app.is_busy());
}
#[test]
fn hung_child_allows_another_attempt() {
    let quit = Arc::new(AtomicBool::new(false));
    slint::platform::set_platform(Box::new(ExitPlatform(quit.clone()))).unwrap();
    let h = Harness::with_platform();
    let exit = h.app.clone();
    wire(&h.tray, |_| Ok(()), move || exit.quit()).unwrap();
    let owner = crate::instance::claim(h.dir.path()).unwrap().unwrap();
    let hang = h.dir.path().join("hang");
    fs::write(&hang, "").unwrap();
    h.read_setup();
    h.press("profile");
    h.until(5, || h.app.prompt.borrow().is_some());
    // Exercise the real deadline path without holding the simulator for 15 s.
    let pipe = {
        let mut prompt = h.app.prompt.borrow_mut();
        let ticket = &mut prompt.as_mut().unwrap().ticket;
        ticket.until = Instant::now() + Duration::from_secs(1);
        ticket.observe_pipe()
    };
    let start = Instant::now();
    h.press("extend");
    h.until(2, || h.dir.path().join("first").exists());
    h.press("extend");
    assert_eq!(h.count("calls"), 1);
    h.until(3, || !pipe());
    assert!(h.app.extending.get());
    h.until(12, || !h.app.extending.get());
    assert!(start.elapsed() >= Duration::from_secs(10));
    assert!(h.app.message.get().contains("longer"));
    assert!(
        matches!(h.tray.get_property("quit-label").unwrap(),Value::String(s) if s.contains("still running"))
    );
    h.press("extend");
    h.press("extend");
    h.until(4, || h.app.message.get() == "All displays are on.");
    h.press("extend");
    assert_eq!(h.count("calls"), 2);
    assert!(h.app.is_busy());
    assert_eq!(h.app.message.get(), "All displays are on.");
    thread::scope(|scope| {
        let dir = h.dir.path();
        let sender = scope.spawn(|| crate::instance::request_quit(dir));
        let start = Instant::now();
        while !sender.is_finished() {
            assert!(!owner.quit_request(h.app.is_busy()).unwrap());
            assert!(start.elapsed() < Duration::from_secs(3));
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(sender.join().unwrap().unwrap(), crate::instance::Quit::Busy);
    });
    h.tray.invoke("quit-ui", &[]).unwrap();
    assert!(quit.load(Ordering::Acquire));
    // Only the test releases the indefinitely blocked fixture.
    fs::remove_file(hang).unwrap();
    h.until(3, || !h.app.is_busy());
    assert_eq!(h.app.message.get(), "All displays are on.");
}

struct ExitPlatform(Arc<AtomicBool>);
impl slint::platform::Platform for ExitPlatform {
    fn create_window_adapter(
        &self,
    ) -> std::result::Result<Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> {
        use slint::platform::software_renderer::*;
        Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
    }
    fn new_event_loop_proxy(&self) -> Option<Box<dyn slint::platform::EventLoopProxy>> {
        Some(Box::new(Self(self.0.clone())))
    }
}
impl slint::platform::EventLoopProxy for ExitPlatform {
    fn quit_event_loop(&self) -> std::result::Result<(), slint::EventLoopError> {
        self.0.store(true, Ordering::Release);
        Ok(())
    }
    fn invoke_from_event_loop(
        &self,
        _: Box<dyn FnOnce() + Send>,
    ) -> std::result::Result<(), slint::EventLoopError> {
        unreachable!()
    }
}

#[test]
fn navigation_never_changes_registration() {
    let h = Harness::new();
    h.app.state.borrow_mut().registered = Some(true);
    for page in ["home", "startup-page", "about"] {
        h.press(page);
        assert!(!h.app.is_busy());
        let w = h.app.window().expect("settings page");
        assert_eq!(w.get_property("page").unwrap(), view::text(page));
    }
}

#[test]
fn editor_renames_then_rejects_an_external_edit() {
    let h = Harness::new();
    let read = || crate::status::read(h.app.sibling(), None, None, true);
    h.app.state.replace(read());
    let old = h.app.state.borrow().profiles[0].clone();
    h.app.open("manage").unwrap();
    let w = h.app.window().unwrap();
    let edit = |id: &str, v: &str| {
        w.invoke("perform", &[view::text(id), view::text(v)])
            .unwrap();
    };
    edit("rename", &old);
    edit("name", "Office");
    edit("save", "");
    assert!(h.app.is_busy());
    h.until(6, || !h.app.is_busy());
    let s = read();
    assert!(s.profiles.contains(&old));
    assert!(fs::read_to_string(h.settings()).unwrap().contains("Office"));
    let path = s.path.clone().unwrap();
    h.app.state.replace(s);
    h.app.open("manage").unwrap();
    edit("delete", &old);
    use std::io::Write;
    writeln!(
        fs::OpenOptions::new().append(true).open(path).unwrap(),
        "# edited"
    )
    .unwrap();
    edit("save", "");
    h.until(6, || !h.app.is_busy());
    assert!(read().profiles.contains(&old));
    assert_eq!(
        w.get_property("edit-message").unwrap(),
        view::text(crate::text::CONFLICT)
    );
    edit("reload", "");
    edit("delete", &old);
    edit("save", "");
    h.until(6, || !h.app.is_busy());
    assert!(!read().profiles.contains(&old));
    edit("capture", "");
    edit("name", "Saved");
    edit("save", "");
    h.until(6, || !h.app.is_busy());
    assert!(read().profiles.iter().any(|name| name == "saved"));
    edit("capture", "");
    edit("name", "Saved");
    edit("save", "");
    h.until(6, || !h.app.is_busy());
    assert_eq!(
        w.get_property("edit-message").unwrap(),
        view::text(crate::text::NAME_TAKEN)
    );
}

#[test]
fn password_pipe_and_restart_retry_do_not_repeat_the_write() {
    let h = Harness::new();
    let script=fs::read_to_string(&h.app.exe).unwrap().replace("exec ./sim",r#"
if [ "$4" = config ]; then
    case "$5" in
      test-mqtt)
        [ "$#" = 5 ] && IFS= read -r line && IFS= read -r entry && [ "${#entry}" = 3 ] || exit 2
        echo '{"schema_version":1,"exit_code":0,"reachable":true,"login":true,"subscribe":true,"tls":"verified","publish":"unverified"}'
        exit 0 ;;
      write) echo write >> writes ;;
      set-password)
        [ "$#" = 8 ] && [ "$6" = --device-id=study ] && [ "$7" = --revision ] && [ -n "$8" ] && IFS= read -r entry && [ "${#entry}" = 3 ] || exit 2
        echo set >> stored
        echo '{"schema_version":1,"exit_code":0,"device_id":"study","password_stored":true,"restart_required":true}'
        exit 0 ;;
    esac
elif [ "$4" = daemon ] && [ "$5" = restart ]; then
    echo restart >> restarts
    if [ ! -e retry ]; then touch retry; exit 1; fi
    echo '{"schema_version":1,"exit_code":0,"running":true}'
    exit 0
fi
exec ./sim"#);
    install_wrapper(&h.app.exe, &script);
    h.app
        .state
        .replace(crate::status::read(h.app.sibling(), None, None, true));
    h.app.open("home").unwrap();
    let w = h.app.window().unwrap();
    let edit = |id: &str, v: &str| {
        w.invoke("perform", &[view::text(id), view::text(v)])
            .unwrap();
    };
    edit("device", "study");
    edit("user", "guest");
    edit("replace", "");
    w.window()
        .dispatch_event(slint::platform::WindowEvent::KeyPressed { text: "a b".into() });
    assert_eq!(
        w.get_property("password-state").unwrap(),
        view::text(crate::text::ENTERED)
    );
    edit("test", "");
    // Looking at the log during a probe must not swap the form with the profiles editor.
    h.click("log", "");
    h.click("manage", "");
    h.until(6, || !h.app.is_busy());
    assert_eq!(w.get_property("edit-mode").unwrap(), view::text("manage"));
    h.click("home", "");
    assert_eq!(w.get_property("tested").unwrap(), Value::Bool(true));
    assert_eq!(h.count("writes"), 0);
    edit("save", "");
    h.until(6, || !h.app.is_busy());
    assert_eq!(w.get_property("edit-state").unwrap(), view::text("retry"));
    for (stored, expected) in [(true, "Saved"), (false, "Not set")] {
        let mut s = h.app.state.borrow().clone();
        let crate::status::Settings::Loaded(doc) = &mut s.settings else {
            panic!()
        };
        std::sync::Arc::make_mut(doc)["password_stored"] = stored.into();
        h.app.event(Event::Read(Box::new(s))).unwrap();
        assert_eq!(
            w.get_property("password-state").unwrap(),
            view::text(expected)
        );
    }
    edit("retry", "");
    h.until(6, || !h.app.is_busy());
    assert_eq!(
        (h.count("writes"), h.count("stored"), h.count("restarts")),
        (1, 1, 2)
    );
    assert_eq!(h.app.message.get(), crate::text::SAVED);
    edit("allow", "dp_only");
    edit("save", "");
    h.until(6, || !h.app.is_busy());
    assert_eq!(w.get_property("edit-state").unwrap(), view::text("confirm"));
    edit("confirm", "");
    h.until(6, || !h.app.is_busy());
    // Changing permissions while paused must not start another process.
    assert_eq!(h.count("restarts"), 2);
    assert_eq!(h.app.message.get(), crate::text::SAVED);
}

#[test]
fn close_discards_late_probe_even_after_reopening() {
    let h = Harness::new();
    h.app
        .state
        .replace(crate::status::read(h.app.sibling(), None, None, true));
    h.app.open("home").unwrap();
    h.click("host", "");
    h.click("test", "");
    h.until(6, || !h.app.is_busy());
    assert_eq!(
        h.app.window().unwrap().get_property("probe-error").unwrap(),
        view::text(crate::text::CHECK_HOST)
    );
    let w = h.app.window().unwrap();
    for (id, v) in [
        ("user", "guest"),
        ("replace", ""),
        ("host", ""),
        ("key", "fixture"),
        ("test", ""),
    ] {
        h.click(id, v);
    }
    assert!(h.app.is_busy());
    w.window()
        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
    drop(w);
    h.app.open("home").unwrap();
    h.until(6, || !h.app.is_busy());
    let new = h.app.window().unwrap();
    assert_eq!(new.get_property("replacing").unwrap(), Value::Bool(false));
    assert_eq!(new.get_property("edit-message").unwrap(), view::text(""));
}

#[test]
fn capture_changed_before_read_or_restart() {
    crate::pictures::headless();
    for change_before_read in [true, false] {
        let h = Harness::with_platform();
        h.read_setup();
        h.app.open("manage").unwrap();
        h.click("capture", "");
        h.click("name", "Saved");
        let script = fs::read_to_string(&h.app.exe).unwrap().replace(
            "exec ./sim",
            r#"
if [ "$5" = capture ]; then
    ./sim "$@" || exit 1
    if [ -f early ]; then echo '# later edit' >> "$3"; fi
    exit 0
fi
if [ "$4" = daemon ] && [ "$5" = status ]; then
    echo check >> checks
    echo '# later edit' >> "$3"
    printf '{"schema_version":1,"exit_code":0,"running":true,"config_path":"%s"}' "$3"
    exit 0
fi
if [ "$5" = restart ]; then echo unexpected >> restarts; exit 1; fi
exec ./sim"#,
        );
        if change_before_read {
            fs::write(h.dir.path().join("early"), "").unwrap();
        }
        install_wrapper(&h.app.exe, &script);
        h.step("save");
        assert_eq!(
            h.app.message.get(),
            "Layout saved. Settings changed afterwards."
        );
        assert_eq!(h.app.state.borrow().label("saved"), "Saved");
        assert_eq!(
            h.app.window().unwrap().get_property("edit-mode").unwrap(),
            view::text("manage")
        );
        assert_eq!(h.count("checks"), usize::from(!change_before_read));
        assert_eq!(h.count("restarts"), 0);
    }
}
#[test]
fn review_stale_switch() {
    let h = Harness::new();
    let script = fs::read_to_string(&h.app.exe).unwrap().replace(
        "exec ./sim",
        r#"
if [ "$2" = daemon ] && [ "$3" = status ]; then
    printf '{"schema_version":1,"exit_code":0,"running":true,"started":true,"connected":false,"config_path":"%s/Display2MQTT/config.toml","config_revision":"unchanged"}' "$PWD"
    exit 0
fi
if [ "$5" = apply ]; then echo switch >> switches; fi
exec ./sim"#,
    );
    install_wrapper(&h.app.exe, &script);
    h.read_setup();
    assert_eq!(
        h.app.state.borrow().config_revision.as_deref(),
        Some("unchanged")
    );
    fs::write(
        h.settings(),
        fs::read_to_string(h.settings())
            .unwrap()
            .replace("DisplayPort only", "Desk"),
    )
    .unwrap();
    h.app.refresh.set(false);
    h.press("profile");
    h.until(5, || !h.app.busy.get() || h.app.prompt.borrow().is_some());
    assert!(h.app.prompt.borrow().is_none());
    assert_eq!(
        h.app.message.get(),
        "Settings changed, so choose the layout again."
    );
    h.app.poll(&mut adapter::Poll::default(), 100);
    h.until(5, || !h.app.refreshing.get());
    assert_eq!(h.app.state.borrow().label("dp_only"), "Desk");
    assert_eq!(h.count("switches"), 1);
}
#[test]
fn capture_restart_retry_refuses_newer_settings() {
    let h = Harness::new();
    let snapshot = crate::status::read(h.app.sibling(), None, None, true);
    let mut e = Editor::new(&snapshot).unwrap();
    e.edit("capture", "");
    e.edit("name", "Saved");
    let script = fs::read_to_string(&h.app.exe).unwrap().replace(
        "exec ./sim",
        r#"
if [ "$4" = daemon ]; then
    if [ "$5" = status ]; then
        printf '{"schema_version":1,"exit_code":0,"running":true,"config_path":"%s"}' "$3"
        exit 0
    fi
    echo restart >> restarts
    exit 1
fi
exec ./sim"#,
    );
    install_wrapper(&h.app.exe, &script);
    let execute =
        |e: &mut Editor, id| apply_edit(e, id, &h.app.exe, &h.app.events, &h.app.cancelled);
    assert!(execute(&mut e, "save").is_err());
    assert_eq!(h.count("restarts"), 1);
    use std::io::Write;
    writeln!(
        fs::OpenOptions::new().append(true).open(&e.path).unwrap(),
        "# changed"
    )
    .unwrap();
    assert_eq!(execute(&mut e, "retry"), Err(crate::text::CONFLICT));
    assert_eq!(h.count("restarts"), 1);
}

#[test]
fn reopened_home_explains_missing_password_from_settings() {
    let h = Harness::new();
    h.app.open("home").unwrap();
    h.app
        .window()
        .unwrap()
        .window()
        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
    let mut s = crate::status::read(h.app.sibling(), None, None, true);
    s.mqtt = true;
    let crate::status::Settings::Loaded(doc) = &mut s.settings else {
        panic!()
    };
    let d = std::sync::Arc::make_mut(doc);
    d["effective_mqtt"] = serde_json::json!({"username":"guest","device_id":"study"});
    d["settings"]["mqtt"] = d["effective_mqtt"].clone();
    d["password_stored"] = false.into();
    h.app.state.replace(s);
    h.app.open("home").unwrap();
    let w = h.app.window().unwrap();
    assert_eq!(
        w.get_property("password-state").unwrap(),
        view::text("No password is stored. Enter it again to connect.")
    );
    h.click("replace", "");
    assert_eq!(w.get_property("replacing").unwrap(), Value::Bool(true));
    assert_eq!(
        w.get_property("password-state").unwrap(),
        view::text(crate::text::TYPE_PASSWORD)
    );
}

#[test]
fn password_paste_shortcuts_read_only_on_request() {
    use slint::platform::{Key, WindowEvent};
    let h = Harness::new();
    h.app
        .state
        .replace(crate::status::read(h.app.sibling(), None, None, true));
    h.app.open("home").unwrap();
    let w = h.app.window().unwrap();
    let chord = |modifier: Key, key: slint::SharedString| {
        let window = w.window();
        window.dispatch_event(WindowEvent::KeyPressed {
            text: modifier.into(),
        });
        window.dispatch_event(WindowEvent::KeyPressed { text: key.clone() });
        window.dispatch_event(WindowEvent::KeyReleased { text: key });
        window.dispatch_event(WindowEvent::KeyReleased {
            text: modifier.into(),
        });
    };
    for (modifier, key) in [(Key::Control, "v".into()), (Key::Shift, Key::Insert.into())] {
        h.click("replace", "");
        h.app
            .clipboard
            .set(Some(zeroize::Zeroizing::new("synthetic".into())));
        chord(modifier, key);
        assert!(h.app.clipboard.take().is_none());
        assert_eq!(
            w.get_property("password-state").unwrap(),
            view::text(crate::text::ENTERED)
        );
        h.app
            .clipboard
            .set(Some(zeroize::Zeroizing::new("untouched".into())));
        chord(Key::Control, "c".into());
        chord(Key::Control, "x".into());
        assert!(h.app.clipboard.take().is_some());
        assert_eq!(
            w.get_property("password-state").unwrap(),
            view::text(crate::text::ENTERED)
        );
        h.app
            .clipboard
            .set(Some(zeroize::Zeroizing::new("one\ntwo".into())));
        chord(Key::Control, "v".into());
        assert_eq!(
            w.get_property("edit-message").unwrap(),
            view::text(crate::text::SINGLE_LINE)
        );
        h.click("keep", "");
    }
}

impl Harness {
    fn settings(&self) -> PathBuf {
        self.dir.path().join("Display2MQTT/config.toml")
    }
    fn read_setup(&self) {
        let s = crate::status::read(self.app.sibling(), None, None, true);
        self.app.event(Event::Read(Box::new(s))).unwrap()
    }
    fn stage(&self, expected: &str) {
        let w = self.app.window().unwrap();
        assert_eq!(w.get_property("stage").unwrap(), view::text(expected));
    }
    fn click(&self, id: &str, value: &str) {
        self.app
            .window()
            .unwrap()
            .invoke("perform", &[view::text(id), view::text(value)])
            .unwrap();
    }
    fn step(&self, id: &str) {
        self.click(id, "");
        self.until(8, || !self.app.is_busy());
    }
}

#[test]
fn setup_save_notice_survives_page_changes() {
    let h = Harness::new();
    h.read_setup();
    h.app.open("settings").unwrap();
    let w = h.app.window().unwrap();
    for (from, to, mode) in [
        (Stage::Create, "profiles", "init"),
        (Stage::Broker, "access", "home"),
        (Stage::Access, "startup", "home"),
    ] {
        h.app.state.borrow_mut().mqtt = mode == "home";
        // An older daemon revision also requests a restart on the Access form.
        h.app.state.borrow_mut().started = mode == "home";
        for warning in [true, false] {
            h.app.go(from).unwrap();
            let mut editor = Editor::new(&h.app.state.borrow()).unwrap();
            editor.mode = mode;
            editor.warning = warning;
            h.app
                .event(Event::Edited(
                    h.app.window_generation.get(),
                    Box::new(editor),
                    true,
                    None,
                ))
                .unwrap();
            h.stage(to);
            h.app.update().unwrap();
            assert_eq!(
                w.get_property("has-action").unwrap(),
                Value::Bool(warning),
                "{to}"
            );
            let saved = view::text(crate::text::SAVED_WARNING);
            assert_eq!(w.get_property("message").unwrap() == saved, warning, "{to}");
            if to == "access" {
                assert_eq!(w.get_property("restart-needed").unwrap(), Value::Bool(true));
                assert_eq!(w.get_property("edit-message").unwrap() == saved, warning);
            }
        }
    }
}

#[test]
fn save_warning_follows_an_existing_startup_error() {
    let h = Harness::new();
    h.read_setup();
    h.app.state.borrow_mut().warning = crate::text::STARTUP_FAILED;
    h.app
        .go_with_message(Stage::Access, crate::text::SAVED_WARNING)
        .unwrap();
    let w = h.app.window().unwrap();
    let both = view::text(&format!(
        "{} {}",
        crate::text::STARTUP_FAILED,
        crate::text::SAVED_WARNING
    ));
    assert_eq!(w.get_property("message").unwrap(), both);
    let mut snapshot = h.app.state.borrow().clone();
    snapshot.mqtt = true;
    snapshot.started = true;
    snapshot.warning = crate::text::STARTUP_FAILED;
    h.app
        .event(Event::Read(Box::new(snapshot.clone())))
        .unwrap();
    assert_eq!(w.get_property("message").unwrap(), both);
    assert_eq!(w.get_property("edit-message").unwrap(), both);
    snapshot.settings = Settings::Unavailable;
    snapshot.warning = crate::text::CONFIG_IO;
    h.app.event(Event::Read(Box::new(snapshot))).unwrap();
    assert_eq!(
        w.get_property("message").unwrap(),
        view::text(crate::text::CONFIG_IO)
    );
}

#[test]
fn save_warning_expires_with_the_window_or_panel() {
    let h = Harness::new();
    h.read_setup();
    for page in ["home", "panel"] {
        h.app.open(page).unwrap();
        h.app.message.set(crate::text::SAVED_WARNING);
        h.app.update().unwrap();
        let w = h.app.window().unwrap();
        assert_eq!(
            w.get_property("message").unwrap(),
            view::text(crate::text::SAVED_WARNING)
        );
        w.window()
            .dispatch_event(slint::platform::WindowEvent::CloseRequested);
        h.app.open(page).unwrap();
        assert_ne!(
            h.app.window().unwrap().get_property("message").unwrap(),
            view::text(crate::text::SAVED_WARNING),
            "{page}"
        );
    }
}

#[test]
fn window_callback_navigates_every_page_and_setup_stage() {
    let h = Harness::new();
    open_first_broker(&h);
    h.step("test");
    h.step("save");
    h.stage("access");
    h.step("leave");

    // The compact panel and full window are separate component instances.
    h.press("panel");
    assert_eq!(
        h.app.window().unwrap().get_property("compact").unwrap(),
        Value::Bool(true)
    );
    h.step("settings");
    let window = h.app.window().unwrap();
    assert_eq!(window.get_property("compact").unwrap(), Value::Bool(false));
    for page in [
        "home",
        "startup-page",
        "log",
        "about",
        "settings",
        "manage",
        "settings",
    ] {
        h.step(page);
        assert_eq!(window.get_property("page").unwrap(), view::text(page));
    }
    h.step("setup");
    h.stage("displays");
    for stage in ["profiles", "broker", "access", "startup", "ready"] {
        h.step("next");
        h.stage(stage);
    }
    for stage in ["startup", "access", "broker", "profiles", "displays"] {
        h.step("previous");
        h.stage(stage);
    }
    h.step("leave");
    h.stage("");
}

#[test]
fn setup_only_on_missing_then_save_connect_try_rename_and_skip() {
    let h = Harness::new();
    fs::remove_file(h.settings()).unwrap();
    h.app.open("settings").unwrap();
    h.read_setup();
    h.stage("displays");
    assert!(!h.settings().exists());
    h.step("next");
    h.stage("profiles");
    let file = fs::read_to_string(h.settings()).unwrap();
    assert!(!file.contains("[mqtt") && !file.contains("unattended = true"));
    assert_eq!(
        h.app.state.borrow().profiles,
        ["current", "dp_only", "hdmi_only"]
    );
    h.step("previous");
    h.stage("displays");
    h.step("next");
    assert_eq!(fs::read_to_string(h.settings()).unwrap(), file);
    h.click("profile", "dp_only");
    h.until(6, || h.app.prompt.borrow().is_some());
    assert_eq!(
        h.app
            .prompt
            .borrow()
            .as_ref()
            .unwrap()
            .window
            .get_property("profile")
            .unwrap(),
        view::text("DisplayPort only")
    );
    h.app.answer(false);
    h.until(8, || !h.app.is_busy());
    h.click("rename", "dp_only");
    h.click("name", "Desk");
    h.step("save");
    h.stage("profiles");
    assert!(
        h.app
            .state
            .borrow()
            .profiles
            .contains(&"dp_only".to_string())
    );
    assert!(fs::read_to_string(h.settings()).unwrap().contains("Desk"));
    h.step("next");
    h.stage("broker");
    h.step("leave");
    h.stage("");
    h.step("connect");
    h.stage("broker");
    h.step("skip");
    h.stage("ready");
    assert!(!h.app.state.borrow().mqtt);
    h.step("previous");
    h.stage("broker");
    h.step("skip");
    h.step("leave");
    h.stage("");
}

#[test]
fn setup_preserves_existing_and_racing_files() {
    let h = Harness::new();
    let file = fs::read(h.settings()).unwrap();
    h.app.open("settings").unwrap();
    h.read_setup();
    h.stage("");
    h.step("setup");
    h.stage("displays");
    h.step("next");
    h.stage("profiles");
    h.step("leave");
    assert_eq!(fs::read(h.settings()).unwrap(), file);
    h.app
        .window()
        .unwrap()
        .window()
        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
    fs::remove_file(h.settings()).unwrap();
    h.read_setup();
    h.app.open("settings").unwrap();
    h.stage("displays");
    // The automatic launch was based on an old missing-file snapshot.
    fs::write(h.settings(), &file).unwrap();
    h.read_setup();
    h.stage("");
    fs::remove_file(h.settings()).unwrap();
    h.read_setup();
    h.step("setup");
    h.stage("displays");
    // A competing file arrives after preview, immediately before config write.
    fs::write(h.dir.path().join("competing"), &file).unwrap();
    let script = fs::read_to_string(&h.app.exe).unwrap().replace(
        "exec ./sim",
        r#"
if [ "$4" = config ] && [ "$5" = write ]; then
    cp competing "$3" || exit 1
fi
exec ./sim"#,
    );
    install_wrapper(&h.app.exe, &script);
    h.step("next");
    assert_eq!(fs::read(h.settings()).unwrap(), file);
    assert_eq!(h.app.message.get(), crate::text::CONFLICT);
}

fn open_first_broker(h: &Harness) {
    let script=fs::read_to_string(&h.app.exe).unwrap().replace("exec ./sim",r#"
case "$5" in
    test-mqtt)
        IFS= read -r request && [ -n "$request" ] || exit 2
        echo '{"schema_version":1,"exit_code":0,"reachable":true,"login":true,"subscribe":true,"tls":"verified","publish":"unverified"}'; exit 0 ;;
    read) if [ -f fail-read ]; then exit 1; fi ;;
    clear-password|write) echo "$5" >> changes ;;
    restart) echo '{"schema_version":1,"exit_code":0,"running":true}'; exit 0 ;;
esac
exec ./sim"#);
    install_wrapper(&h.app.exe, &script);
    h.read_setup();
    h.app.open("settings").unwrap();
    h.step("connect");
    h.stage("broker");
}

#[test]
fn first_broker_stub_requires_input() {
    let h = Harness::new();
    open_first_broker(&h);
    let status = adapter::command(&h.app.exe, Some(&h.settings()), &["config", "test-mqtt"])
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(2));
}

#[test]
fn first_broker_replaces_the_script_even_with_an_old_writer() {
    use std::os::unix::fs::MetadataExt;
    let h = Harness::new();
    let writer = fs::OpenOptions::new().write(true).open(&h.app.exe).unwrap();
    open_first_broker(&h);
    assert_ne!(
        writer.metadata().unwrap().ino(),
        fs::metadata(&h.app.exe).unwrap().ino()
    );
}

fn first_broker_with_grants() -> (Harness, String) {
    let h = Harness::new();
    let file = fs::read_to_string(h.settings())
        .unwrap()
        .replace("unattended = false", "unattended = true");
    fs::write(h.settings(), &file).unwrap();
    open_first_broker(&h);
    (h, file)
}

#[test]
fn first_broker_failed_checks_cannot_authorize_grants() {
    let (h, file) = first_broker_with_grants();
    let w = h.app.window().unwrap();
    let hidden = h.dir.path().join("hidden");
    fs::rename(&h.app.exe, &hidden).unwrap();
    h.step("test");
    fs::rename(&hidden, &h.app.exe).unwrap();
    assert_eq!(
        w.get_property("probe-error").unwrap(),
        view::text(crate::text::MISSING_EXE)
    );
    h.step("save");
    assert_eq!(
        w.get_property("edit-message").unwrap(),
        view::text(crate::text::TEST_FIRST)
    );
    h.step("confirm");
    assert_eq!(h.count("changes"), 0);

    h.step("test");
    assert_eq!(w.get_property("tested").unwrap(), Value::Bool(true));
    let fail = h.dir.path().join("fail-read");
    fs::write(&fail, "").unwrap();
    h.step("save");
    fs::remove_file(fail).unwrap();
    assert_eq!(w.get_property("edit-state").unwrap(), view::text("normal"));
    assert_eq!(
        w.get_property("edit-message").unwrap(),
        view::text(adapter::INVALID)
    );
    h.step("confirm");
    assert_eq!(h.count("changes"), 0);
    assert_eq!(fs::read_to_string(h.settings()).unwrap(), file);
}

#[test]
fn first_broker_names_grants_before_clearing_and_cancel_keeps_everything() {
    let (h, file) = first_broker_with_grants();
    h.step("test");
    let w = h.app.window().unwrap();
    assert_eq!(
        w.get_property("tested").unwrap(),
        Value::Bool(true),
        "{:?}",
        w.get_property("probe-error")
    );
    h.step("save");
    assert_eq!(h.count("changes"), 0);
    assert_eq!(
        w.get_property("edit-state").unwrap(),
        view::text("confirm"),
        "{:?}",
        w.get_property("edit-message")
    );
    let Value::String(message) = w.get_property("edit-message").unwrap() else {
        panic!()
    };
    for name in ["All displays", "HDMI only", "DisplayPort only"] {
        assert!(message.contains(name), "{message}");
    }
    h.step("cancel");
    assert_eq!(fs::read_to_string(h.settings()).unwrap(), file);
    assert_eq!(h.count("changes"), 0);
    h.step("save");
    h.step("confirm");
    h.stage("access");
    assert_eq!(
        fs::read_to_string(h.dir.path().join("changes")).unwrap(),
        "write\n"
    );
}

fn first_save(script: &str) -> Harness {
    let h = Harness::new();
    fs::remove_file(h.settings()).unwrap();
    h.app.open("settings").unwrap();
    h.read_setup();
    let wrapper = fs::read_to_string(&h.app.exe).unwrap().replace(
        "exec ./sim",
        &format!(
            r#"
if [ "$5" = init ]; then touch preview; fi
if [ "$4" = displays ] && [ -f preview ]; then
    {script}
fi
if [ "$5" = write ]; then touch attempted; fi
exec ./sim"#
        ),
    );
    install_wrapper(&h.app.exe, &wrapper);
    h.click("next", "");
    h
}

#[test]
fn changed_outputs_after_preview_refuse_first_write() {
    let h = first_save(r#"echo '{"schema_version":1,"exit_code":0,"displays":[]}'; exit 0"#);
    h.until(8, || !h.app.is_busy());
    assert_eq!(h.app.message.get(), crate::text::DISPLAYS_CHANGED);
    assert!(!h.dir.path().join("attempted").exists());
    assert!(!h.settings().exists());
    h.stage("displays");
}

#[test]
fn closing_during_first_save_cancels_before_write() {
    let h = first_save("touch checking; while [ -e checking ]; do sleep 0.05; done");
    let checking = h.dir.path().join("checking");
    h.until(8, || checking.exists() || !h.app.is_busy());
    h.app
        .window()
        .unwrap()
        .window()
        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
    fs::remove_file(checking).unwrap();
    h.until(8, || !h.app.is_busy());
    assert!(!h.dir.path().join("attempted").exists());
    assert!(!h.settings().exists());
    assert!(h.app.window().is_none());
    h.app.open("settings").unwrap();
    h.stage("displays");
}

#[test]
fn setup_access_starts_off_and_startup_requires_broker() {
    let h = Harness::new();
    open_first_broker(&h);
    h.step("test");
    h.step("save");
    h.stage("access");
    h.step("leave");
    h.app.state.borrow_mut().running = Some(false);
    h.app.state.borrow_mut().registered = Some(false);
    h.step("connect");
    h.stage("");
    h.step("setup");
    h.step("next");
    h.step("next");
    h.step("next");
    h.stage("access");
    let before = fs::read_to_string(h.settings()).unwrap();
    assert!(!before.contains("unattended = true"));
    h.step("previous");
    h.stage("broker");
    h.step("next");
    h.stage("access");
    assert_eq!(before, fs::read_to_string(h.settings()).unwrap());
    h.click("allow", "dp_only");
    h.step("save");
    assert_eq!(
        h.app.window().unwrap().get_property("edit-state").unwrap(),
        view::text("confirm")
    );
    h.step("confirm");
    h.stage("startup");
    assert!(
        fs::read_to_string(h.settings())
            .unwrap()
            .contains("unattended = true")
    );
    h.app.state.borrow_mut().registered = Some(false);
    h.app
        .event(Event::Done(Action::Startup(true), Ok("")))
        .unwrap();
    h.step("next");
    h.stage("ready");
    assert_eq!(
        h.app
            .window()
            .unwrap()
            .get_property("shared-count")
            .unwrap(),
        Value::Number(1.)
    );
    assert_eq!(
        h.app.window().unwrap().get_property("registered").unwrap(),
        Value::Bool(true)
    );
    h.step("previous");
    h.stage("startup");
}

#[test]
fn capture_read_failure_offers_reload_without_recapture() {
    let h = Harness::new();
    let snapshot = crate::status::read(h.app.sibling(), None, None, true);
    let mut e = Editor::new(&snapshot).unwrap();
    e.edit("capture", "");
    e.edit("name", "Saved");
    let script = fs::read_to_string(&h.app.exe).unwrap().replace(
        "exec ./sim",
        r#"
if [ "$5" = capture ]; then echo capture >> captures; fi
if [ "$5" = read ] && [ -f captures ]; then exit 1; fi
exec ./sim"#,
    );
    install_wrapper(&h.app.exe, &script);
    let err = apply_edit(&mut e, "save", &h.app.exe, &h.app.events, &h.app.cancelled).unwrap_err();
    e.failed(err);
    assert!(
        e.message.contains("Layout saved")
            && e.message.contains("Reload")
            && e.message.contains("restart"),
        "{}",
        e.message
    );
    assert!(e.conflict);
    assert!(e.run("save", |_, _| panic!()).is_err());
    assert_eq!(h.count("captures"), 1);
    assert!(fs::read_to_string(h.settings()).unwrap().contains("Saved"));
}

#[test]
fn connection_copy_and_password_feedback() {
    let h = Harness::new();
    let mut s = crate::status::read(h.app.sibling(), None, None, true);
    s.mqtt = true;
    let crate::status::Settings::Loaded(doc) = &mut s.settings else {
        panic!()
    };
    let d = std::sync::Arc::make_mut(doc);
    d["effective_mqtt"] = serde_json::json!({"host":"example","device_id":"study","topic_prefix":"floor/desk","port":8883,"tls":true,"discovery":{"enabled":true}});
    d["settings"]["mqtt"] = d["effective_mqtt"].clone();
    d["password_stored"] = true.into();
    h.app.state.replace(s);
    h.app.open("home").unwrap();
    let w = h.app.window().unwrap();
    let status = |expected: &str| {
        assert_eq!(
            w.get_property("password-state").unwrap(),
            view::text(expected)
        )
    };
    status("Saved");
    let refresh = |stored: bool| {
        let mut s = h.app.state.borrow().clone();
        let crate::status::Settings::Loaded(doc) = &mut s.settings else {
            panic!()
        };
        std::sync::Arc::make_mut(doc)["password_stored"] = stored.into();
        h.app.event(Event::Read(Box::new(s))).unwrap();
    };
    h.click("discovery", "integration");
    refresh(false);
    status("Not set");
    assert_eq!(w.get_property("discovery").unwrap(), Value::Bool(false));
    refresh(true);
    status("Saved");
    h.click("discovery", "mqtt");
    assert_eq!(w.get_property("discovery").unwrap(), Value::Bool(true));
    h.click("remove", "");
    refresh(false);
    status("Will be removed when you save");
    h.click("device", "new-id");
    h.click("replace", "");
    h.click("key", "synthetic");
    refresh(true);
    status("Entered, not saved");
    for (field, expected, notice) in [
        ("copy-device", "new-id", "Device ID copied."),
        ("copy-prefix", "floor/desk", "Topic prefix copied."),
    ] {
        h.click(field, "");
        assert!(
            h.app
                .clipboard
                .take()
                .is_some_and(|s| s.as_str() == expected)
        );
        assert_eq!(w.get_property("copy-message").unwrap(), view::text(notice));
        status("Entered, not saved");
    }
    h.click("port", "8884");
    status("Password cleared. Enter it again.");
}

#[test]
fn connection_failed_copy_does_not_claim_success() {
    let h = Harness::new();
    open_first_broker(&h);
    h.app.clipboard_busy.set(true);
    h.click("copy-device", "");
    assert_eq!(
        h.app
            .window()
            .unwrap()
            .get_property("copy-message")
            .unwrap(),
        view::text("Couldn’t copy. Try again.")
    );
    assert!(h.app.clipboard.take().is_none());
}

#[test]
fn connection_fallback_sends_once_only_after_port_is_settled() {
    crate::pictures::headless();
    for typed in [false, true] {
        let h = Harness::with_platform();
        open_first_broker(&h);
        let script=fs::read_to_string(&h.app.exe).unwrap().replace("    test-mqtt)",r#"    test-mqtt)
        echo probe >> probes
        IFS= read -r request || exit 2
        case "$request" in
          *'"tls":true'*) echo '{"schema_version":1,"exit_code":3,"code":"tls_failed"}'; exit 3 ;;
          *'"tls":false'*) echo '{"schema_version":1,"exit_code":0,"reachable":true,"login":true,"subscribe":true,"tls":"disabled","publish":"unverified"}'; exit 0 ;;
        esac
        exit 2 ;;
    unused)"#);
        install_wrapper(&h.app.exe, &script);
        let w = h.app.window().unwrap();
        h.step("plain");
        assert_eq!(h.count("probes"), 0);
        if typed {
            h.click("port", "8884");
        }
        h.step("test");
        assert_eq!(w.get_property("edit-state").unwrap(), view::text("failed"));
        h.step("plain");
        if typed {
            assert_eq!(h.count("probes"), 1);
            h.step("cancel-port");
            h.step("plain");
            assert_eq!(h.count("probes"), 1);
            h.step("usual");
        }
        assert_eq!(h.count("probes"), 2);
        assert_eq!(w.get_property("port").unwrap(), view::text("1883"));
        assert_eq!(w.get_property("tested").unwrap(), Value::Bool(true));
    }
}

#[test]
fn connection_choice_round_trip_without_probe_or_password() {
    let h = Harness::new();
    let mut settings = fs::read_to_string(h.settings()).unwrap();
    settings.push_str("\n[mqtt]\nhost='broker.example'\nusername='guest'\ndevice_id='study'\ntopic_prefix='floor/desk'\n[mqtt.discovery]\nenabled=true\n");
    fs::write(h.settings(), settings).unwrap();
    let script=fs::read_to_string(&h.app.exe).unwrap().replace("exec ./sim",r#"
case "$5" in
    status) if [ "$4" = daemon ]; then
        printf '{"schema_version":1,"exit_code":0,"running":true,"config_path":"%s"}\n' "$3"; exit 0
    fi ;;
    test-mqtt|clear-password|set-password) echo unexpected >> calls; exit 2 ;;
    write) echo write >> writes ;;
    restart) echo restart >> restarts; echo '{"schema_version":1,"exit_code":0,"running":true}'; exit 0 ;;
esac
exec ./sim"#);
    install_wrapper(&h.app.exe, &script);
    h.read_setup();
    h.app.open("home").unwrap();
    let w = h.app.window().unwrap();
    for (choice, enabled) in [("integration", false), ("mqtt", true)] {
        assert_eq!(w.get_property("discovery").unwrap(), Value::Bool(!enabled));
        h.click("discovery", choice);
        h.step("save");
        assert_eq!(h.count("calls"), 0);
        let state = h.app.state.borrow();
        let crate::status::Settings::Loaded(doc) = &state.settings else {
            panic!()
        };
        assert_eq!(doc["effective_mqtt"]["discovery"]["enabled"], enabled);
        assert_eq!(doc["effective_mqtt"]["topic_prefix"], "floor/desk");
    }
    assert_eq!(h.count("writes"), 2);
    assert_eq!(h.count("restarts"), 2);
}

#[test]
fn connection_review_saved_plaintext_is_specific_to_one_address() {
    crate::pictures::headless();
    for port in [None, Some("8884")] {
        let h = Harness::with_platform();
        let mut settings = fs::read_to_string(h.settings()).unwrap();
        settings.push_str("\n[mqtt]\nhost='a.example'\ndevice_id='study'\ntls=false\n");
        if let Some(p) = port {
            settings.push_str(&format!("port={p}\n"));
        }
        fs::write(h.settings(), settings).unwrap();
        h.read_setup();
        h.app.open("home").unwrap();
        let w = h.app.window().unwrap();
        h.click("host", "a.example");
        assert_eq!(w.get_property("encrypted").unwrap(), Value::Bool(false));
        h.click("host", "b.example");
        assert_eq!(w.get_property("encrypted").unwrap(), Value::Bool(true));
        assert_eq!(
            w.get_property("port").unwrap(),
            view::text(port.unwrap_or("8883"))
        );
    }
}

#[test]
fn connection_review_copy_ends_with_the_edit() {
    let h = Harness::new();
    h.read_setup();
    h.app.open("home").unwrap();
    let w = h.app.window().unwrap();
    for action in ["discard", "reload", "device"] {
        h.click("device", "unsaved");
        h.click("copy-device", "");
        assert_eq!(
            w.get_property("copy-state").unwrap(),
            view::text("copy-device")
        );
        h.click(action, "different");
        assert_eq!(
            w.get_property("copy-message").unwrap(),
            view::text(""),
            "{action}"
        );
    }
}

#[test]
fn product_icon_is_reused_on_refresh() {
    let h = Harness::new();
    h.read_setup();
    h.app.open("home").unwrap();
    let main = h.app.window().unwrap();
    let refresh = || {
        h.app.update().unwrap();
        let Value::Image(icon) = main.get_property("observed-icon").unwrap() else {
            panic!("missing main window icon");
        };
        icon
    };
    assert_eq!(refresh(), refresh());
}

#[test]
fn product_icon_on_all_three_windows() {
    let h = Harness::new();
    h.read_setup();
    h.app.open("home").unwrap();
    let main = h.app.window().unwrap();
    let notice = notice("Example").unwrap();
    h.press("profile");
    h.until(5, || h.app.prompt.borrow().is_some());
    let question = h
        .app
        .prompt
        .borrow()
        .as_ref()
        .unwrap()
        .window
        .clone_strong();
    h.app.answer(false);
    h.until(6, || !h.app.busy.get());
    let expected = slint::Image::load_from_svg_data(include_bytes!("icon.svg"))
        .unwrap()
        .to_rgba8()
        .unwrap();
    for (name, window) in [("main", main), ("question", question), ("notice", notice)] {
        let Value::Image(icon) = window.get_property("observed-icon").unwrap() else {
            panic!("missing {name} icon");
        };
        assert!(
            icon.to_rgba8()
                .is_some_and(|p| p.as_bytes() == expected.as_bytes()),
            "{name}"
        );
    }
}
