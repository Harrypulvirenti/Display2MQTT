use crate::{compile, notice};
use slint::{ComponentHandle, SharedString};
use slint_interpreter::{ComponentDefinition, ComponentInstance, Value};
use std::cell::{Cell, RefCell};
use std::time::SystemTime;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Desktop {
    definition: ComponentDefinition,
    // Slint holds a strong reference while visible. Closing drops the window.
    window: RefCell<Option<slint::Weak<ComponentInstance>>>,
    warning: Cell<&'static str>,
}

impl Desktop {
    #[cfg(test)]
    fn open(&self, about: bool) -> Result<()> {
        self.show(about, false, |_| Ok(()))
    }
    #[cfg(any(test, windows))]
    fn show(
        &self,
        about: bool,
        compact: bool,
        on_create: impl FnOnce(&ComponentInstance) -> Result<()>,
    ) -> Result<()> {
        let existing = self.window.borrow().as_ref().and_then(slint::Weak::upgrade);
        let window = match existing {
            Some(window) => {
                // Keep the existing window visible even if a later operation fails.
                window.window().set_minimized(false);
                window
            }
            None => {
                let window = self.definition.create()?;
                on_create(&window)?;
                self.window.replace(Some(window.as_weak()));
                window
            }
        };
        window.set_property("compact", compact.into())?;
        window.set_property("about", about.into())?;
        window.set_property("warning", SharedString::from(self.warning.get()).into())?;
        window.show()?;
        Ok(())
    }
}

fn wire(
    tray: &ComponentInstance,
    open: impl Fn(bool) -> Result<()> + 'static,
    quit: impl Fn() -> Result<()> + 'static,
) -> Result<()> {
    let weak = tray.as_weak();
    tray.set_callback("open-window", move |args| {
        report(
            &weak,
            open(matches!(args.first(), Some(Value::Bool(true)))),
            crate::text::SHOW_FAILED,
        );
        Value::Void
    })?;
    let weak = tray.as_weak();
    tray.set_callback("quit-ui", move |_| {
        report(&weak, quit(), crate::text::EXIT_FAILED);
        Value::Void
    })?;
    Ok(())
}

// Keep a menu message and tooltip even if the window system cannot show a dialog.
fn set_problem(tray: &slint::Weak<ComponentInstance>, message: &str) {
    if let Some(tray) = tray.upgrade()
        && tray
            .set_property("problem", SharedString::from(message).into())
            .is_err()
    {
        eprintln!("Could not update the tray message");
    }
}

fn report(tray: &slint::Weak<ComponentInstance>, result: Result<()>, message: &str) {
    if result.is_ok() {
        set_problem(tray, "");
        return;
    }
    set_problem(tray, message);
    if notice(message)
        .and_then(|dialog| Ok(dialog.show()?))
        .is_err()
    {
        eprintln!("{message}");
    }
}

#[derive(Default)]
struct Requests {
    warning: bool,
    pid_failed: bool,
    shown: Option<SystemTime>,
    busy_polls: u8,
    alert: Option<slint::Weak<ComponentInstance>>,
}

impl Requests {
    fn for_owner(owner: &crate::instance::Owner) -> Self {
        Self {
            shown: owner.initial_shown,
            pid_failed: !owner.pid_published(),
            ..Self::default()
        }
    }

    fn update_warning(&mut self, desktop: &Desktop, tray: &slint::Weak<ComponentInstance>) {
        let message = if self.warning {
            crate::text::REQUEST_FAILED
        } else if self.pid_failed {
            crate::PID_WARNING
        } else {
            ""
        };
        if desktop.warning.replace(message) == message {
            return;
        }

        set_problem(tray, message);
        if let Some(alert) = self.alert.take().and_then(|weak| weak.upgrade()) {
            report(
                tray,
                alert.hide().map_err(Into::into),
                crate::text::DISMISS_FAILED,
            );
        }
        let existing = desktop
            .window
            .borrow()
            .as_ref()
            .and_then(slint::Weak::upgrade);
        if let Some(window) = existing {
            if let Err(error) = window.set_property("warning", SharedString::from(message).into()) {
                report(tray, Err(error.into()), crate::text::WINDOW_FAILED);
            }
        } else if self.warning {
            match notice(message) {
                Ok(dialog) if dialog.show().is_ok() => self.alert = Some(dialog.as_weak()),
                _ => eprintln!("{message}"),
            }
        }
    }

    fn poll(
        &mut self,
        pending: std::io::Result<Option<SystemTime>>,
        open: impl FnOnce() -> Result<()>,
        acknowledge: impl FnOnce(SystemTime) -> std::io::Result<()>,
    ) {
        let result = pending.and_then(|stamp| {
            if let Some(stamp) = stamp {
                if self.shown != Some(stamp) {
                    open().map_err(|_| std::io::ErrorKind::Other)?;
                    self.shown = Some(stamp);
                }
                acknowledge(stamp)?;
            }
            self.shown = None;
            Ok(())
        });
        if matches!(&result, Err(e) if e.kind() == std::io::ErrorKind::WouldBlock) {
            self.busy_polls = self.busy_polls.saturating_add(1);
            self.warning |= self.busy_polls >= 3;
        } else {
            self.busy_polls = 0;
            self.warning = result.is_err();
        }
    }
}

#[cfg(any(all(windows, not(feature = "pictures")), all(test, unix)))]
#[path = "live.rs"]
mod live;
#[cfg(all(windows, not(feature = "pictures")))]
pub use live::run;

#[cfg(test)]
mod tests {
    use super::*;

    use slint::platform::{
        Platform, WindowAdapter,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    };
    use std::rc::Rc;

    struct Headless;
    impl Platform for Headless {
        fn create_window_adapter(
            &self,
        ) -> std::result::Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
        }
    }

    #[test]
    fn failed_reopen_does_not_hide_existing_window() {
        slint::platform::set_platform(Box::new(Headless)).unwrap();
        let definition = compile("export component Incomplete inherits Window {}")
            .unwrap()
            .component("Incomplete")
            .unwrap();
        let window = definition.create().unwrap();
        window.show().unwrap();
        let weak = window.as_weak();
        let desktop = Desktop {
            definition,
            window: RefCell::new(Some(window.as_weak())),
            warning: Cell::default(),
        };
        drop(window);
        assert!(desktop.open(true).is_err());
        let visible = weak
            .upgrade()
            .expect("failed reopen hid the existing window");
        visible.hide().unwrap();
    }

    #[test]
    fn tray_reports_open_and_quit_failures() {
        slint::platform::set_platform(Box::new(Headless)).unwrap();
        // Exercise the real callback wiring without creating a native tray in tests.
        let tray = compile(
            "export component Tray inherits Window {
            in property <string> problem;
            callback open-window(bool);
            callback quit-ui();
        }",
        )
        .unwrap()
        .component("Tray")
        .unwrap()
        .create()
        .unwrap();
        wire(&tray, |_| Err("open".into()), || Err("quit".into())).unwrap();
        for (name, args, word) in [
            ("open-window", vec![true.into()], "open"),
            ("quit-ui", vec![], "quit"),
        ] {
            tray.invoke(name, &args).unwrap();
            let Value::String(message) = tray.get_property("problem").unwrap() else {
                panic!()
            };
            assert!(message.contains(word));
        }
    }

    #[test]
    fn recovery_clears_the_alert_and_warning_on_a_reopened_window() {
        slint::platform::set_platform(Box::new(Headless)).unwrap();
        let tray =
            compile("export component TestTray inherits Window { in property <string> problem; }")
                .unwrap()
                .component("TestTray")
                .unwrap()
                .create()
                .unwrap();
        let desktop = Desktop {
            definition: compile(crate::PREVIEW)
                .unwrap()
                .component("Preview")
                .unwrap(),
            window: RefCell::default(),
            warning: Cell::default(),
        };
        let mut requests = Requests::default();
        requests.poll(
            Err(std::io::Error::other("poll")),
            || panic!(),
            |_| panic!(),
        );
        requests.update_warning(&desktop, &tray.as_weak());
        let alert = requests.alert.take().unwrap();
        assert!(alert.upgrade().is_some());
        requests.alert = Some(alert.clone());
        desktop.open(true).unwrap();
        let window = desktop.window.borrow().as_ref().unwrap().upgrade().unwrap();
        let empty = Value::String(SharedString::default());
        assert_ne!(window.get_property("warning").unwrap(), empty);
        requests.poll(Ok(None), || panic!(), |_| panic!());
        requests.update_warning(&desktop, &tray.as_weak());
        assert!(alert.upgrade().is_none());
        assert_eq!(tray.get_property("problem").unwrap(), empty);
        assert_eq!(window.get_property("warning").unwrap(), empty);
        assert_eq!(window.get_property("about").unwrap(), Value::Bool(true));
        window.hide().unwrap();
    }

    #[test]
    fn failed_poll_warns_then_clears_and_accepts_requests() {
        let mut requests = Requests::default();
        requests.poll(
            Err(std::io::Error::other("poll")),
            || panic!(),
            |_| panic!(),
        );
        assert!(requests.warning);
        requests.poll(Ok(None), || panic!(), |_| panic!());
        assert!(!requests.warning);
        let mut opened = false;
        requests.poll(
            Ok(Some(SystemTime::UNIX_EPOCH)),
            || {
                opened = true;
                Ok(())
            },
            |_| Ok(()),
        );
        assert!(opened);
    }

    #[test]
    fn failed_open_retries_before_acknowledging() {
        let mut requests = Requests::default();
        requests.poll(
            Ok(Some(SystemTime::UNIX_EPOCH)),
            || Err("open".into()),
            |_| panic!(),
        );
        assert!(requests.warning);
        let mut ack = false;
        requests.poll(
            Ok(Some(SystemTime::UNIX_EPOCH)),
            || Ok(()),
            |_| {
                ack = true;
                Ok(())
            },
        );
        assert!(ack && !requests.warning);
    }

    #[test]
    fn renewal_between_poll_and_ack_survives() {
        use std::{
            fs::File,
            time::{Duration, UNIX_EPOCH},
        };
        let dir = tempfile::tempdir().unwrap();
        let owner = crate::instance::claim(dir.path()).unwrap().unwrap();
        let path = dir.path().join("ui.show");
        let marker = File::create_new(&path).unwrap();
        let mut requests = Requests::default();
        requests.poll(
            owner.pending(),
            || {
                marker.set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000))?;
                Ok(())
            },
            |stamp| owner.acknowledge(stamp),
        );
        assert!(
            path.exists(),
            "an old acknowledgement removed a renewed marker"
        );
    }

    #[test]
    fn later_launch_reopens_after_failed_deletion() {
        use std::{
            fs::File,
            thread,
            time::{Duration, Instant},
        };
        let dir = tempfile::tempdir().unwrap();
        let owner = crate::instance::claim(dir.path()).unwrap().unwrap();
        let path = dir.path().join("ui.show");
        // Even a clock that hasn't caught up with the last stamp must advance it.
        File::create_new(&path)
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(60))
            .unwrap();
        let old = owner.pending().unwrap().unwrap();
        let mut requests = Requests::default();
        let mut opens = 0;
        requests.poll(
            owner.pending(),
            || {
                opens += 1;
                Ok(())
            },
            |_| Err(std::io::Error::other("deletion refused")),
        );
        assert!(requests.warning);
        thread::scope(|scope| {
            let second = scope.spawn(|| crate::instance::start(Ok(dir.path().into())));
            let start = Instant::now();
            while path.metadata().unwrap().modified().unwrap() == old && !second.is_finished() {
                assert!(start.elapsed() < Duration::from_secs(7));
                thread::sleep(Duration::from_millis(10));
            }
            assert!(owner.pending().unwrap().unwrap() > old);
            // The posting thread may still hold the short marker lock.
            while path.exists() {
                assert!(start.elapsed() < Duration::from_secs(7));
                requests.poll(
                    owner.pending(),
                    || {
                        opens += 1;
                        Ok(())
                    },
                    |stamp| owner.acknowledge(stamp),
                );
                thread::sleep(Duration::from_millis(10));
            }
            assert!(matches!(
                second.join().unwrap(),
                Ok(crate::instance::Start::Exit)
            ));
        });
        assert_eq!(
            opens, 2,
            "lost a new launch while retrying the previous acknowledgement"
        );
        assert!(!requests.warning);
    }

    #[test]
    fn guarded_start_with_busy_marker_does_not_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let guard = std::fs::File::create_new(dir.path().join("ui.show.lock")).unwrap();
        guard.try_lock().unwrap();
        std::fs::File::create_new(dir.path().join("ui.show")).unwrap();
        let before = std::time::Instant::now();
        let owner = crate::instance::claim(dir.path()).unwrap().unwrap();
        assert!(before.elapsed().as_secs() < 2);
        let mut requests = Requests::for_owner(&owner);
        for poll in 1..=3 {
            requests.poll(
                owner.pending(),
                || panic!("reopened over About"),
                |stamp| owner.acknowledge(stamp),
            );
            assert_eq!(requests.warning, poll == 3);
        }
        guard.unlock().unwrap();
        requests.poll(
            owner.pending(),
            || panic!(),
            |stamp| owner.acknowledge(stamp),
        );
        assert!(!requests.warning);
        assert!(owner.pending().unwrap().is_none());
    }

    #[test]
    fn guarded_request_retries_brief_contention_quietly() {
        let mut requests = Requests::default();
        let pending = Some(SystemTime::UNIX_EPOCH);
        requests.poll(
            Ok(pending),
            || Ok(()),
            |_| Err(std::io::ErrorKind::WouldBlock.into()),
        );
        assert!(!requests.warning);
        requests.poll(Ok(pending), || panic!(), |_| Ok(()));
        assert!(!requests.warning);
    }

    #[test]
    fn failed_ack_retries_without_reopening_over_about() {
        let mut requests = Requests::default();
        requests.poll(
            Ok(Some(SystemTime::UNIX_EPOCH)),
            || Ok(()),
            |_| Err(std::io::Error::other("ack")),
        );
        assert!(requests.warning);
        let mut ack = false;
        requests.poll(
            Ok(Some(SystemTime::UNIX_EPOCH)),
            || panic!(),
            |_| {
                ack = true;
                Ok(())
            },
        );
        assert!(ack && !requests.warning);
    }
}
