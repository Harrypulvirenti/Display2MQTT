use crate::{
    client::{self, Ack, Backoff, Phase, Result, TICK, Wire},
    *,
};
use display2mqtt_core::{
    BackendErrorKind, Config, Outcome, PlanError, ProfileName, SessionState, Topology,
    TransitionError,
};
use rumqttc::{Event, Outgoing, Packet, Publish};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Implement with the unattended transition engine under the shared lock.
pub trait ProfileApplier: Send + 'static {
    fn apply(&mut self, profile: &str) -> Outcome;
    fn restore_known_good(&mut self) -> Outcome;
}
/// Reads and notifications must be prompt and independent of the transition lock.
pub trait StateReader {
    /// The worker is live and connection attempts can begin.
    fn agent_started(&mut self) {}
    /// Local status only. The reader decides whether anything changed.
    fn agent_status(
        &mut self,
        _ready: bool,
        _connection_error: Option<&'static str>,
        _error: Option<ErrorCode>,
        _profile: Option<&str>,
    ) {
    }
    /// Called only when idle. Some(false) opts into slower fallback polling.
    fn take_refresh(&mut self) -> Option<bool> {
        None
    }
    fn read(&mut self) -> std::result::Result<(Topology, SessionState), ErrorCode>;
    fn before_discovery(&mut self) {}
    fn discovery_published(&mut self, components: &ComponentList);
    /// Keep the front topic stable until its publication is acknowledged.
    fn obsolete_discovery(&self) -> Option<&str> {
        None
    }
    fn discovery_removed(&mut self) {}
}
fn epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn generated() -> String {
    format!("mqtt-{:032x}", fastrand::u128(..))
}

struct Worker {
    jobs: mpsc::SyncSender<Command>,
    done: mpsc::Receiver<(Command, Outcome)>,
    thread: thread::JoinHandle<()>,
}
impl Worker {
    fn start(mut applier: impl ProfileApplier) -> Result<Self> {
        let (jobs, rx) = mpsc::sync_channel::<Command>(1);
        let (tx, done) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("transitions".into())
            .spawn(move || {
                while let Ok(cmd) = rx.recv() {
                    let outcome = match cmd.action {
                        Action::Apply => {
                            applier.apply(cmd.profile.as_deref().expect("validated profile"))
                        }
                        Action::Restore => applier.restore_known_good(),
                        Action::Status => unreachable!(),
                    };
                    if tx.send((cmd, outcome)).is_err() {
                        break;
                    }
                }
            })
            .map_err(|_| "cannot start transition worker")?;
        Ok(Self { jobs, done, thread })
    }
}
type Gate<'a> = CommandGate<'a, Box<dyn Fn() -> GateTime + Send>, fn() -> String>;
pub struct Agent<'a> {
    config: &'a Config,
    topics: Topics,
    opts: rumqttc::MqttOptions,
    timeout: Duration,
    gate: Gate<'a>,
    discovery: Option<Discovery>,
    last: Option<ProfileName>,
    request: Option<String>,
    state: Option<State>,
    session: SessionState,
    duration: Option<u64>,
    error: Option<(ErrorCode, u64)>,
    running: bool,
    stopping: Option<Instant>,
}
impl<'a> Agent<'a> {
    pub fn new(config: &'a Config, options: ClientOptions) -> Result<Self> {
        let mqtt = config.mqtt.as_ref().ok_or("missing MQTT settings")?;
        let topics = ClientOptions::validate_settings(mqtt)?;
        let origin = Instant::now();
        let clock = move || GateTime {
            elapsed: origin.elapsed(),
            epoch_ms: epoch(),
        };
        Ok(Self {
            config,
            opts: client::options(mqtt, &topics, &options, false)?,
            topics,
            timeout: options.shutdown_timeout,
            gate: CommandGate::new(config, Box::new(clock), generated),
            discovery: mqtt
                .discovery
                .enabled
                .then(|| Discovery::build(config, &options.previous))
                .transpose()?,
            last: None,
            request: None,
            state: None,
            session: SessionState::Unknown,
            duration: None,
            error: None,
            running: false,
            stopping: None,
        })
    }
    /// Run on the caller's MQTT thread. On deadline, close the socket (Will)
    /// and leave the in-progress engine call free to finish recovery.
    pub fn run(
        mut self,
        applier: impl ProfileApplier,
        reader: &mut impl StateReader,
        stop: &AtomicBool,
    ) -> Result<()> {
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        let worker = Worker::start(applier)?;
        reader.agent_started();
        let result = self.drive(&worker, reader, stop);
        drop(worker.jobs);
        if !self.running {
            worker
                .thread
                .join()
                .map_err(|_| "transition worker stopped")?;
        }
        result
    }
    fn drive(
        &mut self,
        worker: &Worker,
        reader: &mut impl StateReader,
        stop: &AtomicBool,
    ) -> Result<()> {
        let start = Instant::now();
        let mut retry = Backoff::default();
        let mut last_warning = None;
        // A broker can disconnect on a denied publish. Never repeat that
        // cycle on reconnect. A fresh daemon will retry from the cache.
        let mut cleanup_started = false;
        loop {
            let cleanup_allowed = !cleanup_started;
            let mut connected = None;
            let mut refresh = Instant::now();
            let attempt = Wire::run(self.opts.clone(), |w, event| {
                // An accepted session owes the broker a graceful disconnect,
                // even if the stop signal arrived in the same tick as CONNACK.
                if matches!(event, Some(Event::Incoming(Packet::ConnAck(_)))) {
                    connected = Some(start.elapsed());
                }
                self.check_stop(stop)?;
                if self.stopping.is_some() {
                    if connected.is_none() {
                        return Err("MQTT startup interrupted");
                    }
                    if let Some(cancelled) = self
                        .gate
                        .cancel_waiter(self.state.as_ref().and_then(|s| s.profile.as_deref()))
                    {
                        w.json(&self.topics.result, &cancelled, false, Ack::Normal)?;
                    }
                }
                if let Some(event) = event
                    && self.event(w, event, worker, reader)?
                {
                    return Ok(true);
                }
                if self.stopping.is_none()
                    && let Phase::WaitingForState { retry_at } = w.phase
                    && Instant::now() >= retry_at
                {
                    self.announce(w, reader, false)?;
                }
                if matches!(
                    w.phase,
                    Phase::Ready
                        | Phase::Announcing
                        | Phase::WaitingForState { .. }
                        | Phase::Draining
                ) {
                    self.complete(worker, Some((w, reader)))?;
                    if self.stopping.is_some() && !self.running {
                        w.phase = Phase::Closing;
                        w.flush_rejections(&self.topics.result)?;
                        w.publish(&self.topics.availability, "offline", true, Ack::Offline)?;
                    }
                }
                if matches!(w.phase, Phase::Ready) && self.stopping.is_none() && !w.under_pressure()
                {
                    last_warning = None;
                    let birth = w.birth.is_some_and(|at| Instant::now() >= at);
                    if birth {
                        w.birth = None;
                        self.discover(w)?
                    }
                    // Leave the flag set through a transition. A wake also
                    // schedules one settling read for late display drivers.
                    let hint = if self.running {
                        None
                    } else {
                        reader.take_refresh()
                    };
                    if birth || hint == Some(true) || (!self.running && Instant::now() >= refresh) {
                        let verified = self.refresh(w, reader, birth)?;
                        let interval = if verified && hint == Some(false) {
                            Duration::from_secs(5)
                        } else {
                            Duration::from_millis(500)
                        };
                        refresh = Instant::now() + interval;
                    }
                    if cleanup_allowed
                        && !self.running
                        && w.idle()
                        && let Some(topic) = reader.obsolete_discovery()
                    {
                        cleanup_started = true;
                        w.publish(topic, Vec::new(), true, Ack::Cleanup)?;
                    }
                }
                if matches!(w.phase, Phase::Ready | Phase::WaitingForState { .. }) {
                    reader.agent_status(
                        matches!(w.phase, Phase::Ready),
                        None,
                        self.error.map(|e| e.0),
                        self.state.as_ref().and_then(|s| s.profile.as_deref()),
                    );
                }
                Ok(false)
            });
            let Err(reason) = attempt else { return Ok(()) };
            let failed_stop = connected.is_some() && stop.load(Ordering::Acquire);
            // The daemon accepts only fixed warning categories, never packet
            // data. Repeated retries stay quiet until the category changes
            // or a new connection reaches the ready state.
            let target = if reason == client::LOGIN_REFUSED {
                "display2mqtt_mqtt::login"
            } else {
                module_path!()
            };
            if !failed_stop && self.stopping.is_none() && last_warning != Some(target) {
                log::warn!(target: target, "{reason}");
                last_warning = Some(target);
            }
            self.gate
                .cancel_waiter(self.state.as_ref().and_then(|s| s.profile.as_deref()));
            // Release a completed command whose result was never confirmed.
            // Its cached result remains available to a retry of the same ID.
            if !self.running {
                self.gate.release(None);
            }
            let until = Instant::now() + retry.delay(connected, start.elapsed(), fastrand::f64());
            loop {
                self.check_stop(stop)?;
                self.complete(worker, None)?;
                reader.agent_status(
                    false,
                    Some(client::connection_code(reason)),
                    None,
                    self.state.as_ref().and_then(|s| s.profile.as_deref()),
                );
                if self.stopping.is_some() {
                    if !self.running {
                        return if failed_stop { Err(reason) } else { Ok(()) };
                    }
                } else if Instant::now() >= until {
                    break;
                }
                thread::sleep(TICK);
            }
        }
    }
    fn check_stop(&mut self, stop: &AtomicBool) -> Result<()> {
        if stop.load(Ordering::Acquire)
            && self.stopping.get_or_insert_with(Instant::now).elapsed() >= self.timeout
        {
            return Err("MQTT shutdown deadline exceeded");
        }
        Ok(())
    }
    fn event(
        &mut self,
        w: &mut Wire,
        event: Event,
        worker: &Worker,
        reader: &mut impl StateReader,
    ) -> Result<bool> {
        match event {
            Event::Incoming(Packet::ConnAck(a))
                if matches!(w.phase, Phase::Connecting) && !a.session_present =>
            {
                if self.stopping.is_some() {
                    w.phase = Phase::Draining;
                    return Ok(false);
                }
                w.subscribe(&self.topics, self.discovery.is_some())?;
                w.phase = Phase::Subscribing { id: None };
            }
            Event::Incoming(Packet::ConnAck(_)) => return Err("unexpected MQTT session"),
            Event::Outgoing(Outgoing::Subscribe(pkid)) => {
                let Phase::Subscribing { id } = &mut w.phase else {
                    return Err("unexpected MQTT subscription");
                };
                *id = Some(pkid);
            }
            Event::Incoming(Packet::SubAck(a)) => {
                w.check_subscription(&a, self.discovery.is_some())?;
                // Anything finished before this subscription belongs to the
                // previous connection. Cache its result before sampling state.
                self.complete(worker, None)?;
                if self.stopping.is_some() {
                    w.phase = Phase::Draining;
                } else {
                    if self.discovery.is_some() {
                        reader.before_discovery();
                    }
                    self.discover(w)?;
                    self.announce(w, reader, true)?;
                }
            }
            Event::Incoming(Packet::PubAck(_)) => match w.ack()? {
                Ack::Cleanup => reader.discovery_removed(),
                Ack::Discovery => {
                    if let Some(d) = &mut self.discovery {
                        reader.discovery_published(&d.components);
                        if d.messages.len() > 1 {
                            d.messages.remove(0);
                        }
                    }
                }
                Ack::Announce if self.stopping.is_none() => {
                    w.publish(&self.topics.availability, "online", true, Ack::Online)?;
                }
                Ack::Online if self.stopping.is_none() => {
                    if !matches!(w.phase, Phase::Announcing) {
                        return Err("unexpected online acknowledgment");
                    }
                    w.phase = Phase::Ready;
                    self.gate.ready();
                    w.flush_rejections(&self.topics.result)?;
                }
                Ack::Transition => {
                    let actual = self.state.as_ref().and_then(|s| s.profile.as_deref());
                    let (expired, next) = self.gate.release(actual);
                    if let Some(r) = expired {
                        w.json(&self.topics.result, &r, false, Ack::Normal)?
                    }
                    if let Some(cmd) = next {
                        self.dispatch(worker, cmd, w)?
                    }
                }
                Ack::Offline => w.disconnect()?,
                _ => (),
            },
            Event::Outgoing(Outgoing::Disconnect) if matches!(w.phase, Phase::Closing) => {
                return Ok(true);
            }
            Event::Incoming(Packet::Publish(p)) if self.stopping.is_none() => {
                self.receive(w, worker, reader, p)?
            }
            _ => (),
        }
        Ok(false)
    }
    fn discover(&self, w: &mut Wire) -> Result<()> {
        if let Some(d) = &self.discovery {
            for (i, v) in d.messages.iter().enumerate() {
                let ack = if i + 1 == d.messages.len() {
                    Ack::Discovery
                } else {
                    Ack::Normal
                };
                w.json(&self.topics.discovery, v, true, ack)?;
            }
        }
        Ok(())
    }
    fn announce(
        &mut self,
        w: &mut Wire,
        reader: &mut impl StateReader,
        initial: bool,
    ) -> Result<()> {
        self.refresh(w, reader, true)?;
        if self.state.is_none() {
            w.phase = Phase::WaitingForState {
                retry_at: Instant::now() + Duration::from_millis(500),
            };
            if initial {
                self.diagnostics(w)?
            }
            return Ok(());
        }
        w.phase = Phase::Announcing;
        // Defer online until the startup publications have actually arrived.
        // A stop while draining them can still go directly to offline.
        self.send_diagnostics(w, Ack::Announce)
    }
    fn diagnostics(&self, w: &mut Wire) -> Result<()> {
        self.send_diagnostics(w, Ack::Normal)
    }
    fn send_diagnostics(&self, w: &mut Wire, ack: Ack) -> Result<()> {
        let d = Diagnostics::new(
            self.config,
            env!("CARGO_PKG_VERSION"),
            self.session,
            self.duration,
            self.error,
            epoch(),
        );
        w.json(&self.topics.diagnostics, &d, true, ack)
    }
    fn refresh(
        &mut self,
        w: &mut Wire,
        reader: &mut impl StateReader,
        force: bool,
    ) -> Result<bool> {
        // Reconnect and birth can force a publication during an apply.
        // Never sample the partially changed desktop.
        if self.running {
            if force && let Some(s) = &self.state {
                w.json(&self.topics.state, s, true, Ack::Normal)?
            }
            return Ok(false);
        }
        let prior = (self.session, self.error);
        let fresh = reader.read().ok().and_then(|(t, session)| {
            self.session = session;
            self.observe(&t).ok()
        });
        let verified = fresh.is_some();
        let mut publish = force;
        if let Some(s) = fresh {
            publish |= self.state.as_ref().is_none_or(|old| s.changed_since(old));
            self.state = Some(s);
        } else if !matches!(self.error, Some((ErrorCode::Internal, _))) {
            self.error = Some((ErrorCode::Internal, epoch()));
        }
        if publish && let Some(s) = &self.state {
            w.json(&self.topics.state, s, true, Ack::Normal)?
        }
        if prior != (self.session, self.error) && matches!(w.phase, Phase::Ready) {
            self.diagnostics(w)?
        }
        Ok(verified)
    }
    fn observe(&self, t: &Topology) -> std::result::Result<State, PlanError> {
        State::observed(
            self.config,
            t,
            self.last.as_ref(),
            self.running,
            self.request.as_deref(),
            epoch(),
        )
    }
    fn receive(
        &mut self,
        w: &mut Wire,
        worker: &Worker,
        reader: &mut impl StateReader,
        p: Publish,
    ) -> Result<()> {
        if self.discovery.is_some() && p.topic == self.topics.birth {
            if &p.payload[..] == b"online" && w.birth.is_none() {
                w.birth = Some(Instant::now() + Duration::from_millis(fastrand::u64(0..=5000)));
            }
            return Ok(());
        }
        let input = if p.topic == self.topics.command {
            Input::Json
        } else if p.topic == self.topics.profile_set {
            Input::Profile
        } else {
            return Ok(());
        };
        // Clean session removes offline deliveries. Ignore live traffic until
        // all subscriptions and the retained online announcement are acknowledged.
        if matches!(w.phase, Phase::WaitingForState { .. })
            || (!matches!(w.phase, Phase::Ready) && !p.retain)
        {
            return Ok(());
        }
        let mode = if w.under_pressure() {
            StatusMode::Ignore
        } else if self.running {
            StatusMode::LastVerified
        } else {
            StatusMode::Read
        };
        let actual = self.state.as_ref().and_then(|s| s.profile.as_deref());
        let decision = match self
            .gate
            .delivery(input, &p.payload, p.retain, actual, p.dup, mode)
        {
            std::ops::ControlFlow::Break(decision) => decision,
            std::ops::ControlFlow::Continue(cmd) => {
                let observation = if !self.running && !self.refresh(w, reader, false)? {
                    Err(ErrorCode::Internal)
                } else {
                    Ok(self.state.as_ref().and_then(|s| s.profile.as_deref()))
                };
                let result = self.gate.answer_status(cmd, observation);
                return w.json(&self.topics.result, &result, false, Ack::Normal);
            }
        };
        match decision {
            GateDecision::Start(cmd) => self.dispatch(worker, cmd, w),
            GateDecision::Reply(r) | GateDecision::Waiting(Some(r)) => {
                // Only rejections, replays and superseded waiters reach here.
                if w.under_pressure() {
                    return Ok(());
                }
                if matches!(w.phase, Phase::Subscribing { .. } | Phase::Announcing) {
                    w.hold_rejection(r);
                    return Ok(());
                }
                w.json(&self.topics.result, &r, false, Ack::Normal)
            }
            _ => Ok(()),
        }
    }
    fn dispatch(&mut self, worker: &Worker, cmd: Command, w: &mut Wire) -> Result<()> {
        worker
            .jobs
            .try_send(cmd)
            .map_err(|_| "transition worker unavailable")?;
        self.running = true;
        if let Some(s) = &mut self.state {
            s.transitioning = true;
            s.ts = epoch();
            w.json(&self.topics.state, s, true, Ack::Normal)?;
        }
        Ok(())
    }
    fn complete(
        &mut self,
        worker: &Worker,
        mut online: Option<(&mut Wire, &mut dyn StateReader)>,
    ) -> Result<()> {
        let (cmd, outcome) = match worker.done.try_recv() {
            Ok(done) => done,
            Err(mpsc::TryRecvError::Empty) => return Ok(()),
            Err(_) => return Err("transition worker stopped"),
        };
        self.running = false;
        let (mut result, observation) = match outcome {
            Outcome::Applied { observed, .. } => (Ok(true), Some(observed)),
            Outcome::NoChange(o) => (Ok(false), Some(o)),
            Outcome::RolledBack { observed, .. } => (Err(ErrorCode::RolledBack), Some(observed)),
            Outcome::RecoveryFailed { observed, .. } => {
                (Err(ErrorCode::RecoveryFailed), Some(observed))
            }
            Outcome::Failed { duration, cause } => {
                self.duration = Some(duration.as_millis() as u64);
                (Err(code(cause)), None)
            }
        };
        self.request = Some(cmd.request_id.clone());
        if result.is_ok() {
            self.last = cmd
                .profile
                .as_deref()
                .and_then(|n| ProfileName::new(n).ok())
        }
        // Failures before apply (e.g. busy) have no engine observation.
        // Read again only in this case. A later read can never prove success.
        let failed_state = if observation.is_none() {
            online
                .as_mut()
                .and_then(|(_, reader)| reader.read().ok())
                .and_then(|(t, session)| {
                    self.session = session;
                    self.observe(&t).ok()
                })
        } else {
            None
        };
        let verified = observation
            .and_then(|o| {
                self.duration = Some(o.duration.as_millis() as u64);
                self.observe(&o.topology.ok()?).ok()
            })
            .or(failed_state);
        if verified.is_none() && result.is_ok() {
            result = Err(ErrorCode::Internal)
        }
        self.error = if verified.is_none() && online.is_some() {
            Some((ErrorCode::Internal, epoch()))
        } else {
            result.err().map(|e| (e, epoch()))
        };
        let actual = verified.as_ref().and_then(|s| s.profile.as_deref());
        let completed = self
            .gate
            .record_outcome(&cmd, result, actual, self.duration.unwrap_or_default())
            .expect("worker completes running command");
        if let Some(s) = verified {
            self.state = Some(s);
        } else if let Some(s) = &mut self.state {
            s.transitioning = false;
            s.ts = epoch();
        }
        if let Some((w, _)) = online {
            if let Some(s) = &self.state {
                w.json(&self.topics.state, s, true, Ack::Normal)?
            }
            w.json(&self.topics.result, &completed, false, Ack::Transition)?;
            self.diagnostics(w)?;
        } else {
            self.gate.release(None);
        }
        Ok(())
    }
}
fn code(cause: TransitionError) -> ErrorCode {
    use ErrorCode::*;
    match cause {
        TransitionError::Busy => Busy,
        TransitionError::Session(_) => SessionUnavailable,
        TransitionError::Backend(e) => match e.kind {
            BackendErrorKind::AccessDenied | BackendErrorKind::SessionUnavailable => {
                SessionUnavailable
            }
            BackendErrorKind::ValidationFailed => ValidationFailed,
            _ => Internal,
        },
        TransitionError::Plan(p) => match p {
            PlanError::Missing(_) | PlanError::SnapshotMissing => DisplayMissing,
            PlanError::Ambiguous { .. } | PlanError::SnapshotAmbiguous => DisplayAmbiguous,
            PlanError::Unexpected(_) => UnexpectedDisplay,
            PlanError::UnknownProfile => UnknownProfile,
            _ => Internal,
        },
        _ => Internal,
    }
}
