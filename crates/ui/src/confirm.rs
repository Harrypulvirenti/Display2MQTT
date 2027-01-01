use crate::adapter::{self, INVALID, Response};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub fn center((x, y): (i32, i32), (w, h): (u32, u32), (a, b): (u32, u32)) -> Option<(i32, i32)> {
    Some((
        x.checked_add((w.checked_sub(a)? / 2) as i32)?,
        y.checked_add((h.checked_sub(b)? / 2) as i32)?,
    ))
}

fn deadline(v: &Value, name: &str) -> Response<Instant> {
    let ms = v["remaining_ms"]
        .as_u64()
        .filter(|n| (1..=15000).contains(n))
        .ok_or(INVALID)?;
    if v["schema_version"] != 1
        || v["profile"] != name
        || v["event"] != "confirmation_required"
        || v.get("exit_code").is_some()
    {
        return Err(INVALID);
    }
    Ok(Instant::now() + Duration::from_millis(ms))
}

// The reader revokes the ticket as soon as the progress stream ends.
// Dropping an unanswered ticket closes stdin, including on UI callback errors.
pub struct Ticket {
    pub until: Instant,
    sent: Arc<AtomicBool>,
    input: Arc<Mutex<Option<ChildStdin>>>,
}
impl Ticket {
    #[cfg(all(test, unix, feature = "pictures"))]
    pub(crate) fn observe_pipe(&self) -> impl Fn() -> bool + use<> {
        let input = self.input.clone();
        move || input.lock().unwrap().is_some()
    }
    // After Keep is withdrawn, a stuck extension must never prolong the test.
    pub fn withdraw(self) -> std::sync::mpsc::Sender<()> {
        let (release, wait) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let _ = wait.recv_timeout(self.until.saturating_duration_since(Instant::now()));
            drop(self);
        });
        release
    }
    pub fn answer(self, keep: bool) -> Response<()> {
        let mut guard = self.input.lock().map_err(|_| INVALID)?;
        let mut pipe = guard.take().ok_or(INVALID)?;
        if keep && Instant::now() < self.until {
            pipe.write_all(b"keep\n").map_err(|_| INVALID)?;
            self.sent.store(true, Ordering::Release);
        }
        Ok(())
    }
}
impl Drop for Ticket {
    fn drop(&mut self) {
        if let Ok(mut p) = self.input.lock() {
            p.take();
        }
    }
}

fn line(reader: &mut impl BufRead, limit: u64) -> Response<Vec<u8>> {
    let mut b = Vec::new();
    reader
        .take(limit + 1)
        .read_until(b'\n', &mut b)
        .map_err(|_| INVALID)?;
    if b.len() as u64 > limit || b.last() != Some(&b'\n') {
        return Err(INVALID);
    }
    Ok(b)
}
#[derive(Default)]
pub struct Placement(pub Option<Instant>);
impl Placement {
    pub fn valid(&mut self, found: bool, now: Instant) -> bool {
        if found {
            self.0 = None;
            return true;
        }
        now.duration_since(*self.0.get_or_insert(now)) < Duration::from_secs(2)
    }
}
#[cfg(test)]
#[test]
fn monitor_grace_resets() {
    let mut p = Placement::default();
    let t = Instant::now();
    let sec = Duration::from_secs(1);
    assert!(p.valid(false, t));
    assert!(p.valid(false, t + sec));
    assert!(p.valid(true, t + sec));
    assert!(p.valid(false, t + 2 * sec));
    assert!(!p.valid(false, t + 4 * sec));
}
pub const KEPT: &str = crate::text::KEPT;
pub const UNSAVED: &str = crate::text::KEPT_UNSAVED;
pub fn switch(
    mut cmd: Command,
    name: &str,
    slow: &dyn Fn(),
    show: impl FnOnce(Ticket),
) -> Response<&'static str> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|_| adapter::MISSING)?;
    let input = child.stdin.take().ok_or(INVALID)?;
    let out = child.stdout.take().ok_or(INVALID)?;
    let err = child.stderr.take().ok_or(INVALID)?;
    let stderr = thread::spawn(move || adapter::bounded(err, 65536));
    let name = name.to_owned();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let sent = Arc::new(AtomicBool::new(false));
    let receipt = sent.clone();
    let reader = thread::spawn(move || {
        let mut r = BufReader::new(out);
        let first = line(&mut r, 1048576)?;
        let v: Value = serde_json::from_slice(&first).map_err(|_| INVALID)?;
        let result = if v.get("event").is_some() {
            if first.len() > 16384 {
                return Err(INVALID);
            }
            let until = deadline(&v, &name)?;
            let input = Arc::new(Mutex::new(Some(input)));
            tx.send(Ticket {
                sent,
                until,
                input: input.clone(),
            })
            .map_err(|_| INVALID)?;
            let final_line = line(&mut r, 1048576);
            input.lock().map_err(|_| INVALID)?.take();
            final_line?
        } else {
            drop(input);
            first
        };
        drop(tx);
        adapter::bounded(r, 0)?;
        Ok(result)
    });
    if let Ok(ticket) = rx.recv_timeout(Duration::from_secs(30)) {
        show(ticket);
    }
    drop(rx);
    let code = adapter::wait(
        &mut child,
        Duration::from_secs(60),
        adapter::Deadline::Changing(slow),
    )?;
    let result = reader.join().map_err(|_| INVALID)??;
    stderr.join().map_err(|_| INVALID)??;
    let v = adapter::decode(&result, code)?;
    outcome(&v, receipt.load(Ordering::Acquire))
}
pub const WARNING: &str = crate::text::KEPT_WARNING;
pub const UNKNOWN: &str = crate::text::UNKNOWN_LAYOUT;
fn outcome(v: &Value, sent: bool) -> Response<&'static str> {
    match v["outcome"].as_str() {
        Some("no_change") => Ok(crate::text::ALREADY_ACTIVE),
        Some("rolled_back") => Ok(crate::text::RESTORED),
        Some("applied") if !sent => Err(UNKNOWN),
        Some("applied") if v["persisted"] == false => Ok(UNSAVED),
        Some("applied") if !v["warning"].is_null() => Ok(WARNING),
        Some("applied") => Ok(KEPT),
        _ => Err(INVALID),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn applied_requires_keep() {
        let v = serde_json::json!({"outcome":"applied","persisted":true});
        assert!(outcome(&v, false).unwrap_err().contains("unknown"));
    }
    #[test]
    fn scaling_warning_is_not_storage_failure() {
        let mut v = serde_json::json!({"outcome":"applied","persisted":true,"warning":"scaling"});
        assert_eq!(outcome(&v, true), Ok("Layout kept. The log has a warning."));
        v["persisted"] = false.into();
        assert_eq!(outcome(&v, true), Ok(UNSAVED));
    }
    #[test]
    fn only_a_matching_live_event_can_prompt() {
        let mut e = serde_json::json!({"event":"confirmation_required","remaining_ms":123,"schema_version":1,"profile":"Desk"});
        assert!(deadline(&e, "Other").is_err());
        assert!(deadline(&e, "Desk").is_ok());
        for ms in [0, 15001] {
            e["remaining_ms"] = ms.into();
            assert!(deadline(&e, "Desk").is_err());
        }
    }
    #[test]
    fn dialog_fits_negative_coordinates() {
        assert_eq!(
            center((-1920, 0), (1920, 1080), (400, 200)),
            Some((-1160, 440))
        );
        assert_eq!(center((0, 0), (320, 240), (400, 200)), None);
    }
    #[cfg(unix)]
    #[test]
    fn simulator_keep_and_close() {
        let exe = std::env::current_dir()
            .unwrap()
            .join("../../target/debug/display2mqtt");
        if !exe.exists() {
            eprintln!("Build the simulator to exercise its confirmation pipe.");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let cmd = |args: &[&str]| {
            let mut c = crate::adapter::command(&exe, None, args);
            c.env("LOCALAPPDATA", &root)
                .env("APPDATA", &root)
                .env_remove("DISPLAY2MQTT_SIM_DESKTOP")
                .env_remove("DISPLAY2MQTT_SIM_FAULT");
            c
        };
        let run = |args: &[&str]| {
            crate::adapter::run(cmd(args), 1048576, 10, adapter::Deadline::Changing(&|| {}))
                .unwrap()
        };
        adapter::version(&exe).unwrap();
        run(&["config", "init"]);
        let doc = run(&["config", "read"]);
        std::fs::create_dir_all(root.join("Display2MQTT/sim")).unwrap();
        let lock = std::fs::File::create(root.join("Display2MQTT/sim/fixture.lock")).unwrap();
        lock.try_lock().unwrap();
        assert_eq!(
            adapter::run(
                cmd(&["restore", "--extend"]),
                1048576,
                10,
                adapter::Deadline::Changing(&|| {})
            ),
            Err(adapter::problem(9))
        );
        lock.unlock().unwrap();
        let mut asked = false;
        let _ = switch(
            cmd(&adapter::Action::Switch {
                profile: "dp_only".into(),
                label: "DisplayPort only".into(),
                revision: doc["revision"].as_str().unwrap().into(),
            }
            .args()),
            "dp_only",
            &|| {},
            |ticket| {
                asked = true;
                assert_eq!(run(&["restore", "--extend"])["outcome"], "applied");
                drop(ticket);
            },
        );
        assert!(asked);
        assert!(
            run(&["status"])["displays"]
                .as_array()
                .unwrap()
                .iter()
                .all(|d| d["active"] == true)
        );
        run(&["profiles", "apply", "current"]);
        for keep in [false, true] {
            let result = switch(
                cmd(&crate::adapter::Action::Switch {
                    profile: "dp_only".into(),
                    label: "DisplayPort only".into(),
                    revision: doc["revision"].as_str().unwrap().into(),
                }
                .args()),
                "dp_only",
                &|| {},
                |ticket| {
                    if keep {
                        ticket.answer(true).unwrap();
                    }
                },
            )
            .unwrap();
            assert!(result.contains(if keep { "kept" } else { "restored" }));
            assert_eq!(
                run(&["status"])["profile"],
                if keep { "dp_only" } else { "current" }
            );
        }
        std::fs::write(dir.path().join("Display2MQTT/config.toml"), "broken=[").unwrap();
        assert_eq!(run(&["restore", "--extend"])["outcome"], "applied");
    }
}
#[cfg(all(test, feature = "pictures"))]
#[test]
fn question_is_interpreted() {
    crate::pictures::headless();
    let dialog = crate::compile(crate::QUESTION)
        .unwrap()
        .component("Question")
        .unwrap()
        .create()
        .unwrap();
    dialog.set_property("seconds", 15.into()).unwrap();
}
