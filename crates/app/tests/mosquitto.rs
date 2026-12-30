#![cfg(all(unix, feature = "sim"))]
#![forbid(unsafe_code)]

use std::{
    io::{BufRead, BufReader, ErrorKind},
    net::TcpStream,
    process::{Command, Stdio},
};

fn script() -> Command {
    let mut cmd = Command::new("python3");
    cmd.args([
        "-I",
        "tests/mosquitto.py",
        env!("CARGO_BIN_EXE_display2mqtt"),
        env!("CARGO_TARGET_TMPDIR"),
    ]);
    cmd
}

#[test]
#[ignore = "requires a local Mosquitto installation, run via scripts/check.sh"]
fn mosquitto_interoperability() {
    let status = script()
        .status()
        .expect("start the isolated Mosquitto test");
    assert!(status.success(), "Mosquitto interoperability failed");
}

#[test]
#[ignore = "requires a local Mosquitto installation, run via scripts/check.sh"]
fn interrupted_script_closes_broker() {
    for (signal, code) in [("-INT", 130), ("-TERM", 143)] {
        let mut child = script()
            .arg("--interrupt")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let port = output.lines().map_while(Result::ok).find_map(|line| {
            println!("{line}");
            line.strip_prefix("ready ")?.parse::<u16>().ok()
        });
        let sent = port.is_some()
            && Command::new("kill")
                .args([signal, &child.id().to_string()])
                .status()
                .is_ok_and(|s| s.success());
        let status = child.wait().unwrap();
        assert!(sent, "script failed to reach interruption point");
        let err = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port.unwrap())).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::ConnectionRefused);
        assert_eq!(status.code(), Some(code));
    }
}
