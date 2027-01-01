#![forbid(unsafe_code)]
mod config;
mod daemon;
mod guard_store;
mod output;
mod password;
mod runtime;
#[cfg(feature = "sim")]
mod sim;
#[cfg(any(windows, feature = "sim"))]
mod startup;
mod watchdog;
#[cfg(all(windows, not(feature = "sim")))]
mod windows;
use clap::{Parser, Subcommand};
use display2mqtt_core::*;
use output::*;
use serde_json::json;
use std::{path::PathBuf, process::ExitCode, time::Duration};

#[derive(Parser)]
#[command(version, about = "Inspect and switch display layouts")]
struct Cli {
    /// Override the configuration file
    #[arg(long, global = true, value_name = "PATH")]
    config: Option<PathBuf>,
    /// Write a versioned JSON result
    #[arg(long, global = true)]
    json: bool,
    /// Include device paths in display details
    #[arg(long, global = true)]
    verbose: bool,
    #[command(subcommand)]
    command: Action,
}
#[derive(Subcommand)]
enum Action {
    /// Check local settings and validate profiles without changing displays
    Doctor,
    #[command(subcommand)]
    /// List connected display outputs
    Displays(Displays),
    /// Show the observed layout and matching profile
    Status,
    #[command(subcommand)]
    /// List, capture, validate or apply a layout
    Profiles(Profiles),
    /// Restore the previous layout, the last commit or all outputs
    Restore {
        #[arg(long, conflicts_with = "extend")]
        known_good: bool,
        #[arg(long)]
        extend: bool,
    },
    #[command(subcommand)]
    /// Locate, initialize or validate configuration
    Config(Settings),
    /// Serve approved profiles over MQTT until Ctrl+C
    Daemon {
        #[command(subcommand)]
        action: Option<DaemonAction>,
        #[arg(long, hide = true)]
        background: bool,
    },
    #[command(subcommand)]
    /// Manage automatic startup at sign-in
    Startup(Startup),
    #[command(subcommand)]
    Maintenance(Maintenance),
}
#[derive(Subcommand)]
enum Maintenance {
    #[cfg(any(windows, feature = "sim"))]
    #[command(flatten)]
    Installer(daemon::installer::Operation),
    /// Check installer compatibility without taking a hold
    Probe,
    /// Stop the daemon and reserve the desktop for an installer
    Hold {
        #[arg(long)]
        owner_pid: u32,
        #[arg(long)]
        session: PathBuf,
    },
}
#[derive(Subcommand)]
enum DaemonAction {
    /// Read the private daemon status
    Status,
    /// Start or gracefully restart the background daemon
    Restart,
    /// Request a graceful stop for this user
    Stop,
}
#[derive(Subcommand)]
enum Displays {
    List,
}
#[derive(Subcommand)]
enum Startup {
    Enable,
    Disable,
    Status,
}
#[derive(Subcommand)]
enum Settings {
    /// Check unsaved MQTT settings and subscriptions from stdin
    TestMqtt,
    /// Read settings, order and the current file revision
    Read,
    /// Save a complete settings request from JSON on stdin
    Write,
    /// Store the MQTT password for this device
    SetPassword {
        /// Refuse if the selected device changed since settings were read
        #[arg(long)]
        device_id: Option<String>,
        /// Refuse if the settings file changed
        #[arg(long, value_name = "TOKEN")]
        revision: Option<String>,
    },
    /// Remove the stored MQTT password for this device
    ClearPassword {
        #[arg(long)]
        device_id: Option<String>,
        /// Refuse if the settings file changed
        #[arg(long, value_name = "TOKEN")]
        revision: Option<String>,
    },
    /// Request removal of the current retained Home Assistant discovery message
    RemoveDiscovery {
        /// Show the current destination and settings revision without connecting
        #[arg(long)]
        dry_run: bool,
        /// Refuse if settings changed since the preview
        #[arg(long, conflicts_with = "dry_run")]
        revision: Option<String>,
    },
    Init {
        /// Preview the settings without creating a file
        #[arg(long, conflicts_with = "force")]
        dry_run: bool,
        #[arg(long)]
        force: bool,
    },
    Validate,
    Path,
}
#[derive(Subcommand)]
enum Profiles {
    /// Rename a profile using the revision on stdin
    Rename {
        name: String,
        new_name: String,
    },
    /// Delete a profile using the revision on stdin
    Delete {
        name: String,
    },
    /// Change MQTT approval using the revision on stdin
    AllowMqtt {
        name: String,
        #[arg(long, required_unless_present = "disable", conflicts_with = "disable")]
        enable: bool,
        #[arg(long)]
        disable: bool,
    },
    List,
    Capture {
        name: String,
        #[arg(long)]
        display_name: Option<String>,
        #[arg(long)]
        force: bool,
    },
    Validate {
        name: String,
    },
    /// Save a verified layout unless a test option is given
    Apply {
        name: String,
        /// Require the settings revision returned by config read
        #[arg(long, value_name = "TOKEN")]
        revision: Option<String>,
        /// Validate without changing displays
        #[arg(long,conflicts_with_all=["temporary","confirm"])]
        dry_run: bool,
        /// Restore after the deadline
        #[arg(long,value_name="SECS",value_parser=clap::value_parser!(u64).range(1..),conflicts_with="confirm")]
        temporary: Option<u64>,
        /// Restore unless you enter keep before the deadline
        #[arg(long,value_name="SECS",value_parser=clap::value_parser!(u64).range(1..))]
        confirm: Option<u64>,
        /// Emit a JSON line when confirmation can begin
        #[arg(long)]
        progress: bool,
    },
}

fn main() -> ExitCode {
    #[cfg(windows)]
    if display2mqtt_windows::startup::isolate_stdio().is_err() {
        return Report::failure(error(1, "Cannot isolate standard handles at startup."))
            .print(std::env::args_os().any(|arg| arg == "--json"));
    }
    let args = std::env::args_os().collect::<Vec<_>>();
    if args.len() == 2 && args[1] == "__watchdog" {
        return if watchdog::child().is_ok() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    let json = args.iter().any(|a| a == "--json");
    let result: Result<Report, Problem> = match Cli::try_parse_from(args) {
        Ok(cli) => {
            let json = cli.json;
            return run(cli).unwrap_or_else(Report::failure).print(json);
        }
        Err(e) if !e.use_stderr() => {
            let text = e.to_string();
            let mut r = Report::new("", json!({"text":text}));
            for line in text.lines() {
                r.line(line);
            }
            Ok(r)
        }
        Err(_) => Err(error(2, "Invalid arguments. See display2mqtt --help.")),
    };
    result.unwrap_or_else(Report::failure).print(json)
}

fn default_path() -> Result<PathBuf, Problem> {
    std::env::var_os("APPDATA")
        .map(|p| PathBuf::from(p).join("Display2MQTT/config.toml"))
        .ok_or_else(|| error(3, "Set --config PATH or APPDATA"))
}

fn run(cli: Cli) -> Result<Report, Problem> {
    use Action::*;
    use config::settings::{self, Edit};
    let path = || cli.config.clone().map_or_else(default_path, Ok);
    match cli.command {
        #[cfg(any(windows, feature = "sim"))]
        Maintenance(self::Maintenance::Installer(op)) => return daemon::installer::run(op),
        Maintenance(self::Maintenance::Probe) => {
            return Ok(Report::new(
                "Maintenance protocol 1",
                json!({"maintenance":1}),
            ));
        }
        Maintenance(self::Maintenance::Hold { owner_pid, session }) => {
            #[cfg(any(windows, feature = "sim"))]
            return Ok(daemon::maintenance::hold(owner_pid, &session).unwrap_or_else(|r| r));
            #[cfg(not(any(windows, feature = "sim")))]
            {
                let _ = (owner_pid, session);
                return Err(error(1, "unsupported platform"));
            }
        }
        Daemon {
            action: Some(DaemonAction::Stop),
            ..
        } => return daemon::stop(),
        #[cfg(any(windows, feature = "sim"))]
        Daemon {
            action: Some(DaemonAction::Status),
            ..
        } => return Ok(daemon::control::status()),
        #[cfg(any(windows, feature = "sim"))]
        Daemon {
            action: Some(DaemonAction::Restart),
            ..
        } => return Ok(daemon::control::restart(cli.config)),
        #[cfg(not(any(windows, feature = "sim")))]
        Daemon {
            action: Some(_), ..
        } => return Err(error(1, "unsupported platform")),
        Daemon { background, .. } => {
            let result = daemon::run(background, || {
                #[cfg(any(windows, feature = "sim"))]
                if background && cli.config.is_none() {
                    return startup::saved_config()?.map_or_else(path, Ok);
                }
                path()
            });
            if background && matches!(result, Err(Problem(9, _))) {
                daemon::files::background_busy();
            }
            return result;
        }
        #[cfg(any(windows, feature = "sim"))]
        Startup(self::Startup::Status) => {
            return Ok(
                startup::run(self::Startup::Status, path, false).unwrap_or_else(|e| {
                    let mut r = Report::failure(e);
                    r.data = json!({"code":"startup_unavailable"});
                    r
                }),
            );
        }
        #[cfg(any(windows, feature = "sim"))]
        Startup(action) => return startup::run(action, path, cli.config.is_some()),
        #[cfg(not(any(windows, feature = "sim")))]
        Startup(_) => return Err(error(1, "unsupported platform")),
        Config(Settings::ClearPassword {
            device_id: Some(id),
            revision: None,
        }) => return password::clear(&id),
        Config(Settings::RemoveDiscovery { dry_run, revision }) => {
            #[cfg(any(windows, feature = "sim"))]
            return Ok(daemon::control::remove_discovery(
                path(),
                dry_run,
                revision.as_deref(),
            ));
            #[cfg(not(any(windows, feature = "sim")))]
            {
                let _ = (dry_run, revision);
                return Err(error(1, "unsupported platform"));
            }
        }
        Config(action @ (Settings::SetPassword { .. } | Settings::ClearPassword { .. })) => {
            let config_path = path()?;
            let (set, expected, revision) = match action {
                Settings::SetPassword {
                    device_id,
                    revision,
                } => (true, device_id, revision),
                Settings::ClearPassword {
                    device_id,
                    revision,
                } => (false, device_id, revision),
                _ => unreachable!(),
            };
            let (cfg, token) = if let Some(token) = revision.as_ref() {
                match settings::credential_config(&config_path, token) {
                    Ok(cfg) => (cfg, token.clone()),
                    Err(report) => return Ok(report),
                }
            } else {
                match config::load_with_revision(&config_path) {
                    Err(_) if expected.is_some() => return Ok(settings::conflict()),
                    cfg => cfg?,
                }
            };
            if expected.is_some() && cfg.mqtt.as_ref().map(|m| &m.device_id) != expected.as_ref() {
                return Ok(settings::conflict());
            }
            let mqtt = cfg
                .mqtt
                .as_ref()
                .ok_or_else(|| error(3, "Missing MQTT settings"))?;
            display2mqtt_mqtt::Topics::new(mqtt).map_err(|e| error(3, e))?;
            return if set {
                password::set(mqtt, &config_path, &token)
            } else if revision.is_some() {
                settings::with_revision(&config_path, &token, || password::clear(&mqtt.device_id))
            } else {
                password::clear(&mqtt.device_id)
            };
        }
        Config(Settings::TestMqtt) => return Ok(settings::test_mqtt()),
        Config(Settings::Read) => return Ok(settings::read(&path()?)),
        Config(Settings::Write) => return Ok(settings::edit(&path()?, Edit::Write)),
        Profiles(self::Profiles::Rename { name, new_name }) => {
            return Ok(settings::edit(&path()?, Edit::Rename(name, new_name)));
        }
        Profiles(self::Profiles::Delete { name }) => {
            return Ok(settings::edit(&path()?, Edit::Delete(name)));
        }
        Profiles(self::Profiles::AllowMqtt { name, enable, .. }) => {
            return Ok(settings::edit(&path()?, Edit::Allow(name, enable)));
        }
        Config(Settings::Path) => {
            let p = path()?;
            return Ok(Report::new(
                p.display().to_string(),
                json!({"path":p.to_string_lossy()}),
            ));
        }
        Config(Settings::Validate) => {
            config::validated(&path()?)?;
            return Ok(Report::new("Configuration valid", json!({"valid":true})));
        }
        Profiles(self::Profiles::List) => {
            let c = config::load(&path()?)?;
            let names: Vec<_> = c.profiles.keys().map(ProfileName::as_str).collect();
            let mut r = Report::new("", json!({"profiles":names}));
            for n in names {
                r.line(config::profile_title(&c, n));
            }
            return Ok(r);
        }
        _ => {}
    }
    if let Profiles(self::Profiles::Apply {
        progress: true,
        confirm,
        ..
    }) = &cli.command
        && (!cli.json || confirm.is_none())
    {
        return Err(error(2, "--progress requires --json and --confirm."));
    }
    // A stale request must not even trigger startup recovery. Keep the
    // parsed snapshot so validation and application cannot reopen the file.
    let pinned = if let Profiles(self::Profiles::Apply {
        revision: Some(token),
        ..
    }) = &cli.command
    {
        match settings::apply_config(&path()?, token) {
            Ok(cfg) => Some(Box::new(cfg)),
            Err(report) => return Ok(report),
        }
    } else {
        None
    };
    let changes = matches!(
        cli.command,
        Restore { .. } | Profiles(self::Profiles::Apply { dry_run: false, .. })
    );
    let rt = runtime::open(changes, matches!(cli.command, Restore { extend: true, .. }))?;
    #[cfg(any(windows, feature = "sim"))]
    if changes {
        daemon::maintenance::admit(&rt.dir)?;
    }
    let verbose = cli.verbose;
    match cli.command {
        Doctor => Ok(rt.doctor(path().and_then(|p| config::validated(&p)), verbose)),
        Restore { known_good, extend } => rt.change(
            runtime::Change::Restore(if extend {
                self::Restore::Extend
            } else if known_good {
                self::Restore::KnownGood
            } else {
                self::Restore::Previous
            }),
            verbose,
        ),
        Profiles(self::Profiles::Apply {
            name,
            dry_run: false,
            revision: _,
            temporary,
            confirm,
            progress,
        }) => {
            let mode = if let Some(n) = temporary {
                ApplyMode::Temporary(Duration::from_secs(n))
            } else if let Some(n) = confirm {
                ApplyMode::Confirm(Duration::from_secs(n))
            } else {
                ApplyMode::Permanent
            };
            rt.change(
                runtime::Change::Apply {
                    path: path(),
                    pinned,
                    name,
                    mode,
                    progress,
                },
                verbose,
            )
        }
        action => {
            let t = rt.backend.topology().map_err(backend)?;
            match action {
                Status | Displays(_) => {
                    let mut r = Report::default();
                    if matches!(action, Status) {
                        let cfg = path().and_then(|p| config::load(&p)).ok();
                        let name = cfg.as_ref().and_then(|c| active_profile(c, &t, None));
                        let label = name.as_ref().map(ProfileName::as_str);
                        r.data["profile"] = json!(label);
                        r.line(format!(
                            "Profile: {}",
                            label.zip(cfg.as_ref()).map_or_else(
                                || "unknown".into(),
                                |(key, c)| config::profile_title(c, key)
                            )
                        ));
                    }
                    r.displays(&t, verbose);
                    if matches!(action, Displays(_)) && cli.json {
                        let aliases = path()
                            .map_err(|_| "config_missing")
                            .and_then(|p| settings::aliases(&p, &t));
                        r.data["alias_error"] = json!(aliases.as_ref().err());
                        let aliases = aliases.ok();
                        for (row, output) in r.data["displays"]
                            .as_array_mut()
                            .unwrap()
                            .iter_mut()
                            .zip(&t.outputs)
                        {
                            row["alias"] = json!(aliases.as_ref().and_then(|a| {
                                a.iter()
                                    .find(|(_, key)| **key == output.key)
                                    .map(|(alias, _)| alias.as_str())
                            }));
                        }
                    }
                    Ok(r)
                }
                Config(Settings::Init { force, dry_run }) => {
                    config::capture(&path()?, &t, None, None, force, dry_run)
                }
                Profiles(self::Profiles::Capture {
                    name,
                    force,
                    display_name,
                }) => config::capture(
                    &path()?,
                    &t,
                    Some(profile(&name)?),
                    display_name.as_deref(),
                    force,
                    false,
                ),
                Profiles(
                    self::Profiles::Validate { name } | self::Profiles::Apply { name, .. },
                ) => runtime::validate(
                    &*rt.backend,
                    &match pinned {
                        Some(cfg) => *cfg,
                        None => config::load(&path()?)?,
                    },
                    &profile(&name)?,
                    &t,
                    verbose,
                ),
                _ => unreachable!(),
            }
        }
    }
}
fn profile(s: &str) -> Result<ProfileName, Problem> {
    ProfileName::new(s).map_err(|e| error(3, e.0))
}
