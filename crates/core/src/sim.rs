//! Deterministic simulator. The next step waits for its corresponding operation.
use crate::*;
use std::{cell::RefCell, collections::VecDeque};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimCall {
    Topology,
    Modes(OutputKey),
    Validate(Plan),
    Apply(Plan, Persistence),
    ExtendAll,
    Session,
}
#[derive(Debug, Clone)]
pub enum SimStep {
    Topology(Topology),
    Rekey,
    Modes(Option<Vec<DisplayMode>>),
    Session(SessionState),
    Fail(BackendError),
    Partial(Topology),
    Disappear(OutputKey),
    Adjust(OutputKey, DisplayMode),
    Pass(Operation),
    Panic(Operation),
}
impl SimStep {
    fn operation(&self) -> Operation {
        match self {
            Self::Topology(_) | Self::Rekey => Operation::Topology,
            Self::Modes(_) => Operation::Modes,
            Self::Session(_) => Operation::Session,
            Self::Fail(e) => e.operation,
            Self::Partial(_) | Self::Disappear(_) | Self::Adjust(..) => Operation::Apply,
            Self::Pass(op) | Self::Panic(op) => *op,
        }
    }
}
pub struct SimBackend {
    current: RefCell<Topology>,
    steps: RefCell<VecDeque<SimStep>>,
    captures: RefCell<Vec<(OutputIdentity, Preferences)>>,
    calls: RefCell<Vec<SimCall>>,
}
fn changed(operation: Operation) -> BackendError {
    BackendError {
        operation,
        kind: BackendErrorKind::TopologyChanged,
        code: None,
    }
}
impl SimBackend {
    pub fn new(t: Topology) -> Self {
        Self {
            current: RefCell::new(t),
            steps: RefCell::default(),
            captures: RefCell::default(),
            calls: RefCell::default(),
        }
    }
    pub fn push(&self, s: SimStep) {
        self.steps.borrow_mut().push_back(s)
    }
    /// Inspect a crash boundary without consuming a scripted topology step.
    pub fn current_topology(&self) -> Topology {
        self.current.borrow().clone()
    }
    pub fn calls(&self) -> Vec<SimCall> {
        self.calls.borrow().clone()
    }
    // Runtime keys can change between deactivation and reactivation.
    fn captured(&self, identity: &OutputIdentity) -> Preferences {
        self.captures
            .borrow()
            .iter()
            .find(|(id, _)| id == identity)
            .map(|(_, prefs)| *prefs)
            .unwrap_or_default()
    }

    fn next(&self, op: Operation, call: SimCall) -> Result<Option<SimStep>, BackendError> {
        self.calls.borrow_mut().push(call);
        let step = self
            .steps
            .borrow_mut()
            .pop_front_if(|s| s.operation() == op);
        match step {
            Some(SimStep::Fail(e)) => Err(e),
            Some(SimStep::Panic(_)) => panic!("simulated {op:?} panic"),
            _ => Ok(step),
        }
    }
    fn check(&self, p: &Plan, op: Operation) -> Result<(), BackendError> {
        p.check_current(&self.current.borrow())
            .map_err(|_| changed(op))
    }
}
impl DisplayBackend for SimBackend {
    fn topology(&self) -> Result<Topology, BackendError> {
        let step = self.next(Operation::Topology, SimCall::Topology)?;
        let mut t = self.current.borrow_mut();
        match step {
            Some(SimStep::Topology(new)) => *t = new,
            Some(SimStep::Rekey) => {
                for o in &mut t.outputs {
                    let (a, b) = o.key.backend_parts();
                    o.key = OutputKey::new(a.wrapping_add(1), b.wrapping_add(1));
                }
            }
            _ => {}
        }
        Ok(t.clone())
    }
    fn modes(&self, key: &OutputKey) -> Result<Option<Vec<DisplayMode>>, BackendError> {
        let step = self.next(Operation::Modes, SimCall::Modes(*key))?;
        let t = self.current.borrow();
        let o = t
            .outputs
            .iter()
            .find(|o| o.key == *key)
            .ok_or_else(|| changed(Operation::Modes))?;
        if let Some(SimStep::Modes(m)) = step {
            return Ok(m);
        }
        Ok(o.active.as_ref().map(|a| vec![a.mode]))
    }
    fn validate(&self, p: &Plan) -> Result<(), BackendError> {
        self.next(Operation::Validate, SimCall::Validate(p.clone()))?;
        self.check(p, Operation::Validate)
    }
    fn apply(&self, p: &Plan, persistence: Persistence) -> Result<(), BackendError> {
        let step = self.next(Operation::Apply, SimCall::Apply(p.clone(), persistence))?;
        if let Some(SimStep::Disappear(k)) = step {
            self.current.borrow_mut().outputs.retain(|o| o.key != k);
        }
        self.check(p, Operation::Apply)?;
        let mut t = self.current.borrow_mut();
        if let Some(SimStep::Partial(actual)) = step {
            *t = actual;
            return Ok(());
        }
        for o in &mut t.outputs {
            let live = o.active.as_ref().and_then(|a| a.preferences);
            let Some(wanted) = p.outputs().iter().find(|v| v.key == o.key) else {
                if let Some(prefs) = live {
                    let mut captures = self.captures.borrow_mut();
                    captures.retain(|(id, _)| id != &o.identity);
                    captures.push((o.identity.clone(), prefs));
                }
                o.active = None;
                continue;
            };
            let mut state = wanted.state.clone();
            state.preferences = Some(
                state
                    .preferences
                    .or(live)
                    .unwrap_or_else(|| self.captured(&o.identity)),
            );
            o.active = Some(state);
            if let (Some(SimStep::Adjust(k, m)), Some(a)) = (&step, &mut o.active)
                && *k == o.key
            {
                a.mode = *m;
                a.timing = None;
            }
        }
        Ok(())
    }
    fn extend_all(&self) -> Result<(), BackendError> {
        self.next(Operation::ExtendAll, SimCall::ExtendAll)?;
        let mut t = self.current.borrow().clone();
        if t.outputs.is_empty() {
            return Err(changed(Operation::ExtendAll));
        }
        let mut x = 0i64;
        for (i, o) in t.outputs.iter_mut().enumerate() {
            let a = o.active.get_or_insert_with(|| ActiveState {
                mode: DisplayMode {
                    resolution: Resolution {
                        width: 1920,
                        height: 1080,
                    },
                    refresh: RefreshRate::new(60, 1).unwrap(),
                },
                preferences: Some(self.captured(&o.identity)),
                timing: None,
                position: Position::default(),
                primary: false,
            });
            a.primary = i == 0;
            a.position = Position {
                x: x.try_into().map_err(|_| changed(Operation::ExtendAll))?,
                y: 0,
            };
            x += i64::from(a.mode.resolution.width);
        }
        *self.current.borrow_mut() = t;
        Ok(())
    }
    fn session(&self) -> Result<SessionState, BackendError> {
        match self.next(Operation::Session, SimCall::Session)? {
            Some(SimStep::Session(s)) => Ok(s),
            _ => Ok(SessionState::Console),
        }
    }
}
