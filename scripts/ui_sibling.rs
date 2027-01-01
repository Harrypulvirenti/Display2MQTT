// Disposable window test only. No display, broker or daemon operations.
#![forbid(unsafe_code)]
use std::{
    env, fs,
    io::{self, Write},
};

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    let mut args = args.iter().map(String::as_str);
    assert_eq!(args.next(), Some("--json"));
    let mut command: Vec<_> = args.collect();
    if command.first() == Some(&"--config") {
        command.drain(..2);
    }
    let reply = match command.as_slice() {
        ["--version"] => include_str!("version.json"),
        ["daemon", "status"] => r#""running":false,"connected":false"#,
        ["startup", "status"] => r#""registered":false"#,
        ["config", "path"] => include_str!("path.json"),
        // Only settings I/O goes to the packaged CLI. Use the disposable
        // default folder, never forward a supplied path or display command.
        ["config", op @ ("read" | "write")] => {
            let cli = env::current_exe()
                .unwrap()
                .with_file_name("original")
                .join("display2mqtt.exe");
            let status = std::process::Command::new(cli)
                .args(["--json", "config", op])
                .status()
                .unwrap();
            std::process::exit(status.code().unwrap_or(1));
        }
        ["config", "init", "--dry-run"] => include_str!("preview.json"),
        ["displays", "list"] => include_str!("before.json"),
        ["status"] if std::path::Path::new("kept").exists() => include_str!("after.json"),
        ["status"] => include_str!("before.json"),
        [
            "profiles",
            "apply",
            "--confirm",
            "15",
            "--progress",
            "--revision",
            token,
            "--",
            name @ ("Desk" | "Cable"),
        ] if !token.is_empty() => {
            println!(
                r#"{{"schema_version":1,"event":"confirmation_required","profile":"{name}","remaining_ms":15000}}"#
            );
            io::stdout().flush().unwrap();
            let mut answer = String::new();
            io::stdin().read_line(&mut answer).unwrap();
            if *name == "Desk" && answer == "keep\n" && !std::path::Path::new("kept").exists() {
                fs::write("kept", "").unwrap();
                r#""outcome":"applied","persisted":true"#
            } else if *name == "Cable" && answer.is_empty() && std::path::Path::new("kept").exists()
            {
                fs::write("rolled-back", "").unwrap();
                r#""outcome":"rolled_back""#
            } else {
                std::process::exit(2)
            }
        }
        _ => std::process::exit(2),
    };
    println!(r#"{{"schema_version":1,"exit_code":0,{reply}}}"#);
}
