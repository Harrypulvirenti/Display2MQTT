# Architecture

Display2MQTT switches Windows display outputs on and off by applying named profiles, from the window, tray,
command line or MQTT. This page describes the design. Each claim about Windows is marked **documented**,
**verified** (seen on the reference PC by the proof of concept) or **assumed** (to confirm on hardware).

## What it controls, and what it cannot

It controls which outputs of the PC carry a picture. It does not control the monitor's input selector. Many
monitors move to another live input when the current one loses its signal; that is the monitor's behaviour,
and the application can neither command it nor see it. State and results therefore describe **Windows
display state only**.

```mermaid
flowchart LR
  CLI[CLI] --> Engine
  MQTT[MQTT client] --> Engine
  Events[Windows events] --> Daemon --> Engine
  Engine[Transition engine] --> Planner --> Backend{{DisplayBackend}}
  Backend --> Win32[Win32 backend]
  Backend --> Sim[Simulator, dev only]
  Engine --> Journal[(Journal and snapshots)]
  Watchdog[Watchdog process] --> Journal
  Watchdog --> Engine
```

## Crates

| Crate | Owns | Must not know |
|---|---|---|
| `display2mqtt-core` (`crates/core`) | identity, topology, configuration, planner, transition engine, journal, `DisplayBackend`, simulator (`sim` feature) | Windows, MQTT, terminal output |
| `display2mqtt-windows` (`crates/windows`) | Win32 backend, session checks, cross-process lock, window messages, autostart, credentials | MQTT, CLI |
| `display2mqtt-mqtt` (`crates/mqtt`) | payload types, command validation, discovery payload, client loop | Windows |
| `display2mqtt` (`crates/app`) | console executable with CLI, daemon and hidden `__watchdog` command, plus a [GUI launcher](adr/0005-startup.md) | |
| `display2mqtt-ui` (`crates/ui`) | [Window and tray](adr/0007-window-and-tray.md), using the sibling CLI | Direct display and broker access |

`core`, `mqtt` and `app` compile and test on macOS and Linux. `windows` compiles to an empty crate there.
Off Windows, the executable has only the simulator, and only when built with `--features sim`; without it,
display commands fail with "unsupported platform". A `compile_error!` rejects `sim` together with a Windows
release build.

Our own code is synchronous. The daemon has three threads: transitions, MQTT and the Windows message loop,
connected by bounded channels. The MQTT library may bring its own current-thread runtime.

## Four separate things

1. **Output identity**: what Windows reports for a connected target. Technology, EDID manufacturer and
   product (such as `ABC1234`), friendly name, monitor device path, adapter device path, connector instance.
2. **Alias**: the user's name for an output, such as `direct_dp`, with the rule that recognises it.
3. **Runtime key**: adapter LUID and target id, valid only for one topology read. Opaque outside the
   backend. Never stored: LUIDs change at reboot (documented) and target ids can change with drivers.
4. **Profile**: the desired state of aliases.

### Recognising an output

A display rule has any of `technology`, `hardware_id`, `connector_instance` and `device_path`. **Every field
present must match**, and exactly one connected output must match the rule:

- none: `display_missing`;
- more than one: `display_ambiguous`, listing the candidates and the field that would separate them;
- one output matched by two aliases: a configuration error.

One monitor on two cables usually differs in technology and often in product code, while its serial number is
the same. The serial is therefore never used for matching and never printed in full. `device_path` contains
the target id and changes with the port, so `config init` and `profiles capture` add it only when nothing
else separates two outputs.

## Profiles

```toml
[displays.direct_dp]
technology = "displayport"
hardware_id = "ABC1234"

[displays.kvm_hdmi]
technology = "hdmi"
hardware_id = "ABC1235"

[profiles.gaming]
display_name = "DisplayPort only" # optional local label
unattended = true                 # may be applied over MQTT
off = ["kvm_hdmi"]                # these must end up inactive
other_displays = "refuse"         # refuse (default) | keep | off

[[profiles.gaming.on]]
display = "direct_dp"
primary = true
resolution = "3440x1440"
refresh = "144"                   # "144", "59.94" or "60000/1001"
# position = [0, 0]               # default: left to right, primary at the origin
```

- `other_displays` decides about connected outputs the profile does not name. `refuse` stops if one of them
  is **active**, so a renamed or unrecognised monitor is never switched off by accident.
- An alias in `off` that is not connected is already off: not an error. An alias in `on` that is missing is.
- `keep` leaves unnamed active outputs where they are relative to the new primary's present position (relative to
  the present origin if that output was off). If they would overlap a named one, the change is refused: name
  them in `on` instead. Explicit positions only arrange the named outputs among themselves.
- An alias is 1 to 64 characters of `[A-Za-z0-9_-]`, because it becomes part of Home Assistant ids. A profile name is
  1 to 64 bytes of visible text without leading or trailing spaces. This key is the automation name.
- The tray and window show `display_name` when present and the key otherwise. Only explicit labels are
  checked against all other keys and labels after lowercasing. Existing case-distinct keys stay valid.
  See [layout names](cli.md#layout-names) for the character rules. Labels play no part in planning,
  profile matching, MQTT approval, discovery or command handling.
- Exactly one primary, at least one `on`, no alias in both lists, no overlap of desktops.
- Refresh rates are rationals. Matching a request against a reported rate tolerates the usual
  representations of one rate (`143.999` for `144`), never a different one (`59.94` and `60` differ).
- Rotation, scaling and pixel format are kept from the current or last captured state, not configured.

A profile captured from the running system can also carry an opaque `timing` value for each output. See
_Building a configuration_.

### Driver custom scaling

**Documented.** [QueryDisplayConfig](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-querydisplayconfig)
returns default target details for inactive paths. Only an active path can establish that it uses
[custom scaling](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ne-wingdi-displayconfig_scaling).
Microsoft reserves explicit custom requests for vendor software that may have private driver context.
For an observed custom preference we submit `PREFERRED` during validation, apply, save and recovery.
This asks for the database preference or a default. [Validation](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setdisplayconfig)
tests the configuration. The [driver can substitute scaling](https://learn.microsoft.com/en-us/windows-hardware/drivers/display/scaling-the-desktop-image)
even after successful validation. Whether the original transformation returns is unverified.

An active output's live preference wins. For reactivation a matching custom capture uses
`v2:custom:` followed by the ordinary signal payload with preferred scaling. Other captures retain
`v1:`. A mode edit drops the stale timing from the plan and produces a warning if the capture
recorded custom scaling. Without a usable capture an inactive output uses the driver preference.
The previous journal snapshot can also provide evidence of custom scaling on reactivation.
That evidence only affects warnings. Layout comparisons, retries and recovery decisions follow
ADR 0002 unchanged.

**Warning limits.** A custom output without usable timing triggers a warning at capture, but
its profile has no scaling marker. If the output is off and neither its profile nor the previous
snapshot records custom scaling, the app cannot detect its loss on reactivation. A crash can also
lose a warning that depended on the profile marker alone.

The version 1 journal and known-good JSON store custom scaling as `Preferred` with an optional
`custom_scaling` hint in the active state. Only literal `true` alongside `Preferred` records a
live custom preference. Both submit the same scaling. Snapshots keep ordinary `v1:` timing
when available. The hint never changes it. Older readers ignore the hint and older writers drop
it. A literal `Custom` enum value would make an older reader quarantine the file.
The TOML and settings JSON shapes are unchanged.
Older Windows backends reject a profile's v2 timing when they need to decode it.

## The backend

```rust
pub trait DisplayBackend {
    /// Every connected output, active or not, from one consistent read.
    fn topology(&self) -> Result<Topology, BackendError>;
    /// Supported modes, or None when Windows does not say (often the case for an inactive output).
    fn modes(&self, output: &OutputKey) -> Result<Option<Vec<DisplayMode>>, BackendError>;
    /// Ask Windows whether it would accept the plan. Changes nothing.
    fn validate(&self, plan: &Plan) -> Result<(), BackendError>;
    /// Apply the whole plan in one call.
    fn apply(&self, plan: &Plan, persistence: Persistence) -> Result<(), BackendError>;
    /// Last resort: ask Windows to turn every connected output on.
    fn extend_all(&self) -> Result<(), BackendError>;
    /// Whether this process may change displays, and why not.
    fn session(&self) -> Result<SessionState, BackendError>;
}
```

`Plan` is the **complete** desired set of active outputs, resolved against one `Topology`. Its constructor
rejects an empty set, so no caller can express "no displays". A plan also remembers which outputs
it knew about. `Plan::check_current` compares that with a new read: an active output the plan has never seen, or
a wanted output that is gone, is `TopologyChanged`. The engine calls it, and `apply` calls it again right before
the Windows call, because Windows switches off every output that the supplied configuration leaves out. Display change events are a separate channel
owned by `app`, not part of the trait.

### Building a configuration (Windows)

1. `QueryDisplayConfig(QDC_ALL_PATHS)`, retried when the buffer size changes between calls. Names and
   identities come from `DisplayConfigGetDeviceInfo`.
2. For each wanted output choose one path: the one already active, otherwise one whose source is free. Two
   outputs never share a source (that would be a clone).
3. Source mode from the profile. Target mode, in this order: the current mode if it already fits; the
   captured `timing`; otherwise no target mode, with the requested rate in the path's `refreshRate`. The last
   form is documented for a caller that supplies no target mode, but unproven on the reference PC: the proof of
   concept only reused captured modes. `config init` and `profiles capture` therefore store the timing of every
   active output, and are best run while all of them are on.
4. `SDC_VALIDATE | SDC_USE_SUPPLIED_DISPLAY_CONFIG` (0x60, verified), then `SDC_APPLY` with the same
   arrays. `SDC_ALLOW_CHANGES` is only added when no target mode was supplied, and the read-back then has
   to match the request exactly as in every other case.
5. Persistence: a plain apply is not written to Windows' display database (documented flag
   `SDC_SAVE_TO_DATABASE`). Temporary changes stay unsaved. A verified transition is saved, so that Windows
   does not bring back the old layout after sleep or a reboot (**assumed**, on the hardware checklist).

Legacy mode indices are used, without the virtual-mode flags (verified).

### Session

Display changes need the interactive console session (documented; `ERROR_ACCESS_DENIED` otherwise). The
backend refuses in session 0 and in a remote session. A sandboxed parent process can cause the same error:
the message says so. A locked screen is not refused in advance, because its effect is unknown; the
validation call, which changes nothing, decides.

## Transitions

One engine runs every change, whoever asked. A per-user named mutex, shared by CLI, daemon and watchdog,
lets one transition run at a time.

```mermaid
stateDiagram-v2
  [*] --> Resolve
  Resolve --> NoChange: already in the requested state
  Resolve --> Validate
  Validate --> Failed: refused, nothing changed
  Validate --> Applying: snapshot and journal written
  Applying --> Verify
  Verify --> Committed: read-back matches
  Verify --> RollingBack: mismatch or timeout
  RollingBack --> RolledBack
  RollingBack --> ExtendAll: the previous state cannot be restored
```

- **Verify** reads the topology until it matches or a limit passes (default 5 s, checking more slowly over
  time). It compares active outputs, primary, resolution, refresh rate and position.
- **No change** makes no call to Windows' apply function and writes nothing.
- The engine returns a typed `Outcome`: `NoChange`, `Applied`, `RolledBack`, `Failed`, `RecoveryFailed`,
  each with the observed state and the duration.

### Journal and recovery

State lives in `%LOCALAPPDATA%\Display2MQTT\`, written to a temporary file and then renamed.

- `journal.json`: the current or last transition. Random id, kind, state, target, previous snapshot,
  restore attempts.
- `known-good.json`: the last committed configuration.

A **snapshot** stores identities and modes, never runtime keys, and is resolved again against the present
hardware before use. It also lists the outputs that were connected but off. It is refused when an output that
it does not know is active now, so that a restore never switches off a monitor connected since. An output saved
with a device path is only recognised by that path: a replacement of the same model is not the same output. A corrupt or unknown-version file is set aside and reported, never guessed at.

**After an interruption**, the next start that finds an unfinished journal takes the lock and compares: the
target state is there, so it is committed; the previous state is there, so it is closed; neither, so the
previous state is restored in **one recovery**: a few tries over at most 10 seconds, because an output can need a
moment to come back, then `extend_all`. A failed recovery is recorded and never started again automatically, so
there is no loop. A rollback after a failed switch follows the same rule.

**Interactive tests** use a watchdog, a second hidden process of the same executable:

1. The journal entry is written as `pending`, with a new id.
2. The watchdog starts, opens the journal and signals that it is ready. If it does not, nothing is applied.
3. The change is applied and verified.
4. Confirmed: the layout is saved, the entry becomes `committed` and the watchdog is told to leave.
5. Not confirmed in time, or either process died: the other one takes the lock and restores the previous state.
   A journal that is missing or unreadable is no reason to give up; the watchdog remembers what to restore.

One test runs at a time. Both processes hold one named slot per user, and while it is taken every other transition is
refused as busy, except `restore --extend`, which ends the test once every output is on. The exact rules are in
[ADR 0002](adr/0002-recovery.md).

`--temporary N` always restores after N seconds. `--confirm N` restores unless the user confirms.
Unattended transitions verify and roll back in-process and do not start a watchdog.

During initial verification of `--confirm`, an output that was off without a hardware ID or device path
can reveal its model on the same runtime key. Both guards then require the learned identity to match
uniquely. A path first seen on activation stays optional. A same-model replacement with identical
matching fields cannot be distinguished. See [ADR 0002](adr/0002-recovery.md).

A `pending` entry is never committed by a later start, even if its target is in place: nobody confirmed it. Once
both processes of a test are gone, the next start restores. An
interrupted rollback is not repeated either: if neither known state is in place, the next start calls `extend_all`.

After verification the engine asks Windows to save the layout. If only that fails, the switch stands and the outcome
says that it was not saved.

`restore` returns to the state before the last transition, `restore --known-good` to the last committed
one, and `restore --extend` turns every output on without needing any file.

## Command line

```text
display2mqtt doctor [--json]
display2mqtt displays list [--json]
display2mqtt status [--json]
display2mqtt profiles list | capture NAME [--display-name LABEL] | validate NAME
display2mqtt profiles rename NAME NEW_NAME | delete NAME
display2mqtt profiles allow-mqtt NAME (--enable | --disable)
display2mqtt profiles apply NAME [--revision TOKEN] [--dry-run | --temporary SECS | --confirm SECS [--progress]]
display2mqtt restore [--known-good | --extend]
display2mqtt config init | validate | path
display2mqtt config read | write | set-password | clear-password
display2mqtt config test-mqtt
display2mqtt daemon [status | stop | restart]
display2mqtt startup enable | disable | status
```

Global: `--config PATH`, `--json`, `--verbose`. The CLI works directly on Windows, with or without a daemon;
the shared lock keeps them apart, and the daemon notices the change through its display events.

| Exit code | Meaning |
|---|---|
| 0 | done, or already in the requested state |
| 1 | unexpected error |
| 2 | wrong usage |
| 3 | configuration invalid or not found |
| 4 | display missing, ambiguous or unexpected |
| 5 | Windows refused the configuration; nothing changed |
| 6 | change failed and the previous state was restored |
| 7 | change failed and recovery failed |
| 8 | this session cannot change displays |
| 9 | another transition is running |

The window and tray send the exact file `revision` from `config read` with each profile switch.
With `--revision`, the CLI checks and parses one read before recovery or display validation.
A mismatch returns `config_changed`. The UI reloads settings even if the daemon revision is
unchanged and waits for another choice. Without the option, apply retains its usual read after recovery.

The JSON response to `profiles capture` includes the `revision` of the bytes published. The window
checks that revision on read-back and before restarting background control. A later edit causes a
reload without an automatic restart.

JSON output has `schema_version`. Messages go to stderr, results to stdout.

## Configuration

`%APPDATA%\Display2MQTT\config.toml`, or `--config`. Unknown keys are errors.
A test parses [the example file](../config/example.toml). For password storage see
[the MQTT contract](mqtt.md#credentials).

See [output rules](#recognising-an-output) and [profiles](#profiles) for the display sections.
Omit `[mqtt]` for local use. These are file defaults. The window proposes encryption and
the Display2MQTT integration for a new connection, with MQTT discovery off.

| Section | Key | Meaning and default |
| --- | --- | --- |
| `mqtt` | `host`, `device_id` | Required broker hostname or IP address and unique [device ID](mqtt.md#topics). |
| `mqtt` | `username` | Omit for anonymous access. Store passwords separately. |
| `mqtt` | `tls`, `port` | Encryption defaults to false. Port defaults to 8883 with TLS or 1883 without. Use TLS for remote connections. |
| `mqtt` | `topic_prefix` | Base prefix, default `display2mqtt`. |
| `mqtt` | `allow_restore` | Permit [known-good restore](mqtt.md#commands), default false. |
| `mqtt` | `max_command_age_s` | Age limit in seconds for timestamped commands, default 30. |
| `mqtt.discovery` | `enabled`, `prefix` | [Discovery](mqtt.md#home-assistant-discovery) defaults to false. Prefix defaults to `homeassistant`. |
| `mqtt.discovery` | `birth_topic` | Defaults to the discovery prefix followed by `/status`. |
