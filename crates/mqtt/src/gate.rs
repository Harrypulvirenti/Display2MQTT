use crate::*;
use display2mqtt_core::Config;
use std::{collections::VecDeque, ops::ControlFlow, time::Duration};

const CLOCK_SKEW: Duration = Duration::from_secs(2);
const LIMIT: usize = 256;
const WINDOW: Duration = Duration::from_secs(600);

/// Sample both clocks together. Use a fixed monotonic origin for the gate lifetime.
#[derive(Clone, Copy, Debug)]
pub struct GateTime {
    pub epoch_ms: u64,
    pub elapsed: Duration,
}

/// Publish the completed result and any expired waiter's result in that order.
/// Only a command returned in next may start.
#[derive(Debug)]
#[must_use]
pub struct Completion {
    pub completed: CommandResult,
    pub expired: Option<CommandResult>,
    pub next: Option<Command>,
}

#[derive(Clone, Copy)]
pub(crate) enum StatusMode {
    Ignore,
    LastVerified,
    Read,
}

struct Seen {
    executed: bool,
    id: String,
    accepted_at: Duration,
    result: Option<CommandResult>,
}

#[derive(Debug)]
pub enum GateDecision {
    Start(Command),
    Waiting(Option<CommandResult>),
    Silent,
    Reply(CommandResult),
}
/// Keep this gate for the daemon lifetime, across transport reconnects.
/// The generator supplies a fresh request ID for each plain-text message.
pub struct CommandGate<'a, C, G> {
    config: &'a Config,
    clock: C,
    generate: G,
    ready_since: Option<Duration>,
    running: Option<Command>,
    waiting: Option<Command>,
    seen: VecDeque<Seen>,
    // Each read spends one second of credit. Keep fractional replenishment.
    credit: Duration,
    sampled_at: Duration,
}
impl<'a, C: Fn() -> GateTime, G: FnMut() -> String> CommandGate<'a, C, G> {
    pub fn new(config: &'a Config, clock: C, generate: G) -> Self {
        Self {
            config,
            clock,
            generate,
            ready_since: None,
            running: None,
            waiting: None,
            seen: VecDeque::new(),
            credit: Duration::from_secs(2),
            sampled_at: Duration::ZERO,
        }
    }
    pub(crate) fn ready(&mut self) {
        self.ready_since = Some((self.clock)().elapsed);
    }
    pub(crate) fn cancel_waiter(&mut self, actual: Option<&str>) -> Option<CommandResult> {
        let waiter = self.waiting.take()?;
        let r = waiter.result(
            Err(ErrorCode::Cancelled),
            actual,
            0,
            (self.clock)().epoch_ms,
        );
        self.record(&r);
        Some(r)
    }
    pub fn receive(
        &mut self,
        input: Input,
        bytes: &[u8],
        retained: bool,
        actual: Option<&str>,
    ) -> GateDecision {
        let mode = if self.running.is_some() {
            StatusMode::LastVerified
        } else {
            StatusMode::Read
        };
        match self.delivery(input, bytes, retained, actual, false, mode) {
            ControlFlow::Break(decision) => decision,
            ControlFlow::Continue(cmd) => GateDecision::Reply(self.answer_status(cmd, Ok(actual))),
        }
    }
    pub(crate) fn answer_status(
        &mut self,
        cmd: Command,
        observation: Result<Option<&str>, ErrorCode>,
    ) -> CommandResult {
        let r = cmd.result(
            observation.map(|_| false),
            observation.ok().flatten(),
            0,
            (self.clock)().epoch_ms,
        );
        self.record(&r);
        r
    }

    /// Only a new, admitted status needs an observation from the caller.
    pub(crate) fn delivery(
        &mut self,
        input: Input,
        bytes: &[u8],
        retained: bool,
        actual: Option<&str>,
        duplicate: bool,
        status: StatusMode,
    ) -> ControlFlow<GateDecision, Command> {
        use ControlFlow::Break;
        use GateDecision::*;
        let GateTime {
            epoch_ms: now,
            elapsed,
        } = (self.clock)();
        let limit = match input {
            Input::Json => 1024,
            Input::Profile => 64,
        };
        if retained || bytes.len() > limit {
            let code = if retained {
                ErrorCode::RetainedCommand
            } else {
                ErrorCode::PayloadTooLarge
            };
            return Break(Reply(Envelope::default().reject(code, actual, now)));
        }
        let envelope = Envelope::parse(input, bytes, &mut self.generate);
        self.seen.retain(|entry| {
            entry.result.is_none()
                || self
                    .running
                    .as_ref()
                    .is_some_and(|c| c.request_id == entry.id)
                || elapsed.saturating_sub(entry.accepted_at) < WINDOW
        });
        if let Some(entry) = self
            .seen
            .iter()
            .find(|e| Some(&e.id) == envelope.id.as_ref())
        {
            return Break(entry.result.clone().map_or(Silent, Reply));
        }
        // A retransmission may refer to a packet discarded during startup.
        // Only a known request ID can safely replay a cached result.
        if duplicate {
            return Break(Silent);
        }
        let cmd = match envelope.validate(self.config, now) {
            Ok(cmd) => cmd,
            Err(e) => return Break(Reply(envelope.reject(e, actual, now))),
        };
        // Replay lookup comes first. A retry of a known ID may still get
        // its cached result, but never start a second transition.
        if cmd.action != Action::Status
            && let (Some(issued), Some(ready)) = (cmd.issued_at, self.ready_since)
            && Duration::from_millis(now.saturating_sub(issued))
                > elapsed.saturating_sub(ready).saturating_add(CLOCK_SKEW)
        {
            return Break(Reply(envelope.reject(ErrorCode::Stale, actual, now)));
        }
        let is_status = cmd.action == Action::Status;
        if is_status && matches!(status, StatusMode::Ignore) {
            return Break(Silent);
        }
        // Select an entry before spending read credit, but evict only after
        // admission. Neither kind of busy response changes replay history.
        let evict = (self.seen.len() == LIMIT).then(|| {
            self.seen
                .iter()
                .enumerate()
                .filter(|(_, e)| {
                    e.result.is_some() && self.running.as_ref().is_none_or(|c| c.request_id != e.id)
                })
                .min_by_key(|(_, e)| e.executed)
                .expect("at most two live entries")
                .0
        });
        if is_status {
            let busy = if evict.is_some_and(|i| self.seen[i].executed) {
                Some("No room in request history for status")
            } else if matches!(status, StatusMode::Read) && !self.take_read(elapsed) {
                Some("Status read limit reached")
            } else {
                None
            };
            if let Some(message) = busy {
                let mut r = envelope.reject(ErrorCode::Busy, None, now);
                r.error = Some(CommandError {
                    code: ErrorCode::Busy,
                    message,
                });
                return Break(Reply(r));
            }
        }
        if let Some(i) = evict {
            self.seen.remove(i);
        }
        self.seen.push_back(Seen {
            executed: false,
            id: cmd.request_id.clone(),
            accepted_at: elapsed,
            result: None,
        });
        if is_status {
            return ControlFlow::Continue(cmd);
        }
        if self.running.is_none() {
            self.running = Some(cmd.clone());
            return Break(Start(cmd));
        }
        Break(Waiting(self.waiting.replace(cmd).map(|old| {
            let r = old.result(Err(ErrorCode::Superseded), actual, 0, now);
            self.record(&r);
            r
        })))
    }
    fn take_read(&mut self, elapsed: Duration) -> bool {
        self.credit = self
            .credit
            .saturating_add(elapsed.saturating_sub(self.sampled_at))
            .min(Duration::from_secs(2));
        self.sampled_at = elapsed;
        let Some(left) = self.credit.checked_sub(Duration::from_secs(1)) else {
            return false;
        };
        self.credit = left;
        true
    }

    fn record(&mut self, result: &CommandResult) -> &mut Seen {
        let entry = self
            .seen
            .iter_mut()
            .find(|e| Some(&e.id) == result.request_id.as_ref())
            .expect("accepted command");
        entry.result = Some(result.clone());
        entry
    }
    /// Complete only the running command after read-back. Ok(false) means
    /// the engine found the state already matched. Publish state before success.
    pub fn finish(
        &mut self,
        cmd: &Command,
        outcome: Result<bool, ErrorCode>,
        actual: Option<&str>,
        duration_ms: u64,
    ) -> Option<Completion> {
        let completed = self.record_outcome(cmd, outcome, actual, duration_ms)?;
        let (expired, next) = self.release(actual);
        Some(Completion {
            completed,
            expired,
            next,
        })
    }

    /// Retain the running slot until the corresponding result PUBACK.
    pub(crate) fn record_outcome(
        &mut self,
        cmd: &Command,
        outcome: Result<bool, ErrorCode>,
        actual: Option<&str>,
        duration_ms: u64,
    ) -> Option<CommandResult> {
        if self.running.as_ref() != Some(cmd) {
            return None;
        }
        let now = (self.clock)().epoch_ms;
        let completed = cmd.result(outcome, actual, duration_ms, now);
        self.record(&completed).executed = true;
        Some(completed)
    }
    pub(crate) fn release(
        &mut self,
        actual: Option<&str>,
    ) -> (Option<CommandResult>, Option<Command>) {
        let now = (self.clock)().epoch_ms;
        // A waiter was already accepted. Cache its expiry just like success
        // or supersession, and only promote a command that is still fresh.
        let expired = self
            .waiting
            .take_if(|waiter| {
                self.config
                    .mqtt
                    .as_ref()
                    .is_some_and(|mqtt| waiter.stale(now, mqtt.max_command_age_s))
            })
            .map(|waiter| {
                let stale = waiter.result(Err(ErrorCode::Stale), actual, 0, now);
                self.record(&stale);
                stale
            });
        self.running = self.waiting.take();
        (expired, self.running.clone())
    }
}

#[test]
fn fresh_command_after_clock_rollback() {
    let c = Config::parse(include_str!("../../../config/example.toml")).unwrap();
    let time = std::cell::Cell::new(GateTime {
        epoch_ms: 100_000,
        elapsed: Duration::from_secs(1),
    });
    let mut g = CommandGate::new(&c, || time.get(), || panic!());
    g.ready();
    time.set(GateTime {
        epoch_ms: 50_000,
        elapsed: Duration::from_secs(2),
    });
    assert!(matches!(
        g.receive(
            Input::Json,
            br#"{"action":"apply","profile":"gaming","request_id":"fresh","issued_at":50000}"#,
            false,
            None
        ),
        GateDecision::Start(_)
    ));
}

#[test]
fn command_age_allows_clock_skew_since_ready() {
    let c = Config::parse(include_str!("../../../config/example.toml")).unwrap();
    let receive = |issued: u64, elapsed: u64| {
        let time = std::cell::Cell::new(GateTime {
            epoch_ms: 100_000,
            elapsed: Duration::from_secs(5),
        });
        let mut gate = CommandGate::new(&c, || time.get(), || panic!());
        gate.ready();
        time.set(GateTime {
            epoch_ms: 100_000 + elapsed,
            elapsed: Duration::from_millis(5_000 + elapsed),
        });
        let payload = format!(
            r#"{{"action":"apply","profile":"gaming","request_id":"new","issued_at":{issued}}}"#
        );
        gate.receive(Input::Json, payload.as_bytes(), false, None)
    };

    // The epoch clock can round down by one millisecond at startup.
    assert!(matches!(receive(99_999, 0), GateDecision::Start(_)));
    assert!(matches!(receive(98_000, 500), GateDecision::Start(_)));
    let GateDecision::Reply(result) = receive(97_999, 500) else {
        panic!("accepted a command issued 2001 ms before ready");
    };
    assert_eq!(result.error.unwrap().code, ErrorCode::Stale);
}
