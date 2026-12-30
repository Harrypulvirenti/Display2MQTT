use crate::{
    output::{Problem, error},
    runtime::{Device, Runtime},
    watchdog::Supervisor,
};
use display2mqtt_core::*;
use display2mqtt_windows::WindowsBackend;
use std::{cell::RefCell, rc::Rc};

struct Native {
    last: RefCell<Option<Topology>>,
    supervisor: Rc<Supervisor>,
}
pub fn open(changes: bool, emergency: bool) -> Result<Runtime, Problem> {
    let (dir, no_state) = match display2mqtt_windows::state_dir(changes) {
        Ok(dir) => (dir, false),
        Err(_) if emergency => (Default::default(), true),
        Err(_) => return Err(error(1, crate::runtime::STATE_ADVICE)),
    };
    Ok(with_dir(dir, no_state))
}
pub fn with_dir(dir: std::path::PathBuf, no_state: bool) -> Runtime {
    let supervisor = Rc::new(Supervisor::default());
    Runtime {
        backend: Box::new(Native {
            last: RefCell::default(),
            supervisor: supervisor.clone(),
        }),
        dir,
        supervisor,
        watching: false,
        no_state,
        busy: false,
    }
}
impl Device for Native {
    fn last_read(&self) -> Option<Topology> {
        self.last.borrow().clone()
    }
}
impl DisplayBackend for Native {
    fn topology(&self) -> Result<Topology, BackendError> {
        let t = WindowsBackend.topology()?;
        self.last.replace(Some(t.clone()));
        Ok(t)
    }
    fn modes(&self, k: &OutputKey) -> Result<Option<Vec<DisplayMode>>, BackendError> {
        WindowsBackend.modes(k)
    }
    fn validate(&self, p: &Plan) -> Result<(), BackendError> {
        WindowsBackend.validate(p)
    }
    fn apply(&self, p: &Plan, s: Persistence) -> Result<(), BackendError> {
        WindowsBackend.checked_submit(p, Some(s), || {
            s != Persistence::Temporary || self.supervisor.can_submit()
        })
    }
    fn extend_all(&self) -> Result<(), BackendError> {
        WindowsBackend.extend_all()
    }
    fn session(&self) -> Result<SessionState, BackendError> {
        WindowsBackend.session()
    }
}
