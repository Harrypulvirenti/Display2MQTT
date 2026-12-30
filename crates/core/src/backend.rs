use crate::{DisplayMode, OutputKey, Plan, Topology};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Persistence {
    Temporary,
    Save,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    Console,
    Remote,
    Disconnected,
    Unknown,
}
impl SessionState {
    pub fn can_change(self) -> bool {
        self == Self::Console
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Topology,
    Modes,
    Validate,
    Apply,
    ExtendAll,
    Session,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendErrorKind {
    SessionUnavailable,
    AccessDenied,
    ValidationFailed,
    TopologyChanged,
    Unsupported,
    Failure,
}

/// Structured diagnostics only. Never accept native messages containing identifiers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendError {
    pub operation: Operation,
    pub kind: BackendErrorKind,
    pub code: Option<u32>,
}
impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:?}: {}",
            self.operation,
            match self.kind {
                BackendErrorKind::SessionUnavailable => "use an interactive console session",
                BackendErrorKind::AccessDenied =>
                    "access denied, check the console session and parent sandbox",
                BackendErrorKind::ValidationFailed => "configuration refused",
                BackendErrorKind::TopologyChanged => "display topology changed",
                BackendErrorKind::Unsupported => "operation unsupported",
                BackendErrorKind::Failure => "backend failure",
            }
        )?;
        if let Some(code) = self.code {
            write!(f, " (code {code})")?
        }
        Ok(())
    }
}
impl std::error::Error for BackendError {}
pub trait DisplayBackend {
    fn topology(&self) -> Result<Topology, BackendError>;
    fn modes(&self, output: &OutputKey) -> Result<Option<Vec<DisplayMode>>, BackendError>;
    fn validate(&self, plan: &Plan) -> Result<(), BackendError>;
    fn apply(&self, plan: &Plan, persistence: Persistence) -> Result<(), BackendError>;
    fn extend_all(&self) -> Result<(), BackendError>;
    fn session(&self) -> Result<SessionState, BackendError>;
}
