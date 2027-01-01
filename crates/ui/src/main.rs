#![forbid(unsafe_code)]
#![cfg_attr(windows, windows_subsystem = "windows")]

mod text;

#[cfg(any(test, all(windows, not(feature = "pictures"))))]
mod panic_log;

#[cfg(feature = "pictures")]
mod pictures;

#[cfg(feature = "pictures")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    display2mqtt_windows::startup::isolate_stdio()?;
    pictures::render()
}

#[cfg(any(windows, feature = "pictures"))]
fn compile(source: &str) -> Result<slint_interpreter::CompilationResult, String> {
    use std::task::{Context, Poll, Waker};
    let mut compiler = slint_interpreter::Compiler::default();
    compiler.set_style("fluent".into());
    // Embedded markup and built-in widgets use synchronous loaders only.
    let source = format!(
        "{}\n{}\n{source}",
        include_str!("theme.slint"),
        include_str!("text/english.slint")
    );
    // Expose the actual Window.icon binding to the headless interpreter tests.
    #[cfg(test)]
    let source = source.replace(
        "inherits Window {",
        "inherits Window { out property <image> observed-icon: root.icon;",
    );
    let task = compiler.build_from_source(source, Default::default());
    let Poll::Ready(result) = std::pin::pin!(task).poll(&mut Context::from_waker(Waker::noop()))
    else {
        return Err("Unexpected asynchronous UI resource".into());
    };
    if result.has_errors() {
        return Err(result
            .diagnostics()
            .map(|d| d.to_string())
            .collect::<Vec<_>>()
            .join("\n"));
    }
    Ok(result)
}

#[cfg(all(windows, feature = "pictures", not(debug_assertions)))]
compile_error!("pictures and the simulator must not ship in the Windows release");

#[cfg(any(
    all(test, feature = "pictures"),
    all(windows, not(feature = "pictures"))
))]
mod desktop;

#[cfg(all(windows, not(feature = "pictures")))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    display2mqtt_windows::startup::isolate_stdio()?;
    let mut args = std::env::args_os().skip(1);
    let flag = args.next();
    if args.next().is_some() {
        std::process::exit(2)
    }
    match flag.as_deref().map(|s| s.to_str()) {
        None => desktop::run(false),
        Some(Some("--tray")) => desktop::run(true),
        Some(Some("--quit")) => {
            use instance::Quit;
            let response =
                display2mqtt_windows::state_dir(false).and_then(|d| instance::request_quit(&d));
            let (code, running) = match response {
                Ok(Quit::Closed) => (0, Some(true)),
                Ok(Quit::Absent) => (0, Some(false)),
                Ok(Quit::Busy) => (9, Some(true)),
                Err(_) => (1, None),
            };
            use std::io::Write;
            let _ = writeln!(
                std::io::stdout().lock(),
                "{}",
                serde_json::json!({"schema_version":1,"exit_code":code,"was_running":running})
            );
            std::process::exit(code)
        }
        _ => std::process::exit(2),
    }
}

#[cfg(all(not(windows), not(feature = "pictures")))]
fn main() {
    eprintln!("The UI requires Windows. Use --features pictures to render previews.");
}

#[cfg(any(test, all(windows, not(feature = "pictures"))))]
mod instance;

#[cfg(any(windows, feature = "pictures"))]
const PREVIEW: &str = concat!(
    include_str!("choice.slint"),
    include_str!("fields.slint"),
    include_str!("preview.slint")
);
#[cfg(any(windows, feature = "pictures"))]
const QUESTION: &str = concat!(include_str!("choice.slint"), include_str!("question.slint"));
#[cfg(any(windows, feature = "pictures"))]
const TRAY: &str = include_str!("tray.slint");

#[cfg(any(windows, feature = "pictures"))]
const PID_WARNING: &str = crate::text::PID_WARNING;
#[cfg(any(windows, feature = "pictures"))]
const SLOW: &str = crate::text::ACTION_SLOW;
#[cfg(any(windows, feature = "pictures"))]
const NO_FOLDER: &str = crate::text::NO_FOLDER;

#[cfg(any(windows, feature = "pictures"))]
fn startup_error(kind: std::io::ErrorKind) -> &'static str {
    match kind {
        std::io::ErrorKind::TimedOut => crate::text::UNRESPONSIVE,
        _ => crate::text::OPEN_FAILED,
    }
}

#[cfg(any(windows, feature = "pictures"))]
fn notice(
    message: &str,
) -> Result<slint_interpreter::ComponentInstance, Box<dyn std::error::Error>> {
    let dialog = compile(include_str!("notice.slint"))?
        .component("Notice")
        .ok_or("missing notice")?
        .create()?;
    #[cfg(all(windows, not(feature = "pictures")))]
    view::system_theme(&dialog)?;
    dialog.set_property("symbol", view::product_icon()?.into())?;
    dialog.set_property("message", slint::SharedString::from(message).into())?;
    Ok(dialog)
}

#[cfg(any(test, windows, feature = "pictures"))]
#[cfg_attr(feature = "pictures", allow(dead_code))]
mod adapter;
#[cfg(any(test, windows, feature = "pictures"))]
#[cfg_attr(feature = "pictures", allow(dead_code))]
mod confirm;
#[cfg(any(test, windows, feature = "pictures"))]
#[cfg_attr(feature = "pictures", allow(dead_code))]
mod status;
#[cfg(any(windows, feature = "pictures"))]
mod view;

#[cfg(any(windows, feature = "pictures"))]
#[cfg_attr(feature = "pictures", allow(dead_code))]
mod editor;

#[cfg(any(windows, feature = "pictures"))]
#[cfg_attr(feature = "pictures", allow(dead_code))]
mod setup;
