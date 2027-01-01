use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub type Response<T> = Result<T, &'static str>;
pub const MAINTENANCE: &str = crate::text::MAINTENANCE;
pub const UNKNOWN_MAINTENANCE: &str = crate::text::UNKNOWN_MAINTENANCE;
pub const INVALID: &str = crate::text::BAD_RESPONSE;
pub const MISSING: &str = crate::text::MISSING_EXE;
pub const EXTEND_SLOW: &str = crate::text::EXTEND_SLOW;
pub const TIMEOUT: &str = crate::text::TIMEOUT;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Extend,
    Switch {
        profile: String,
        label: String,
        revision: String,
    },
    Pause,
    Resume,
    Startup(bool),
}
impl Action {
    pub fn checked(&self) -> bool {
        !matches!(self, Self::Extend)
    }
    pub fn args(&self) -> Vec<&str> {
        match self {
            Self::Extend => vec!["restore", "--extend"],
            Self::Switch {
                profile, revision, ..
            } => vec![
                "profiles",
                "apply",
                "--confirm",
                "15",
                "--progress",
                "--revision",
                revision,
                "--",
                profile,
            ],
            Self::Pause => vec!["daemon", "stop"],
            Self::Resume => vec!["daemon", "restart"],
            Self::Startup(on) => vec!["startup", if *on { "enable" } else { "disable" }],
        }
    }
    pub fn needs_path(&self) -> bool {
        matches!(
            self,
            Self::Switch { .. } | Self::Resume | Self::Startup(true)
        )
    }
}
pub fn problem(code: i32) -> &'static str {
    match code {
        2 => INVALID,
        3 => crate::text::BAD_CONFIG,
        4 => crate::text::DISPLAYS_CHANGED,
        5 => crate::text::LAYOUT_REFUSED,
        6 => crate::text::SWITCH_FAILED,
        7 => crate::text::RECOVERY_FAILED,
        8 => crate::text::LOCAL_SESSION,
        9 => crate::text::BUSY,
        _ => crate::text::ACTION_FAILED,
    }
}
fn envelope(bytes: &[u8], code: i32) -> Response<Value> {
    let v: Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if v["schema_version"] != 1 || v["exit_code"] != code || v.get("event").is_some() {
        return Err(INVALID);
    }
    Ok(v)
}
pub fn decode(bytes: &[u8], code: i32) -> Response<Value> {
    let v = envelope(bytes, code)?;
    if code != 0 {
        return Err(match v["code"].as_str() {
            Some("config_changed") => crate::text::SWITCH_CHANGED,
            Some("config_io") => crate::text::CONFIG_IO,
            Some("invalid_settings") => crate::text::INVALID_SETTINGS,
            _ => problem(code),
        });
    }
    Ok(v)
}
pub fn bounded(reader: impl Read, max: u64) -> Response<Vec<u8>> {
    let mut b = Vec::new();
    reader
        .take(max + 1)
        .read_to_end(&mut b)
        .map_err(|_| INVALID)?;
    if b.len() as u64 > max {
        return Err(INVALID);
    }
    Ok(b)
}
pub fn sibling() -> Response<PathBuf> {
    let mut p = std::env::current_exe().map_err(|_| MISSING)?;
    if !p.is_absolute() {
        return Err(MISSING);
    }
    p.set_file_name("display2mqtt.exe");
    Ok(p)
}
pub fn command(exe: &Path, path: Option<&Path>, args: &[&str]) -> Command {
    let mut c = Command::new(exe);
    #[cfg(windows)]
    display2mqtt_windows::startup::hide(&mut c);
    c.arg("--json");
    if let Some(p) = path {
        c.arg("--config").arg(p);
    }
    c.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}
pub enum Deadline<'a> {
    ReadOnly,
    Changing(&'a dyn Fn()),
}
pub fn wait(
    child: &mut std::process::Child,
    limit: Duration,
    deadline: Deadline<'_>,
) -> Response<i32> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return s.code().ok_or(INVALID),
            Ok(None) if start.elapsed() < limit => thread::sleep(Duration::from_millis(25)),
            _ => {
                if let Deadline::Changing(report) = deadline {
                    report();
                    return child.wait().map_err(|_| INVALID)?.code().ok_or(INVALID);
                }
                let _ = child.kill();
                let _ = child.wait();
                return Err(TIMEOUT);
            }
        }
    }
}
pub fn run(mut cmd: Command, limit: u64, seconds: u64, deadline: Deadline<'_>) -> Response<Value> {
    exchange(&mut cmd, limit, seconds, deadline, None)
}
pub fn submit(
    mut cmd: Command,
    input: zeroize::Zeroizing<Vec<u8>>,
    deadline: Deadline<'_>,
) -> Response<Value> {
    cmd.stdin(Stdio::piped());
    exchange(&mut cmd, 4194304, 22, deadline, Some(input))
}
fn exchange(
    cmd: &mut Command,
    limit: u64,
    seconds: u64,
    deadline: Deadline<'_>,
    input: Option<zeroize::Zeroizing<Vec<u8>>>,
) -> Response<Value> {
    let mut child = cmd.spawn().map_err(|_| MISSING)?;
    let writer = if let Some(input) = input {
        let mut pipe = child.stdin.take().ok_or(INVALID)?;
        Some(thread::spawn(move || pipe.write_all(&input)))
    } else {
        None
    };
    let out = child.stdout.take().ok_or(INVALID)?;
    let err = child.stderr.take().ok_or(INVALID)?;
    let stdout = thread::spawn(move || bounded(out, limit));
    let stderr = thread::spawn(move || bounded(err, 65536));
    let code = wait(&mut child, Duration::from_secs(seconds), deadline)?;
    let b = stdout.join().map_err(|_| INVALID)??;
    let diagnostics = stderr.join().map_err(|_| INVALID)??;
    let mut v = if let Some(writer) = writer {
        let sent = writer.join().map_err(|_| INVALID)?;
        let reply = envelope(&b, code)?;
        // A rejected request may close stdin before reading the whole body.
        if code != 0 {
            if !reply["code"].is_string() {
                return Err(problem(code));
            }
        } else if sent.is_err() || reply.get("code").is_some() {
            return Err(INVALID);
        }
        reply
    } else {
        decode(&b, code)?
    };
    if diagnostics
        .windows(b"unencrypted".len())
        .any(|s| s == b"unencrypted")
    {
        v["insecure"] = json!(true);
    }
    Ok(v)
}
pub fn version(exe: &Path) -> Response<()> {
    let v = run(
        command(exe, None, &["--version"]),
        1024,
        5,
        Deadline::ReadOnly,
    )?;
    if v["text"].as_str().map(str::trim)
        != Some(concat!("display2mqtt ", env!("CARGO_PKG_VERSION")))
    {
        return Err(crate::text::VERSION_MISMATCH);
    }
    Ok(())
}

#[derive(Default)]
pub struct Poll {
    last: Option<(u64, u64)>,
    pending: bool,
}
impl Poll {
    pub fn due(&mut self, now: u64, hint: u64, force: bool) -> bool {
        self.pending |= force;
        if let Some((at, old)) = self.last {
            let age = now.saturating_sub(at);
            if age < 2 || (!self.pending && old == hint && age < 60) {
                return false;
            }
        }
        self.last = Some((now, hint));
        self.pending = false;
        true
    }
}
pub fn change_hint(dir: Option<&Path>, exe: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    let stamp = |p: &Path| {
        fs::symlink_metadata(p)
            .ok()
            .map(|m| (m.len(), m.modified().ok()))
    };
    stamp(exe).hash(&mut h);
    if let Some(d) = dir {
        stamp(&d.join("daemon-status.json")).hash(&mut h);
        direct_file(&d.join("daemon.lock"))
            .ok()
            .map(|f| matches!(f.try_lock_shared(), Err(fs::TryLockError::WouldBlock)))
            .hash(&mut h);
    }
    h.finish()
}

fn link(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.is_symlink()
    }
}
pub fn direct_file(p: &Path) -> io::Result<File> {
    direct_open(p, false, false)
}
pub fn direct_open(p: &Path, write: bool, create: bool) -> io::Result<File> {
    let mut options = File::options();
    options.read(true).write(write).create(create);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let valid = |m: fs::Metadata| {
        if m.is_file() && !link(&m) {
            Ok(())
        } else {
            Err(io::ErrorKind::InvalidData)
        }
    };
    match p.symlink_metadata() {
        Ok(m) => valid(m)?,
        Err(e) if create && e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let f = options.open(p)?;
    valid(f.metadata()?)?;
    Ok(f)
}
pub fn hint(dir: &Path) -> Option<PathBuf> {
    let data = bounded(direct_file(&dir.join("ui.json")).ok()?, 131072).ok()?;
    let v: Value = serde_json::from_slice(&data).ok()?;
    let path = PathBuf::from(v["path"].as_str()?);
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return None;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
        {
            return None;
        }
    }
    for p in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if link(&p.symlink_metadata().ok()?) {
            return None;
        }
    }
    path.is_file().then_some(path)
}
pub fn save_hint(dir: &Path, path: &Path) -> io::Result<()> {
    if !path.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let tmp = dir.join(format!("ui-{}.tmp", std::process::id()));
    let mut f = File::create_new(&tmp)?;
    let result = write!(
        f,
        "{}",
        json!({"path":path.to_str().ok_or(io::ErrorKind::InvalidData)?})
    );
    drop(f);
    let result = result.and_then(|_| fs::rename(&tmp, dir.join("ui.json")));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
pub fn log(dir: &Path) -> io::Result<String> {
    let mut f = direct_file(&dir.join("daemon.log"))?;
    let offset = f.metadata()?.len().saturating_sub(16384);
    f.seek(io::SeekFrom::Start(offset))?;
    let mut s = String::new();
    f.take(16384).read_to_string(&mut s)?;
    let mut rows = Vec::new();
    for line in s
        .lines()
        .skip(usize::from(offset > 0))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .take(40)
    {
        let Some((stamp, body)) = line.split_once(' ') else {
            continue;
        };
        let Ok(stamp) = stamp.parse::<u64>() else {
            continue;
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        rows.push(crate::text::log_entry(now.saturating_sub(stamp), body));
    }
    Ok(rows.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deadline_only_kills_reads() {
        if std::env::var_os("UI_DELAY_CHILD").is_some() {
            thread::sleep(Duration::from_millis(200));
            std::process::exit(7);
        }
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "adapter::tests::deadline_only_kills_reads"])
            .env("UI_DELAY_CHILD", "1")
            .stdout(Stdio::null());
        let mut child = cmd.spawn().unwrap();
        assert_eq!(
            wait(&mut child, Duration::ZERO, Deadline::ReadOnly),
            Err(TIMEOUT)
        );
        let mut child = cmd.spawn().unwrap();
        let notices = std::cell::Cell::new(0);
        assert_eq!(
            wait(
                &mut child,
                Duration::ZERO,
                Deadline::Changing(&|| notices.set(notices.get() + 1))
            ),
            Ok(7)
        );
        assert_eq!(notices.get(), 1);
    }
    #[test]
    fn emergency_never_requires_preflight() {
        assert_eq!(Action::Extend.args(), ["restore", "--extend"]);
        assert!(!Action::Extend.checked());
        assert!(Action::Pause.checked());
        assert_eq!(
            Action::Switch {
                profile: "-Desk".into(),
                label: "Work".into(),
                revision: "opaque".into()
            }
            .args(),
            [
                "profiles",
                "apply",
                "--confirm",
                "15",
                "--progress",
                "--revision",
                "opaque",
                "--",
                "-Desk"
            ]
        );
    }
    #[test]
    fn rejects_bad_envelopes_and_overflow() {
        for s in [
            r#"{"schema_version":2,"exit_code":0}"#,
            r#"{"schema_version":1,"exit_code":3}"#,
            "secret",
        ] {
            assert!(decode(s.as_bytes(), 0).is_err());
        }
        assert!(bounded(&b"12345"[..], 4).is_err());
        assert_eq!(bounded(&b"1234"[..], 4).unwrap(), b"1234");
    }
    #[test]
    fn idle_coalesces_and_rechecks() {
        let mut p = Poll::default();
        assert!(p.due(0, 1, false));
        assert!(!p.due(1, 2, true));
        assert!(p.due(2, 2, false));
        for t in 3..62 {
            assert!(!p.due(t, 2, false));
        }
        assert!(p.due(62, 2, false));
    }
    #[test]
    fn private_hint_and_log() {
        let d = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        let path = d.path().canonicalize().unwrap().join("chosen.toml");
        #[cfg(windows)]
        let path = d.path().join("chosen.toml");
        std::fs::write(&path, "").unwrap();
        save_hint(d.path(), &path).unwrap();
        assert_eq!(hint(d.path()), Some(path));
        std::fs::write(d.path().join("ui.json"), r#"{"path":"../other"}"#).unwrap();
        assert_eq!(hint(d.path()), None);
        std::fs::write(
            d.path().join("daemon.log"),
            "1 started\n2 secret\n3 applied 21ms\n",
        )
        .unwrap();
        let text = log(d.path()).unwrap();
        assert!(text.contains("ago"));
        assert!(text.contains("started") && text.contains("21ms") && !text.contains("secret"));
    }
    #[cfg(unix)]
    #[test]
    fn refuses_links() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("other");
        std::fs::write(&file, "1 started").unwrap();
        std::os::unix::fs::symlink(&file, d.path().join("daemon.log")).unwrap();
        assert!(log(d.path()).is_err());
    }
}

#[test]
fn settings_errors_are_distinct() {
    let message = |code| {
        decode(
            json!({"schema_version":1,"exit_code":3,"code":code})
                .to_string()
                .as_bytes(),
            3,
        )
        .unwrap_err()
    };
    assert_ne!(message("config_io"), message("invalid_settings"));
}
