//! English application messages. Widget labels live alongside these in english.slint.
//! CLI protocol tokens, log matching and synthetic picture data are separate.
#![allow(dead_code)] // Some messages only appear in the Windows desktop build.

pub const PID_WARNING: &str =
    "Cannot bring the window forward or quit remotely. Check folder permissions.";
pub const ACTION_SLOW: &str = "This is taking longer than usual. Wait for the change to finish.";
pub const NO_FOLDER: &str =
    "Cannot open the settings folder. Check folder permissions and reopen Display2MQTT.";
pub const OPEN_FAILED: &str =
    "Cannot open Display2MQTT. Check folder permissions or use the existing tray icon.";
pub const MAINTENANCE: &str =
    "Display2MQTT maintenance in progress. Start again after the installer finishes.";
pub const UNKNOWN_MAINTENANCE: &str =
    "Cannot check maintenance status. Try again after the installer finishes.";
pub const BAD_RESPONSE: &str = "The program returned an unexpected answer. Reinstall Display2MQTT.";
pub const MISSING_EXE: &str =
    "Cannot start display2mqtt.exe. Put both programs in the same folder.";
pub const EXTEND_SLOW: &str = "Turning all displays on is taking longer. You can try again.";
pub const TIMEOUT: &str =
    "The program took too long. Check the current layout before trying again.";
pub const BAD_CONFIG: &str = "Check your settings file and broker details, then try again.";
pub const DISPLAYS_CHANGED: &str =
    "The connected displays changed. Check the cables and refresh the layout.";
pub const LAYOUT_REFUSED: &str = "Windows refused the layout. Choose another profile.";
pub const SWITCH_FAILED: &str =
    "The change failed and the previous layout was restored. Check the displays.";
pub const RECOVERY_FAILED: &str =
    "Recovery was incomplete. Check your cables and try Turn all displays on.";
pub const LOCAL_SESSION: &str = "Use the Windows desktop on this PC and try again.";
pub const BUSY: &str = "Another change is in progress. Wait for it to finish and try again.";
pub const ACTION_FAILED: &str = "The action failed. Check the log and try again.";
pub const VERSION_MISMATCH: &str = "The program versions differ. Reinstall Display2MQTT.";
pub const START_FAILED: &str = "Startup failed. Check Settings.";
pub const LOG_OMITTED: &str = "Unrecognised entry omitted.";
pub const KEPT: &str = "Layout kept.";
pub const KEPT_UNSAVED: &str = "Layout kept. Check the log before restarting Windows.";
pub const KEPT_WARNING: &str = "Layout kept. The log has a warning.";
pub const UNKNOWN_LAYOUT: &str = "The layout is unknown. Refresh to check the displays.";
pub const ALREADY_ACTIVE: &str = "This layout is already active.";
pub const RESTORED: &str = "The previous layout was restored.";
pub const RATE_UNKNOWN: &str = "Rate unknown";
pub const SAVED_LAYOUT: &str = "Saved layout";
pub const ALL_DISPLAYS_ON: &str = "All displays on";
pub const WAITING_STATUS: &str = "Waiting for background status. Check the log if this continues.";
pub const LOGIN_REFUSED: &str =
    "The broker refused sign-in. Check the user name and stored password.";
pub const TLS_FAILED: &str = "The encrypted connection failed. Check the broker certificate.";
pub const DAEMON_PROBLEM: &str = "The background program reported a problem. Check the log.";
pub const STATUS_FAILED: &str = "Cannot read background status. Check the log and retry.";
pub const LAUNCHER_MOVED: &str =
    "The startup program moved. Turn start at sign-in off and on again.";
pub const PATH_CONFLICT: &str =
    "Sign-in uses a different settings file. Check Settings before changing startup.";
pub const LAST_START_FAILED: &str = "The last background start failed. Check the log.";
pub const STARTUP_FAILED: &str = "Cannot check start at sign-in. Check the program folder.";
pub const HINT_FAILED: &str = "Cannot remember this settings file. Check folder permissions.";
pub const QUIT_RUNNING: &str = "Quit tray (background program keeps running)";
pub const QUIT_STOPPED: &str = "Quit tray (background program is stopped)";
pub const QUIT_UNKNOWN: &str = "Quit tray (background status unknown)";
pub const CONNECTED: &str = "Connected to broker";
pub const STARTING: &str = "Starting…";
pub const PAUSED: &str = "Control paused";
pub const OFFLINE: &str = "Not connected";
pub const CHECKING: &str = "Checking the background program…";
pub const SETUP_HELP: &str = "Open Settings to set up your displays.";
pub const PAUSED_REGISTERED: &str = "Paused until you resume or sign in again.";
pub const PAUSED_UNREGISTERED: &str = "Paused until you resume. Start at sign-in is off.";
pub const NO_BROKER: &str = "Set up a broker to enable Home Assistant control.";
pub const SWITCH_CHANGED: &str = "Settings changed, so choose the layout again.";
pub const CAPTURE_CHANGED: &str = "Layout saved. Settings changed afterwards.";
pub fn saved_layout(name: &str) -> String {
    format!("Saved: {name}")
}
pub const CUSTOM_LAYOUT: &str = "Custom layout";
pub const PAUSE: &str = "Pause Home Assistant control";
pub const RESUME: &str = "Resume Home Assistant control";
pub const UNKNOWN: &str = "Unknown";
pub const ANONYMOUS: &str = "Anonymous";
pub const STORED: &str = "Saved";
pub const NOT_STORED: &str = "Not set";
pub const STORAGE_UNKNOWN: &str = "Couldn’t check the saved password.";
pub const ON: &str = "On";
pub const OFF: &str = "Off";
pub const SIGN_IN_UNKNOWN: &str = "Sign-in status unavailable.";
pub const SIGN_IN_NEEDS_BROKER: &str = "Set up a broker to start at sign-in.";
pub const SETTINGS_MISSING: &str = "Choose Set up profiles to save your first layout.";
pub const SETTINGS_INVALID: &str = "Check the settings file. It hasn’t been changed.";
pub const SETTINGS_UNAVAILABLE: &str = "Settings unavailable.";
pub const NO_BROKER_CONFIGURED: &str = "No broker configured.";
pub const NO_PROFILES: &str = "No profiles available.";
pub const NO_ACTIVE: &str = "Windows hasn’t reported an active display.";
pub const ONE_ACTIVE: &str = "Your PC is sending a picture to one display.";
pub const BUILT_IN: &str = "Your PC is using its built-in display.";
pub const QUIT_BUSY: &str = "An action is still running. Quitting will leave it running.";
pub const STILL_RUNNING: &str = "The background program will keep running.";
pub const STOPPED: &str = "The background program is stopped.";
pub const STATUS_UNKNOWN: &str = "Background status unknown.";
pub const ACTION_ERROR: &str = "Cannot complete this action. Reopen the panel and try again.";
pub const EMPTY_LOG: &str = "No recent activity to show.";
pub const EXTENDING: &str = "Turning all displays on…";
pub const WORKING: &str = "Working…";
pub const SWITCH_CANCELLED: &str = "Switch cancelled. Check the current layout.";
pub const INSECURE: &str = "The broker connection is unencrypted. Enable encryption in Settings.";
pub const STORAGE_WARNING: &str = "The layout changed. Check folder permissions before saving.";
pub const ALL_ON: &str = "All displays are on.";
pub const SETTINGS_FAILED: &str = "Cannot open the window. Try Settings from the tray.";
pub const QUIT_FAILED: &str = "Cannot process a quit request. Check folder permissions.";
pub const PANEL_FAILED: &str = "Cannot update the panel. Reopen it to try again.";
pub const VERIFYING: &str = "Verifying the layout…";
pub const RESTORING: &str = "Restoring the previous layout…";
pub const SHOW_FAILED: &str = "Could not open the window. Try Settings again.";
pub const EXIT_FAILED: &str = "Could not quit the tray. Try Quit tray again.";
pub const REQUEST_FAILED: &str =
    "Cannot handle a window request. Retrying automatically. Check folder permissions.";
pub const DISMISS_FAILED: &str = "Could not dismiss the warning. Close it manually.";
pub const WINDOW_FAILED: &str = "Cannot update the window. Try reopening it.";

pub const UNRESPONSIVE: &str = "Display2MQTT is running but is not responding. Try again shortly.";
pub const REGISTERED: &str = "Display2MQTT starts when you sign in.";
pub const UNREGISTERED: &str = "Display2MQTT won’t start automatically.";
pub const CREDIT: &str = concat!(
    "Display2MQTT ",
    env!("CARGO_PKG_VERSION"),
    " · Made with Slint 1.19.1 · slint.dev"
);
pub fn output(tech: &str) -> String {
    format!("Your PC is sending a picture through {tech}.")
}
pub fn outputs(count: usize) -> String {
    format!("Your PC is sending a picture to {count} displays.")
}
pub fn active_count(count: usize) -> String {
    format!("{count} displays on")
}
pub fn busy_quit(label: &str) -> String {
    format!("{label} · Action still running")
}

pub const INTERNAL: &str = "Internal";
pub const DISPLAY: &str = "Display";
pub const CONFIG_IO: &str =
    "Cannot read or save the settings file. Check that you can open and change it.";
pub const INVALID_SETTINGS: &str = "Cannot understand the settings file. Check it for mistakes.";
pub const RESTART_NEEDED: &str = "Restart to use the new settings";
pub fn log_entry(age: u64, body: &str) -> String {
    let when = match age {
        0..60 => "Just now".into(),
        60..120 => "1 minute ago".into(),
        120..3600 => format!("{} minutes ago", age / 60),
        3600..7200 => "1 hour ago".into(),
        7200..86400 => format!("{} hours ago", age / 3600),
        86400..172800 => "1 day ago".into(),
        _ => format!("{} days ago", age / 86400),
    };
    let (label, duration) = body
        .rsplit_once(' ')
        .and_then(|(label, time)| {
            Some((
                label,
                format!(" · {}ms", time.strip_suffix("ms")?.parse::<u64>().ok()?),
            ))
        })
        .unwrap_or((body, String::new()));
    let message = match label {
        "started" => "Display2MQTT started",
        "stopped" => "Display2MQTT stopped",
        "applied" => "Layout changed",
        "unchanged" => "Layout already active",
        "rolled back" => RESTORED,
        "recovery failed" => RECOVERY_FAILED,
        "busy" => BUSY,
        "session unavailable" => LOCAL_SESSION,
        "access denied" => "Access denied",
        "validation failed" => "Check your settings",
        "topology changed" => DISPLAYS_CHANGED,
        "display API error" => "Windows could not read the displays",
        "display missing" => "A display is missing",
        "display plan refused" => LAYOUT_REFUSED,
        "journal unavailable" => "Cannot save the previous layout",
        "readback mismatch" => "Windows used a different layout",
        "interrupted" => "Change interrupted",
        "transition failed" => SWITCH_FAILED,
        "storage warning" => STORAGE_WARNING,
        "layout not saved" => "Layout not saved",
        "MQTT agent running" => "Home Assistant control started",
        "MQTT connection failed" => "Cannot connect to the broker",
        "unencrypted connection" => INSECURE,
        "MQTT login refused, check user name and password" => LOGIN_REFUSED,
        "daemon status write failed" => "Cannot save background status",
        "Retrying file access" => "Trying to open the file again",
        "background start skipped (exit 9)" => "Background start skipped",
        _ if body.starts_with("failed: ") => START_FAILED,
        _ => LOG_OMITTED,
    };
    format!("{when}   {message}{duration}")
}

pub const CONFLICT: &str = "Settings changed elsewhere. Reload and review your changes.";
pub const CONFIRM_GRANTS: &str = "Allow Home Assistant to use these profiles without asking?";
pub const CONFIRM_CHANGE: &str = "This changes what Home Assistant can control. Continue?";
pub const TEST_FIRST: &str = "Test the connection before saving.";

pub const TEST_FAILED: &str = "Cannot reach the broker. Check the address and port.";
pub const SUBSCRIBE_FAILED: &str = "The broker won’t allow commands. Check your permissions.";
pub const PASSWORD_REQUIRED: &str = "Enter a password for this user and broker.";
pub const PASSWORD_BAD: &str = "Enter a shorter password on one line.";
pub const PASSWORD_RETRY: &str = "Settings saved. No password was saved. Try again.";
pub const RESTART_RETRY: &str = "Settings saved. Couldn’t start Home Assistant control. Try again.";
pub const SAVED: &str = "Changes saved.";
pub const SAVED_WARNING: &str = "Saved with a warning. Check the settings file.";
pub const NAME_TAKEN: &str = "That profile already exists. Choose another name.";
pub const CHECK_NAME: &str =
    "Use up to 64 bytes. Try letters, numbers and single spaces between words.";
pub const DEVICE_HELP: &str = "Use up to 64 lowercase letters, numbers, dashes or underscores.";
pub const CHECK_HOST: &str = "Enter the broker address.";
pub const CHECK_PORT: &str = "Enter a port from 1 to 65535.";
pub const CHECK_USER: &str = "Enter a user name for this password.";
pub const CHECK_INPUT: &str = "Check the settings and try again.";

pub const REMOVE_ON_SAVE: &str = "Will be removed when you save";
pub const TYPE_PASSWORD: &str = "Type or paste your password";
pub const ENTERED: &str = "Entered, not saved";
pub const REMOVE_HELP: &str = "Removing the password also clears the user name.";

pub const PASSWORD_CLEARED: &str = "Password cleared. Enter it again.";

pub const PASSWORD_BUSY: &str =
    "Another program is changing a saved password. Wait a few seconds and try again.";
pub const PASSWORD_BUSY_RETRY: &str =
    "Settings saved. The password store is busy. Wait a few seconds and try again.";
pub const CLEAR_RETRY: &str = "Couldn’t remove the saved password. Settings unchanged. Try again.";
pub const RESTORE_FAILED: &str =
    "Settings unchanged. Couldn’t restore a password. Reload and enter it again.";
pub const CAPTURE_RELOAD: &str = "Layout saved. Couldn’t read settings. Reload, then restart background control if it’s running.";
pub const REPLACE_REFUSED: &str = "Settings not saved. Windows refused to replace the file. Close any program using it, check your permissions and try again.";
pub const PROFILE_LIMIT: &str =
    "Approve at most 128 profiles for MQTT. Set unattended = false on the others.";
pub const MISSING_PASSWORD: &str = "No password is stored. Enter it again to connect.";

pub const PASTE_UNAVAILABLE: &str = "Couldn’t paste. Copy the password and try again.";
pub const SINGLE_LINE: &str = "Paste a password without line breaks.";

pub const ALL_DISPLAYS: &str = "All displays";

pub const ACTIVE_DISPLAYS: &str = "Active displays";

// Compare exactly. Even a familiar prefix can be followed by private input.
pub fn panic_message(payload: Option<&str>) -> &'static str {
    const KNOWN: &[&str] = &[
        "Callback Handler set while called",
        "already borrowed: BorrowMutError",
        "already mutably borrowed: BorrowError",
        "RefCell already borrowed",
        "RefCell already mutably borrowed",
        "called `Option::unwrap()` on a `None` value",
    ];
    KNOWN
        .iter()
        .copied()
        .find(|&s| Some(s) == payload)
        .unwrap_or("message withheld")
}

pub fn only(technology: &str) -> String {
    format!("{technology} only")
}

pub fn layout_name(number: usize) -> String {
    if number == 1 {
        "My layout".into()
    } else {
        format!("My layout {number}")
    }
}
