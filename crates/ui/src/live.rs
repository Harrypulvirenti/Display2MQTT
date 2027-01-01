use super::*;
use crate::{
    adapter::{self, Action, Response},
    editor::Editor,
    setup::Stage,
    status::{Settings, Snapshot},
    view,
};
#[cfg(windows)]
use display2mqtt_windows::lifecycle::maintenance_active;
#[cfg(windows)]
use slint::{Timer, TimerMode};
use std::{
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

enum Event {
    Edited(u64, Box<Editor>, bool, Option<Box<Snapshot>>),
    Slow,
    Extended(u64, Response<&'static str>),
    Ask(crate::confirm::Ticket, String),
    Read(Box<Snapshot>),
    Done(Action, Response<&'static str>),
}
#[cfg(not(windows))]
fn maintenance_notice() -> Option<&'static str> {
    None
}
#[cfg(windows)]
fn maintenance_notice() -> Option<&'static str> {
    match maintenance_active() {
        Ok(false) => None,
        Ok(true) => Some(adapter::MAINTENANCE),
        Err(_) => Some(adapter::UNKNOWN_MAINTENANCE),
    }
}
struct App {
    #[cfg(all(test, unix))]
    exe: PathBuf,
    #[cfg(all(test, unix))]
    clipboard: Cell<Option<zeroize::Zeroizing<String>>>,
    #[cfg(all(test, unix))]
    clipboard_busy: Cell<bool>,
    maintenance: Cell<Option<&'static str>>,
    confirmed: RefCell<Option<String>>,
    prompt: RefCell<Option<Prompt>>,
    cancelled: Arc<AtomicBool>,
    desktop: Desktop,
    tray: slint::Weak<ComponentInstance>,
    dir: Option<PathBuf>,
    state: RefCell<Snapshot>,
    home: RefCell<Option<Editor>>,
    profiles: RefCell<Option<Editor>>,
    submitting: Cell<Option<bool>>,
    stage: Cell<Stage>,
    awaiting_settings: Cell<bool>,
    window_generation: Cell<u64>,
    message: Cell<&'static str>,
    busy: Cell<bool>,
    // The button cooldown and installer exclusion have different lifetimes.
    extending: Cell<bool>,
    started: Cell<Instant>,
    pending: Cell<usize>,
    latest_running: Cell<bool>,
    latest: Arc<AtomicU64>,
    withdrawn: RefCell<Option<mpsc::Sender<()>>>,
    superseded: Cell<bool>,
    refreshing: Cell<bool>,
    stale_read: Cell<bool>,
    refresh: Cell<bool>,
    events: mpsc::Sender<Event>,
}
impl App {
    fn is_busy(&self) -> bool {
        self.busy.get() || self.pending.get() != 0 || self.prompt.borrow().is_some()
    }
    fn editor(&self, home: bool) -> &RefCell<Option<Editor>> {
        if home { &self.home } else { &self.profiles }
    }
    fn active_editor(&self) -> &RefCell<Option<Editor>> {
        self.editor(
            self.window()
                .is_some_and(|w| w.get_property("page").ok() == Some(view::text("home"))),
        )
    }
    fn bind(&self, w: &ComponentInstance) -> Result<()> {
        #[cfg(windows)]
        view::system_theme(w)?;
        view::bind(
            w,
            &self.state.borrow(),
            self.message.get(),
            self.is_busy(),
            self.extending.get(),
            self.maintenance.get(),
        )?;
        if let Ok(page) = w.get_property("page") {
            w.set_property("stage", view::text(self.stage.get().id()))?;
            let home = page == view::text("home");
            if self.submitting.get() == Some(home) && (home || page == view::text("manage")) {
                if (w.get_property("edit-mode")? == view::text("home")) != home {
                    w.set_property("editing", false.into())?;
                }
                return Ok(());
            }
            let s = self.state.borrow();
            let mut slot = self.editor(home).borrow_mut();
            if page != view::text("home") && page != view::text("manage") {
                w.set_property("editing", false.into())?;
            } else {
                let manage = page == view::text("manage");
                if slot
                    .as_ref()
                    .is_none_or(|e| !e.dirty && e.message.is_empty() && !e.matches(&s))
                {
                    *slot = Editor::new(&s);
                    if manage && let Some(e) = slot.as_mut() {
                        e.mode = "manage"
                    }
                }
                if let Some(e) = slot.as_mut() {
                    e.refresh_password(&s);
                    if !e.matches(&s)
                        && matches!(s.settings, crate::status::Settings::Loaded(_))
                        && !e.conflict
                        && !e.retry_start
                    {
                        e.failed(crate::text::CONFLICT)
                    }
                    e.bind(w)?;
                    // A form normally puts a restart reminder ahead of the action message.
                    if e.message.is_empty()
                        && (matches!(
                            self.message.get(),
                            crate::text::SWITCH_CHANGED | crate::text::CAPTURE_CHANGED
                        ) || matches!(self.stage.get(), Stage::Access | Stage::Profiles)
                            && s.needs_restart()
                            && self.message.get() == crate::text::SAVED_WARNING)
                    {
                        w.set_property("edit-message", w.get_property("message")?)?;
                    }
                } else {
                    w.set_property("editing", false.into())?
                }
            }
        }
        Ok(())
    }
    fn update(&self) -> Result<()> {
        if let Some(tray) = self.tray.upgrade() {
            self.bind(&tray)?
        }
        if let Some(w) = self.window() {
            self.bind(&w)?
        }
        Ok(())
    }
    fn window(&self) -> Option<ComponentInstance> {
        self.desktop
            .window
            .borrow()
            .as_ref()
            .and_then(slint::Weak::upgrade)
    }
    fn wire(self: &Rc<Self>, w: &ComponentInstance) -> Result<()> {
        let weak = Rc::downgrade(self);
        w.set_callback("perform", move |args| {
            if let (Some(app), [Value::String(id), Value::String(name)]) = (weak.upgrade(), args) {
                report(&app.tray, app.perform(id, name), crate::text::ACTION_ERROR);
            }
            Value::Void
        })?;
        Ok(())
    }
    #[cfg(windows)]
    fn raise(self: &Rc<Self>) -> Result<()> {
        if let Some(p) = self.prompt.borrow().as_ref() {
            p.window.window().set_minimized(false);
            place(&p.window, true);
            return Ok(());
        }
        if let Some(w) = self.window() {
            w.window().set_minimized(false);
            focus(&w);
            return Ok(());
        }
        self.open("settings")
    }
    fn forget_window(&self) {
        if self.message.get() == crate::text::SAVED_WARNING {
            self.message.set("");
        }
        self.window_generation
            .set(self.window_generation.get().wrapping_add(1));
        self.desktop.window.take();
        self.stage.set(Stage::Off);
        self.awaiting_settings.set(false);
        self.home.take();
        self.profiles.take();
        self.submitting.set(None);
    }
    fn open(self: &Rc<Self>, page: &str) -> Result<()> {
        let compact = page == "panel";
        if let Some(w) = self.window()
            && w.get_property("compact")? != Value::Bool(compact)
        {
            w.hide()?;
            self.forget_window();
        }
        if self.window().is_none() && page == "settings" {
            let state = self.state.borrow();
            self.awaiting_settings
                .set(matches!(state.settings, Settings::Unavailable));
            if matches!(state.settings, Settings::Missing) {
                self.stage.set(Stage::Create);
            }
        } else if page != self.stage.get().page() {
            self.awaiting_settings.set(false);
            self.stage.set(Stage::Off);
        }
        // A page change can be inside perform. Never replace a running callback.
        self.desktop.show(page == "about", compact, |w| {
            self.wire(w)?;
            let weak = Rc::downgrade(self);
            w.window().on_close_requested(move || {
                if let Some(app) = weak.upgrade() {
                    app.cancelled.store(true, Ordering::Release);
                    app.forget_window();
                    app.answer(false);
                }
                slint::CloseRequestResponse::HideWindow
            });
            Ok(())
        })?;
        let w = self.window().ok_or("Window unavailable")?;
        w.set_property("page", view::text(page))?;
        w.set_property("logging", (page == "log").into())?;
        if page == "log" {
            let lines = self
                .dir
                .as_deref()
                .and_then(|d| adapter::log(d).ok())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| crate::text::EMPTY_LOG.into());
            w.set_property("log-text", view::text(&lines))?;
        }
        if !self.is_busy() && self.window().is_some() && page == "settings" {
            self.message.set("");
        }
        self.refresh.set(true);
        focus(&w);
        self.bind(&w)?;
        if page == "about" {
            w.invoke("focus-credit", &[])?;
        }
        Ok(())
    }
    fn go(self: &Rc<Self>, stage: Stage) -> Result<()> {
        self.go_with_message(stage, "")
    }
    fn go_with_message(self: &Rc<Self>, stage: Stage, message: &'static str) -> Result<()> {
        self.awaiting_settings.set(false);
        self.stage.set(stage);
        self.home.take();
        self.profiles.take();
        self.message.set(message);
        self.open(stage.page())?;
        if let Some(w) = self.window() {
            w.set_property("broker-offset", 0.into())?;
        }
        Ok(())
    }
    fn navigate(self: &Rc<Self>, id: &str) -> Result<()> {
        use Stage::*;
        if self.is_busy() {
            return Ok(());
        }
        let s = self.state.borrow();
        let stage = match (self.stage.get(), id) {
            (Off, "setup") if matches!(s.settings, Settings::Loaded(_)) => Displays,
            (Off, "setup") if matches!(s.settings, Settings::Missing) => Create,
            (Off, "connect") if matches!(s.settings, Settings::Loaded(_)) && !s.mqtt => Broker,
            (_, "leave") => Off,
            (Create, "next") => {
                if !matches!(s.settings, Settings::Missing) {
                    drop(s);
                    self.go(Off)?;
                    self.message.set(crate::text::CONFLICT);
                    return self.update();
                }
                if !s.displays.iter().any(|d| d["active"] == true) {
                    return Ok(());
                }
                self.profiles.replace(Editor::initial(&s));
                drop(s);
                return self.submit("save");
            }
            (Displays, "next") => Profiles,
            (Profiles, "previous") => Displays,
            (Profiles, "next") => Broker,
            (Broker, "previous") => Profiles,
            (Broker, "skip") if !s.mqtt => Ready,
            (Broker, "next") if s.mqtt => Access,
            (Access, "previous") => Broker,
            (Access, "next") if s.mqtt => Startup,
            (Startup, "previous") => Access,
            (Startup, "next") => Ready,
            (Ready, "previous") if s.mqtt => Startup,
            (Ready, "previous") => Broker,
            _ => return Ok(()),
        };
        drop(s);
        self.go(stage)
    }
    fn perform(self: &Rc<Self>, id: &str, name: &str) -> Result<()> {
        match id {
            "setup" | "connect" | "leave" | "previous" | "next" | "skip" => {
                return self.navigate(id);
            }
            "discard" | "reload" => {
                if !self.is_busy() {
                    if let Some(w) = self.window() {
                        w.set_property("copy-state", view::text(""))?;
                    }
                    self.active_editor().take();
                    self.message.set("");
                    self.refresh.set(true);
                    self.update()?;
                }
                return Ok(());
            }
            "copy-device" | "copy-prefix" => {
                if let Some(w) = self.window() {
                    let device = id == "copy-device";
                    let Value::String(value) =
                        w.get_property(if device { "device" } else { "topic-prefix" })?
                    else {
                        return Ok(());
                    };
                    #[cfg(windows)]
                    let copied = !value.is_empty()
                        && arboard::Clipboard::new()
                            .and_then(|mut c| c.set_text(value.as_str()))
                            .is_ok();
                    #[cfg(all(test, unix))]
                    let copied = !value.is_empty() && !self.clipboard_busy.get() && {
                        self.clipboard
                            .set(Some(zeroize::Zeroizing::new(value.to_string())));
                        true
                    };
                    let state = if copied {
                        id
                    } else if device {
                        "device-failed"
                    } else {
                        "prefix-failed"
                    };
                    w.set_property("copy-state", view::text(state))?;
                }
                return Ok(());
            }
            "save" | "anyway" | "confirm" | "retry" | "test" => return self.submit(id),
            "rename" | "delete" | "capture" | "allow" | "restore" | "discovery" | "host"
            | "port" | "device" | "user" | "replace" | "remove" | "keep" | "key" | "paste"
            | "back" | "plain" | "encrypt" | "usual" | "keep-port" | "cancel-port" | "name"
            | "cancel" => {
                let mut retry_plain = false;
                if !self.is_busy()
                    && self.maintenance.get().is_none()
                    && let Some(w) = self.window()
                    && let Some(e) = self.active_editor().borrow_mut().as_mut()
                {
                    self.message.set("");
                    if id == "device" {
                        w.set_property("copy-state", view::text(""))?;
                    }
                    let encrypted = e.tls();
                    if id == "paste" {
                        // Only the shortcut crosses Slint. Keep the text in Rust.
                        #[cfg(windows)]
                        let pasted = arboard::Clipboard::new()
                            .and_then(|mut clipboard| clipboard.get_text())
                            .ok()
                            .map(zeroize::Zeroizing::new);
                        #[cfg(all(test, unix))]
                        let pasted = self.clipboard.take();
                        e.edit(id, pasted.as_deref().map_or("", String::as_str));
                    } else {
                        e.edit(id, name);
                    }
                    retry_plain = encrypted && !e.tls();
                    e.bind(&w)?;
                }
                if retry_plain {
                    return self.submit("test");
                }
                return Ok(());
            }
            "panel" | "about" | "settings" | "manage" | "home" | "startup-page" | "log" => {
                return self.open(id);
            }
            "quit" => return self.quit(),
            _ => {}
        }
        if let Some(notice) = maintenance_notice() {
            self.maintenance.set(Some(notice));
            return self.update();
        }
        let (action, path) = {
            let s = self.state.borrow();
            let id = if id == "control" {
                if s.running == Some(true) {
                    "pause"
                } else {
                    "resume"
                }
            } else {
                id
            };
            let Some(a) = view::action(&s, id, name) else {
                return Ok(());
            };
            (a, s.path.clone())
        };
        if self.extending.get() {
            return Ok(());
        }
        if action != Action::Extend && self.is_busy() {
            return Ok(());
        }
        self.confirmed.take();
        let events = self.events.clone();
        let exe = self.sibling();
        if action == Action::Extend {
            self.cancelled.store(true, Ordering::Release);
            if let Some(p) = self.prompt.take() {
                let _ = p.window.hide();
                self.withdrawn.replace(Some(p.ticket.withdraw()));
            }
            self.superseded.set(self.busy.get());
            self.extending.set(true);
            self.pending.set(self.pending.get() + 1);
            self.latest_running.set(true);
            let start = Instant::now();
            self.started.set(start);
            let latest = self.latest.clone();
            let id = latest.fetch_add(1, Ordering::AcqRel) + 1;
            self.message.set(crate::text::EXTENDING);
            thread::spawn(move || {
                let result = exe.and_then(|exe| extend(&exe, start, id, &latest));
                let _ = events.send(Event::Extended(id, result));
            });
        } else {
            self.busy.set(true);
            self.superseded.set(false);
            self.cancelled.store(false, Ordering::Release);
            self.message.set(crate::text::WORKING);
            let cancelled = self.cancelled.clone();
            thread::spawn(move || {
                let result = execute(exe, &action, path, &events, &cancelled);
                let _ = events.send(Event::Done(action, result));
            });
        }
        self.update()
    }
    fn submit(self: &Rc<Self>, id: &str) -> Result<()> {
        if self.is_busy() || self.maintenance.get().is_some() {
            return Ok(());
        }
        let Some(mut e) = self.active_editor().take() else {
            return Ok(());
        };
        self.busy.set(true);
        self.submitting.set(Some(e.mode == "home"));
        self.cancelled.store(false, Ordering::Release);
        self.superseded.set(false);
        self.message.set(crate::text::WORKING);
        let exe = self.sibling();
        let events = self.events.clone();
        let dir = self.dir.clone();
        let cancelled = self.cancelled.clone();
        let id = id.to_owned();
        if id == "test" {
            e.begin_test();
        }
        let generation = self.window_generation.get();
        thread::spawn(move || {
            let result = exe
                .as_ref()
                .map_err(|e| *e)
                .and_then(|exe| apply_edit(&mut e, &id, exe, &events, &cancelled));
            let saved = result.is_ok() && id != "test";
            if let Err(reason) = result {
                if id == "test" {
                    e.failed_test(reason)
                } else {
                    e.failed(reason)
                }
            }
            let refresh = if id != "test" {
                Some(Box::new(crate::status::read(
                    exe,
                    dir.as_deref(),
                    None,
                    true,
                )))
            } else {
                None
            };
            let _ = events.send(Event::Edited(generation, Box::new(e), saved, refresh));
        });
        self.update()
    }
    fn event(self: &Rc<Self>, event: Event) -> Result<()> {
        match event {
            Event::Edited(generation, e, saved, fresh) => {
                self.busy.set(false);
                self.submitting.set(None);
                self.refresh.set(true);
                if generation != self.window_generation.get() {
                    drop(e);
                    if !self.superseded.get() {
                        self.message.set("");
                    }
                    return self.update();
                }
                if let Some(s) = fresh {
                    self.stale_read.set(self.refreshing.get());
                    self.state.replace(*s);
                }
                let warning = if e.warning {
                    crate::text::SAVED_WARNING
                } else {
                    ""
                };
                if e.mode == "init" {
                    let loaded = matches!(self.state.borrow().settings, Settings::Loaded(_));
                    if saved && loaded {
                        return self.go_with_message(Stage::Profiles, warning);
                    }
                    if loaded || e.conflict {
                        self.go(Stage::Off)?
                    }
                    self.message
                        .set(if saved { crate::text::SAVED } else { e.message });
                    return self.update();
                }
                if e.message == crate::text::CAPTURE_CHANGED {
                    self.editor(false).take();
                    self.message.set(e.message);
                    return self.update();
                }
                if saved && e.mode == "home" && self.state.borrow().mqtt {
                    match self.stage.get() {
                        Stage::Broker => return self.go_with_message(Stage::Access, warning),
                        Stage::Access => return self.go_with_message(Stage::Startup, warning),
                        _ => {}
                    }
                }
                if saved {
                    self.message.set(if e.warning {
                        crate::text::SAVED_WARNING
                    } else {
                        crate::text::SAVED
                    });
                } else {
                    self.message.set("");
                    if self.window().is_some() {
                        self.editor(e.mode == "home").replace(Some(*e));
                    }
                }
            }
            Event::Extended(id, result) => {
                self.pending.set(self.pending.get() - 1);
                if self.pending.get() == 0 {
                    self.extending.set(false);
                }
                self.refresh.set(true);
                if id == self.latest.load(Ordering::Acquire) {
                    self.latest_running.set(false);
                    self.withdrawn.take();
                    self.message.set(result.unwrap_or_else(|e| e));
                }
            }
            Event::Slow => {
                if !self.superseded.get() {
                    self.message.set(crate::SLOW);
                }
            }
            Event::Ask(ticket, name) => return self.ask(ticket, &name),
            Event::Read(s) => {
                self.refreshing.set(false);
                if self.stale_read.take() {
                    return Ok(());
                }
                let pulse = self
                    .confirmed
                    .take()
                    .is_some_and(|name| s.current.as_ref() == Some(&name));
                if self.awaiting_settings.get() && !matches!(s.settings, Settings::Unavailable) {
                    self.awaiting_settings.set(false);
                    if matches!(s.settings, Settings::Missing) {
                        self.stage.set(Stage::Create);
                    }
                }
                // A tray snapshot can predate a file created by another program.
                // A pending create has its own null-revision guard and result.
                if self.stage.get() == Stage::Create
                    && !self.busy.get()
                    && matches!(s.settings, Settings::Loaded(_) | Settings::Invalid)
                {
                    self.stage.set(Stage::Off);
                    self.message.set(crate::text::CONFLICT);
                }
                self.state.replace(*s);
                self.update()?;
                if pulse && let Some(w) = self.window() {
                    w.invoke("pulse", &[])?;
                }
                return Ok(());
            }
            Event::Done(a, result) => {
                self.busy.set(false);
                // The CLI confirmed registration. A poll begun before the change
                // must not put an obsolete answer back on the Ready page.
                if let Action::Startup(on) = &a
                    && result == Ok("")
                {
                    self.stale_read.set(self.refreshing.get());
                    self.state.borrow_mut().registered = Some(*on);
                }
                if let Action::Switch { profile: name, .. } = &a {
                    self.answer(false);
                    if result == Err(crate::text::SWITCH_CHANGED) {
                        self.stale_read.set(self.refreshing.get());
                    }
                    if !self.superseded.get()
                        && matches!(
                            result,
                            Ok(crate::confirm::KEPT
                                | crate::confirm::UNSAVED
                                | crate::confirm::WARNING)
                        )
                    {
                        self.confirmed.replace(Some(name.clone()));
                    }
                }
                if !self.superseded.get() {
                    self.message.set(result.unwrap_or_else(|e| e));
                }
                self.refresh.set(true);
            }
        }
        self.update()
    }
    fn sibling(&self) -> Response<PathBuf> {
        #[cfg(all(test, unix))]
        {
            Ok(self.exe.clone())
        }
        #[cfg(not(all(test, unix)))]
        {
            adapter::sibling()
        }
    }
    fn poll(&self, poll: &mut adapter::Poll, now: u64) {
        // A stuck writer blocks other changes, never the post-extension read.
        if self.maintenance.get().is_some() || self.refreshing.get() {
            return;
        }
        let dir = self.dir.clone();
        let exe = self.sibling();
        let hint = exe
            .as_ref()
            .map(|exe| adapter::change_hint(dir.as_deref(), exe))
            .unwrap_or_default();
        let full = self.refresh.get() || self.window().is_some();
        if !poll.due(now, hint, self.refresh.get()) {
            return;
        }
        self.refresh.set(false);
        self.refreshing.set(true);
        let old = self.state.borrow().clone();
        let events = self.events.clone();
        thread::spawn(move || {
            let s = crate::status::read(exe, dir.as_deref(), Some(&old), full);
            let _ = events.send(Event::Read(Box::new(s)));
        });
    }
}
fn apply_edit(
    e: &mut Editor,
    id: &str,
    exe: &std::path::Path,
    events: &mpsc::Sender<Event>,
    cancelled: &AtomicBool,
) -> Response<()> {
    use crate::text::*;
    adapter::version(exe)?;
    let path = e.path.clone();
    let read = |args: &[&str]| {
        adapter::run(
            adapter::command(exe, Some(&path), args),
            4194304,
            10,
            adapter::Deadline::ReadOnly,
        )
    };
    let verify = |e: &Editor, mismatch| {
        if read(&["config", "read"])?.get("revision") != Some(e.revision()) {
            return Err(mismatch);
        }
        Ok(())
    };
    let slow = || {
        let _ = events.send(Event::Slow);
    };
    // A restart failure leaves the file and credentials committed. Retry only
    // that last step, even if the previous attempt stopped the old process.
    let mut restart = e.retry_start;
    if !restart {
        if id != "test" {
            verify(e, CONFLICT)?
        }
        let creating = e.mode == "init";
        if creating {
            let preview = read(&["config", "init", "--dry-run"])?;
            e.preview(preview, read(&["displays", "list"])?)?;
        }
        restart = e.run(id, |args, input| {
            if creating && cancelled.load(Ordering::Acquire) {
                return Err(BUSY);
            }
            if let Some(reason) = maintenance_notice() {
                return Err(reason);
            }
            let deadline = if id == "test" {
                adapter::Deadline::ReadOnly
            } else {
                adapter::Deadline::Changing(&slow)
            };
            adapter::submit(adapter::command(exe, Some(&path), args), input, deadline)
        })?;
        if creating {
            return Ok(());
        }
        if e.mode == "capture" {
            e.captured(&read(&["config", "read"]).map_err(|_| CAPTURE_RELOAD)?)?;
        }
    }
    if restart {
        e.retry_start = true;
        let daemon = read(&["daemon", "status"])?;
        let running = daemon["running"].as_bool().ok_or(adapter::INVALID)?;
        if running && daemon["config_path"] != serde_json::json!(path) {
            return Err(CONFLICT);
        }
        if running || e.start_attempted || e.first && e.mode == "home" {
            verify(
                e,
                if e.mode == "capture" && id != "retry" {
                    CAPTURE_CHANGED
                } else {
                    CONFLICT
                },
            )?;
            if cancelled.load(Ordering::Acquire) {
                return Err(BUSY);
            }
            e.start_attempted = true;
            execute(
                Ok(exe.to_owned()),
                &Action::Resume,
                Some(path),
                events,
                cancelled,
            )?;
        }
    }
    Ok(())
}
fn extend(
    exe: &std::path::Path,
    start: Instant,
    id: u64,
    latest: &AtomicU64,
) -> Response<&'static str> {
    let deadline = start + Duration::from_secs(15);
    let mut cmd = adapter::command(exe, None, &Action::Extend.args());
    loop {
        if let Some(notice) = maintenance_notice() {
            return Err(notice);
        }
        // The UI's independent clock also covers a stalled spawn or pipe.
        let result = adapter::run(cmd, 1048576, 10, adapter::Deadline::Changing(&|| {}));
        if result.as_ref().err() != Some(&adapter::problem(9)) {
            return completed(&Action::Extend, result?);
        }
        let delay = Duration::from_millis(500);
        if Instant::now() + delay > deadline {
            return Err(adapter::problem(9));
        }
        thread::sleep(delay);
        if Instant::now() > deadline || latest.load(Ordering::Acquire) != id {
            return Err(adapter::problem(9));
        }
        cmd = adapter::command(exe, None, &Action::Extend.args());
    }
}

fn execute(
    exe: Response<PathBuf>,
    a: &Action,
    path: Option<PathBuf>,
    events: &mpsc::Sender<Event>,
    cancelled: &AtomicBool,
) -> Response<&'static str> {
    let exe = exe?;
    if a.checked() {
        adapter::version(&exe)?
    }
    if let Some(notice) = maintenance_notice() {
        return Err(notice);
    }
    let p = if a.needs_path() {
        Some(path.as_deref().ok_or(adapter::INVALID)?)
    } else {
        None
    };
    let slow = || {
        let _ = events.send(Event::Slow);
    };
    if let Action::Switch { profile, label, .. } = a {
        if cancelled.load(Ordering::Acquire) {
            return Err(crate::text::SWITCH_CANCELLED);
        }
        return crate::confirm::switch(
            adapter::command(&exe, p, &a.args()),
            profile,
            &slow,
            |ticket| {
                let _ = events.send(Event::Ask(ticket, label.clone()));
            },
        );
    }
    let v = adapter::run(
        adapter::command(&exe, p, &a.args()),
        1048576,
        if *a == Action::Resume { 110 } else { 45 },
        adapter::Deadline::Changing(&slow),
    )?;
    completed(a, v)
}
fn completed(a: &Action, v: serde_json::Value) -> Response<&'static str> {
    if v["insecure"] == true {
        return Ok(crate::text::INSECURE);
    }
    if v.get("warning").is_some() {
        return Ok(crate::text::STORAGE_WARNING);
    }
    match a {
        Action::Extend if v["outcome"] == "applied" || v["outcome"] == "no_change" => {
            Ok(crate::text::ALL_ON)
        }
        Action::Pause if v["running"] == false => Ok(""),
        Action::Resume if v["running"] == true => Ok(""),
        Action::Startup(on) if v["registered"] == *on => Ok(""),
        _ => Err(adapter::INVALID),
    }
}

fn create(
    tray: &ComponentInstance,
    folder: Option<PathBuf>,
    owner: Option<&crate::instance::Owner>,
    #[cfg(all(test, unix))] exe: PathBuf,
) -> Result<(Rc<App>, mpsc::Receiver<Event>)> {
    let (events, rx) = mpsc::channel();
    let app = Rc::new(App {
        #[cfg(all(test, unix))]
        exe,
        #[cfg(all(test, unix))]
        clipboard: Cell::default(),
        #[cfg(all(test, unix))]
        clipboard_busy: Cell::default(),
        maintenance: Cell::new(maintenance_notice()),
        confirmed: RefCell::default(),
        prompt: RefCell::default(),
        cancelled: Arc::default(),
        desktop: Desktop {
            definition: compile(crate::PREVIEW)?
                .component("Preview")
                .ok_or("missing preview")?,
            window: RefCell::default(),
            warning: Cell::new(match owner {
                None => crate::NO_FOLDER,
                Some(o) if !o.pid_published() => crate::PID_WARNING,
                _ => "",
            }),
        },
        tray: tray.as_weak(),
        dir: folder,
        state: RefCell::default(),
        home: RefCell::default(),
        profiles: RefCell::default(),
        submitting: Cell::default(),
        stage: Cell::default(),
        awaiting_settings: Cell::default(),
        window_generation: Cell::default(),
        message: Cell::new(""),
        busy: Cell::default(),
        extending: Cell::default(),
        started: Cell::new(Instant::now()),
        pending: Cell::default(),
        latest_running: Cell::default(),
        latest: Arc::default(),
        withdrawn: RefCell::default(),
        superseded: Cell::default(),
        refreshing: Cell::default(),
        stale_read: Cell::default(),
        refresh: Cell::new(true),
        events,
    });
    Ok((app, rx))
}
#[cfg(windows)]
fn select_backend() {
    // Supply the taskbar icon at creation. Once the window exists, Slint
    // sets both ICON_SMALL and ICON_BIG.
    use slint::winit_030::winit::{
        platform::windows::{IconExtWindows, WindowAttributesExtWindows},
        window::Icon,
    };
    let icon = Icon::from_resource(1, None).ok();
    // If explicit selection fails, let Slint choose its usual fallback
    // when the first window is created.
    let _ = slint::BackendSelector::new()
        .with_winit_window_attributes_hook(move |attrs| attrs.with_taskbar_icon(icon.clone()))
        .select();
}

#[cfg(windows)]
pub fn run(quiet: bool) -> Result<()> {
    use crate::instance::{self, Start};
    let dir = display2mqtt_windows::state_dir(true);
    if let Ok(folder) = &dir {
        crate::panic_log::install(folder);
    }
    let folder = dir.as_ref().ok().cloned();
    let owner = match instance::launch(dir, quiet, maintenance_active) {
        Ok(Start::Exit) => return Ok(()),
        Ok(Start::Guarded(owner)) => Some(owner),
        Ok(Start::Unguarded) => None,
        Err(error) => {
            let message = crate::startup_error(error.kind());
            if !quiet {
                select_backend();
                notice(message)?.run()?;
            }
            return Err(message.into());
        }
    };
    select_backend();
    let tray = compile(crate::TRAY)?
        .component("Tray")
        .ok_or("missing tray")?
        .create()?;
    let (app, rx) = create(&tray, folder, owner.as_ref())?;
    let menu = app.clone();
    let exit = app.clone();
    wire(
        &tray,
        move |about| menu.open(if about { "about" } else { "settings" }),
        move || exit.quit(),
    )?;
    app.wire(&tray)?;
    app.update()?;
    if app.desktop.warning.get() == crate::PID_WARNING {
        set_problem(&app.tray, crate::PID_WARNING);
    }
    tray.show()?;
    if !quiet {
        report(
            &app.tray,
            app.open("settings"),
            crate::text::SETTINGS_FAILED,
        );
    }
    let timer = Timer::default();
    let mut requests = owner.as_ref().map(Requests::for_owner);
    let mut poll = adapter::Poll::default();
    let start = Instant::now();
    app.poll(&mut poll, 0);
    let mut next = start + Duration::from_secs(2);
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        if let (Some(owner), Some(requests)) = (&owner, &mut requests) {
            let busy = app.is_busy();
            match owner.quit_request(busy) {
                Ok(true) => {
                    let _ = app.quit();
                    return;
                }
                Err(_) => set_problem(&app.tray, crate::text::QUIT_FAILED),
                Ok(false) => {}
            }
            requests.poll(
                owner.pending(),
                || app.raise(),
                |stamp| owner.acknowledge(stamp),
            );
            requests.update_warning(&app.desktop, &app.tray);
        }
        let notice = maintenance_notice();
        if app.maintenance.replace(notice) != notice {
            app.refresh.set(true);
            report(&app.tray, app.update(), crate::text::PANEL_FAILED);
        }
        app.tick(false);
        for event in rx.try_iter() {
            if let Err(e) = app.event(event) {
                report(&app.tray, Err(e), crate::text::PANEL_FAILED);
            }
        }
        if Instant::now() >= next {
            // Follow system palette changes even when no daemon hint changes.
            if let Some(w) = app.window() {
                let _ = view::system_theme(&w);
            }
            if let Some(p) = app.prompt.borrow().as_ref() {
                let _ = view::system_theme(&p.window);
            }
            app.poll(&mut poll, start.elapsed().as_secs());
            next = Instant::now() + Duration::from_secs(2);
        }
    });
    slint::run_event_loop()?;
    Ok(())
}

struct Prompt {
    window: ComponentInstance,
    placement: crate::confirm::Placement,
    ticket: crate::confirm::Ticket,
}
impl App {
    fn ask(self: &Rc<Self>, ticket: crate::confirm::Ticket, name: &str) -> Result<()> {
        if self.cancelled.load(Ordering::Acquire) && self.latest_running.get() {
            self.withdrawn.replace(Some(ticket.withdraw()));
            return Ok(());
        }
        if self.cancelled.load(Ordering::Acquire) || ticket.until <= Instant::now() {
            return Ok(());
        }
        let w = compile(crate::QUESTION)?
            .component("Question")
            .ok_or("Missing question")?
            .create()?;
        #[cfg(windows)]
        view::system_theme(&w)?;
        w.set_property("symbol", view::product_icon()?.into())?;
        w.set_property("profile", view::text(name))?;
        let weak = Rc::downgrade(self);
        w.set_callback("answer", move |args| {
            if let Some(app) = weak.upgrade() {
                app.answer(matches!(args.first(), Some(Value::Bool(true))))
            }
            Value::Void
        })?;
        let weak = Rc::downgrade(self);
        w.window().on_close_requested(move || {
            if let Some(app) = weak.upgrade() {
                app.answer(false)
            }
            slint::CloseRequestResponse::HideWindow
        });
        w.show()?;
        self.prompt.replace(Some(Prompt {
            window: w,
            ticket,
            placement: Default::default(),
        }));
        self.tick(true);
        Ok(())
    }
    fn tick(&self, first: bool) {
        if self.extending.get() && self.started.get().elapsed() >= Duration::from_secs(10) {
            self.extending.set(false);
            if self.latest_running.get() {
                self.message.set(adapter::EXTEND_SLOW);
            }
            let _ = self.update();
        }
        let valid = self.prompt.borrow_mut().as_mut().is_none_or(|p| {
            let left = p.ticket.until.saturating_duration_since(Instant::now());
            !left.is_zero()
                && p.window
                    .set_property("seconds", (left.as_secs_f64().ceil() as i32).into())
                    .is_ok()
                && p.placement.valid(
                    place(&p.window, first || p.placement.0.is_some()),
                    Instant::now(),
                )
        });
        if !valid {
            self.answer(false)
        }
    }
    fn answer(&self, keep: bool) {
        if let Some(p) = self.prompt.take() {
            let _ = p.ticket.answer(keep);
            let _ = p.window.hide();
            self.message.set(if keep {
                crate::text::VERIFYING
            } else {
                crate::text::RESTORING
            });
            let _ = self.update();
        }
    }
    fn quit(&self) -> Result<()> {
        self.cancelled.store(true, Ordering::Release);
        self.answer(false);
        self.withdrawn.take();
        self.latest.fetch_add(1, Ordering::AcqRel);
        Ok(slint::quit_event_loop()?)
    }
}
#[cfg(not(windows))]
fn place(_: &ComponentInstance, _: bool) -> bool {
    true
}
#[cfg(not(windows))]
fn focus(_: &ComponentInstance) {}
#[cfg(windows)]
fn place(w: &ComponentInstance, first: bool) -> bool {
    use slint::winit_030::{
        WinitWindowAccessor,
        winit::{dpi::PhysicalPosition, window::WindowLevel},
    };
    w.window()
        .with_winit_window(|native| {
            let Some(monitor) = native.primary_monitor() else {
                return false;
            };
            let pos = monitor.position();
            let size = monitor.size();
            let dialog = native.outer_size();
            let Some((x, y)) = crate::confirm::center(
                (pos.x, pos.y),
                (size.width, size.height),
                (dialog.width, dialog.height),
            ) else {
                return false;
            };
            let target = PhysicalPosition::new(x, y);
            if first || native.outer_position().ok() != Some(target) {
                native.set_outer_position(target);
                native.set_window_level(WindowLevel::AlwaysOnTop);
            }
            if first {
                native.focus_window();
            }
            true
        })
        .unwrap_or(false)
}

#[cfg(windows)]
fn focus(w: &ComponentInstance) {
    use slint::winit_030::WinitWindowAccessor;
    let _ = w.window().with_winit_window(|native| native.focus_window());
}

#[cfg(all(test, unix))]
#[path = "emergency_tests.rs"]
mod tests;
