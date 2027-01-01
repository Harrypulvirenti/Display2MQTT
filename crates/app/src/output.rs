use display2mqtt_core::*;
use serde_json::{Value, json};
use std::process::ExitCode;

pub struct Problem(pub u8, pub String);
pub fn error(code: u8, message: impl Into<String>) -> Problem {
    Problem(code, message.into())
}
pub fn backend(e: BackendError) -> Problem {
    failure(TransitionError::Backend(e), None)
}
pub fn planning(e: PlanError, t: &Topology) -> Problem {
    failure(TransitionError::Plan(e), Some(t))
}

pub fn label(i: &OutputIdentity) -> String {
    format!(
        "{} ({})",
        i.friendly_name.as_deref().unwrap_or("Unnamed display"),
        i.hardware_id.as_deref().unwrap_or("unknown hardware ID")
    )
}
pub fn mode(m: DisplayMode) -> String {
    format!(
        "{}x{} @ {} Hz",
        m.resolution.width, m.resolution.height, m.refresh
    )
}

// The sole exit policy for engine results and their typed causes.
pub fn outcome(result: Result<&Outcome, &TransitionError>) -> u8 {
    use TransitionError as E;
    match result {
        Ok(Outcome::NoChange(_) | Outcome::Applied { .. }) => 0,
        Ok(Outcome::RolledBack {
            cause: E::Expired, ..
        }) => 0,
        Ok(Outcome::RolledBack { .. }) => 6,
        Ok(Outcome::RecoveryFailed { .. }) => 7,
        Ok(Outcome::Failed { cause, .. }) | Err(cause) => match cause {
            E::Busy => 9,
            E::Session(_) => 8,
            E::Backend(b) => match b.kind {
                BackendErrorKind::AccessDenied | BackendErrorKind::SessionUnavailable => 8,
                BackendErrorKind::TopologyChanged => 4,
                BackendErrorKind::ValidationFailed => 5,
                BackendErrorKind::Unsupported | BackendErrorKind::Failure => 1,
            },
            E::Plan(p) => match p {
                PlanError::UnknownProfile | PlanError::DoubleMatch(..) | PlanError::Invalid(_) => 3,
                PlanError::Missing(_)
                | PlanError::Ambiguous { .. }
                | PlanError::Unexpected(_)
                | PlanError::Clone
                | PlanError::SnapshotUnidentified
                | PlanError::SnapshotMissing
                | PlanError::SnapshotAmbiguous => 4,
            },
            E::Changed => 4,
            E::MissingSnapshot => 3,
            E::Storage(_)
            | E::Mismatch
            | E::Panicked
            | E::WatchdogUnavailable
            | E::Expired
            | E::LockUnavailable
            | E::Interrupted
            | E::Unfinished => 1,
        },
    }
}
pub fn failure(e: TransitionError, t: Option<&Topology>) -> Problem {
    describe(e, t, None)
}
pub fn configured(e: PlanError, t: &Topology, c: &Config) -> Problem {
    describe(TransitionError::Plan(e), Some(t), Some(c))
}
pub fn describe(e: TransitionError, t: Option<&Topology>, config: Option<&Config>) -> Problem {
    let code = outcome(Err(&e));
    let name = |k: OutputKey| {
        t.and_then(|t| t.outputs.iter().find(|o| o.key == k))
            .map(|o| label(&o.identity))
            .unwrap_or_else(|| "unidentified display".into())
    };
    use TransitionError as E;
    let msg = match e {
        E::Busy => "Another transition is running. Answer the test, wait for its deadline, or use restore --extend. If the previous command is suspended, resume it or close its console to release the slot.".into(),
        E::Session(s) => format!("{s:?} session. Use the interactive console"),
        E::Backend(b) => b.to_string(),
        E::Plan(PlanError::Ambiguous {
            alias,
            candidates,
            field,
        }) => format!(
            "Ambiguous display {}: {}. Check {field}",
            alias.as_str(),
            candidates
                .into_iter()
                .map(name)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        E::Plan(PlanError::Unexpected(k)) => format!("Unexpected active display {}", name(k)),
        E::Plan(PlanError::Missing(alias)) => {
            let hw = config
                .and_then(|c| c.displays.get(&alias))
                .and_then(|r| r.hardware_id.as_deref())
                .unwrap_or("unknown hardware ID");
            format!("Missing display {} ({hw})", alias.as_str())
        }
        E::Plan(p) => p.to_string(),
        E::Storage(StorageError::Io(std::io::ErrorKind::PermissionDenied)) => {
            crate::runtime::STATE_ADVICE.into()
        }
        E::Storage(s) => format!("Transition storage error: {s:?}"),
        E::MissingSnapshot => "No saved layout available".into(),
        E::Changed => "Connected displays changed".into(),
        E::Mismatch => "Read-back did not match the requested layout".into(),
        E::Panicked => "Transition interrupted by an internal error".into(),
        E::WatchdogUnavailable => crate::watchdog::ADVICE.into(),
        E::Expired => "Confirmation deadline elapsed".into(),
        E::LockUnavailable => "Cannot open the transition mutex. Mixing elevated and normal consoles can cause this. Retry from a normal console as the same user.".into(),
        E::Interrupted => "Interrupted transition".into(),
        E::Unfinished => "Unfinished transition".into(),
    };
    error(code, msg)
}

// Escape each untrusted line before adding the CLI's own line boundaries.
// Per-character debug escaping also makes combining and format marks visible.
fn terminal(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            ' '..='~' => out.push(ch),
            '\u{115f}' | '\u{1160}' | '\u{2800}' | '\u{3164}' | '\u{ffa0}' => {
                out.extend(ch.escape_unicode())
            }
            _ => out.extend(ch.escape_debug()),
        }
    }
    out
}
pub fn diagnostic(message: &str) {
    use std::io::Write;
    // A closed diagnostic pipe must never interrupt a pending restoration.
    let _ = writeln!(std::io::stderr().lock(), "{}", terminal(message));
}

#[derive(Default)]
pub struct Report {
    pub data: Value,
    text: String,
    pub problem: Option<Problem>,
}
impl Report {
    pub fn new(text: impl Into<String>, data: Value) -> Self {
        Self {
            text: terminal(&text.into()),
            data,
            problem: None,
        }
    }
    pub fn failure(e: Problem) -> Self {
        let mut report = Self::default();
        if e.1 == crate::password::BUSY {
            report.data["code"] = json!("password_busy");
        }
        Self {
            problem: Some(e),
            ..report
        }
    }
    pub fn line(&mut self, s: impl AsRef<str>) {
        if !self.text.is_empty() {
            self.text.push('\n');
        }
        self.text.push_str(&terminal(s.as_ref()));
    }
    pub fn displays(&mut self, t: &Topology, verbose: bool) {
        let mut rows = vec![];
        for o in &t.outputs {
            let i = &o.identity;
            let mut row = json!({"name":i.friendly_name,"hardware_id":i.hardware_id,"technology":i.technology,"connector_instance":i.connector_instance,"active":o.active.is_some(),"hdr":o.hdr_enabled});
            let mut line = format!("{} {:?}", label(i), i.technology);
            if let Some(a) = &o.active {
                row["mode"] = json!(a.mode);
                row["position"] = json!(a.position);
                row["primary"] = json!(a.primary);
                line += &format!(
                    " {} [{}, {}]{}",
                    mode(a.mode),
                    a.position.x,
                    a.position.y,
                    if a.primary { " primary" } else { "" }
                );
            } else {
                line += " off";
            }
            if verbose && let Some(p) = &i.device_path {
                row["device_path"] = json!(p);
                line += &format!(" {p}");
            }
            self.line(line);
            rows.push(row);
        }
        self.data["displays"] = Value::Array(rows);
    }
    pub fn print(mut self, json: bool) -> ExitCode {
        let mut code = 0;
        if let Some(Problem(n, message)) = self.problem {
            code = n;
            self.data["error"] = json!(message);
            diagnostic(&message);
        }
        if json {
            self.data["schema_version"] = json!(1);
            self.data["exit_code"] = json!(code);
            use std::io::Write;
            let _ = writeln!(std::io::stdout().lock(), "{}", self.data);
        } else if !self.text.is_empty() {
            println!("{}", self.text.trim_end());
        }
        ExitCode::from(code)
    }
}
