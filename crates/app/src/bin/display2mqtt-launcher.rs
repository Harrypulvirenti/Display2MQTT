#![forbid(unsafe_code)]
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(windows, test))]
use std::{ffi::OsString, io, path::Path, process::Command};

#[cfg(windows)]
fn main() -> io::Result<()> {
    use std::process::Stdio;
    display2mqtt_windows::startup::isolate_stdio()?;
    let exe = std::env::current_exe()?;
    let daemon_only = std::env::var_os("DISPLAY2MQTT_LAUNCH_ID").is_some()
        || display2mqtt_windows::lifecycle::maintenance_active().unwrap_or(true);
    launch(
        &exe,
        std::env::args_os().skip(1),
        daemon_only,
        |mut child| {
            display2mqtt_windows::startup::hide(&mut child);
            child
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map(|_| ())
        },
    )
}

#[cfg(any(windows, test))]
fn launch(
    exe: &Path,
    args: impl Iterator<Item = OsString>,
    daemon_only: bool,
    mut spawn: impl FnMut(Command) -> io::Result<()>,
) -> io::Result<()> {
    let mut child = Command::new(exe.with_file_name("display2mqtt.exe"));
    child.arg("daemon").arg("--background").args(args);
    spawn(child)?;
    if !daemon_only {
        let mut tray = Command::new(exe.with_file_name("display2mqtt-ui.exe"));
        tray.arg("--tray");
        // A missing or broken optional UI cannot turn daemon startup into a failure.
        let _ = spawn(tray);
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() {}

#[test]
fn sign_in_starts_daemon_first_and_tolerates_tray_failure() {
    let exe = std::env::current_exe().unwrap();
    for restart in [true, false] {
        for failure in [
            None,
            Some(io::ErrorKind::NotFound),
            Some(io::ErrorKind::PermissionDenied),
        ] {
            let mut calls = 0;
            launch(
                &exe,
                ["--config".into(), "a b.toml".into()].into_iter(),
                restart,
                |cmd| {
                    calls += 1;
                    let args = cmd.get_args().collect::<Vec<_>>();
                    if calls == 1 {
                        assert_eq!(cmd.get_program(), exe.with_file_name("display2mqtt.exe"));
                        assert_eq!(args, ["daemon", "--background", "--config", "a b.toml"]);
                    } else {
                        assert_eq!(cmd.get_program(), exe.with_file_name("display2mqtt-ui.exe"));
                        assert_eq!(args, ["--tray"]);
                        if let Some(e) = failure {
                            return Err(e.into());
                        }
                    }
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(calls, if restart { 1 } else { 2 });
        }
    }
}
