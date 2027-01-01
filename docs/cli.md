# Display2MQTT command line

Prefer the window? Follow the [user guide](guide.md).

Use `display2mqtt --help` or add `--help` to any command. `--version` prints the application version.
Windows builds use the interactive console session for display changes. An unsupported platform reports
`unsupported platform` and exits 1. Configuration inspection works without a display backend.

## Start with the current layout

Turn on the displays you want to capture, then run these commands.

```text
display2mqtt displays list
display2mqtt config init
display2mqtt profiles list
display2mqtt doctor
```

The default file is `%APPDATA%\Display2MQTT\config.toml`. Use `--config PATH` to choose another file.
Global options work before or after the command. Use `--verbose` to include device paths in display
details. Review these identifiers before sharing output. The CLI does not collect serial numbers.

| Command | Result |
| --- | --- |
| `config path` | Print the selected path even if the file is absent. |
| `config set-password [--device-id ID] [--revision TOKEN]` | Store or replace this device’s MQTT password. The optional ID must match the configuration. |
| `config clear-password [--device-id ID] [--revision TOKEN]` | Remove the selected credential. Succeeds if already absent. An explicit valid ID works without a file when the revision is omitted. |
| `config remove-discovery [--dry-run \| --revision TOKEN]` | Preview the destination or request discovery removal with the daemon stopped. |
| `config validate` | Check profile rules, layouts and any configured MQTT settings. |
| `config init [--force \| --dry-run]` | Capture the layout as `current` and create an `<alias>_only` profile for each active display. Use `--dry-run` for a preview. |
| `profiles capture NAME [--display-name LABEL] [--force]` | Save the current layout under a name of your choice. Quote names containing spaces. |
| `profiles list` | Show configured names in file order. |
| `displays list` | Show connected displays, including inactive ones. |
| `status` | Show the observed layout and a matching profile, or `unknown` when no match is available. |
| `doctor` | Check version, session, displays, modes, configuration, every profile and the journal without applying changes. |

Capture reuses matching aliases. New names come from the connection type, for example `dp`, `hdmi`
and `hdmi_2`. A connector instance can separate otherwise identical displays. A device path is the last
resort and can change when a cable moves. Ambiguous matches stop capture. Each active display contributes
its position, resolution, exact refresh rate and available timing. In each single-display profile that
display is primary at the origin. For an inactive output, turn it on and rerun capture to obtain timing.
Generated profiles refuse unexpected active displays. They have `unattended = false` so MQTT cannot apply them.

If capture warns about **custom scaling**, test the profile before enabling unattended use.
Windows can change how the image fits the screen when an output comes back on. A successful
switch or restore can therefore include a warning on stderr and in the JSON `warning` string.
For a switch over MQTT, look in `daemon.log` for the same warning. MQTT payloads stay unchanged.
If the image looks wrong, set custom scaling again in the graphics driver, then capture the
profile again with the output on. Check it after editing a captured mode too. This concerns
how the driver fits the image to the screen, independently of Windows text size.

Finish any timed test before changing builds. Older builds can read the saved layout but lose
the custom scaling markers on rewrite and cannot apply the new custom timing. Keep a backup
of the configuration before downgrading.

Initialization refuses an existing file. Capture refuses an existing profile name. Use `--force` to
replace these entries. Both `config init --force` and `profiles capture NAME --force` compare
the approved profiles before and after the entire capture. If any lose approval, the result
includes `"previously_allowed":true` and one warning per affected profile in JSON and on
stderr. Restart the daemon to apply the revocation. Unrelated profiles and settings remain
in place. Capture updates array elements in place to keep comments. If an array changes length,
review the key named in the warning. Comments on removed entries may no longer apply.

Forced rewrites and changes saved through the settings commands below back up the original
bytes beside the configuration. The first independent copy, `.bak`, stays permanently.
Later copies start at `.bak.1`. Only regular backups set the next number. Windows also counts
names that differ in case when choosing a number. If the largest number is occupied, the
CLI uses a gap. It tries up to 256 candidates when names collide, without overwriting them.
After writing and syncing the new copy, the CLI keeps it and up to eight older numbered copies.
Only regular files named exactly like
`config.toml.bak.12` for the selected file qualify. Links, reparse points, directories, zero,
leading zeroes and extra suffixes are skipped. A cleanup failure can leave extra copies and
does not fail the save. Keep unrelated files outside this naming scheme.

Reading a configuration through a symbolic link or Windows reparse point is allowed. To edit it,
pass the real path shown in the error with `--config`. On Unix, new files are private to the user
(mode 0600 or stricter). Replacements and backups retain only the original owner's read and write
permission bits, subject to the process umask. On Windows, new files inherit the folder's access
rules. For a Windows rewrite, staging files and independent backups copy the existing file's access
rules before receiving any bytes. Backups keep a protected copy of those rules. The staged file
keeps the original inheritance settings. Windows refuses a read-only destination or a mismatch
in access rules before publication. A same-folder rename with `MoveFileExW` replaces the file.
The rename does not preserve the old file’s alternate streams, attributes such as hidden or
compressed, or creation time.

An encrypted settings file (EFS) is refused before anything is written, because the new file would not be
encrypted. The check of access rules covers the owner and the access list. It does not cover integrity labels or audit
rules. The program checks that the file is unchanged just before it replaces it. An edit by another program in
the instant after that check can still be overwritten. When a backup is made, it holds the version from before that edit.

A writer reserves `<file>.display2mqtt.tmp` in the same directory and publishes a complete file.
Initial creation requires hard-link support. A second writer that finds a staging file stops immediately.

If Windows denies replacement because of access, sharing or locking, the writer waits up to
about two seconds, checking the original contents and access rules before each new attempt.
A read-only file is refused immediately. If contention persists and the original is still
unchanged, the writer removes its own staging file and reports “Settings not saved. Windows
refused to replace the file. Close any program using it, check your permissions and try again.”

If Windows reports an error but the destination contains the exact new settings and the staging
file is gone, the save succeeded with a permissions warning. If the writer cannot confirm either
that result or that the original is unchanged, it leaves any files in place and reports that it
could not confirm whether the settings were saved. Check the settings before saving again.

After an interruption, or if the writer cannot confirm the original is unchanged or safely
remove its stage, a staging file can prevent another write. Check for an active writer
before moving it aside. Keep both versions and review any independent edits before saving again.

If Windows cannot verify the permissions after publication, the settings are saved. Keep the
returned revision and check the file permissions. Do not repeat the write.

## Layout names

The profile key is the **automation name**. For example, setup can create `current` (All displays),
`dp_only` (DisplayPort only) and `hdmi_only` (HDMI only). Plain `profiles list`, `status` and
`doctor` show both names when they differ, as in `dp_only — DisplayPort only`. Use the first
name, including its exact case, in commands. Logs and JSON profile references use that key too.

For a new layout, run `display2mqtt profiles capture desk --display-name "My desk"`.
The JSON answer includes `profile` (the key) and `revision` (a token for the exact settings text published).
If a later `config read` returns a different revision, review the intervening changes before restarting
background control. Recapturing with `--force` keeps the existing label unless you supply another.
`config init` keeps existing labels and numbers new suggestions when a label or key is taken.
To change the local label, use **Rename** in the window or edit `display_name` under
`[profiles.desk]` in TOML. In JSON, edit `settings.profiles.desk.display_name` with
`config read` and `config write`. Omitting the field from a complete write removes the label.
The PC then shows the key. An older program refuses a file containing `display_name`, so remove
that field or restore a compatible backup before downgrading.

Use 1–64 UTF-8 bytes of letters, numbers, single spaces between words and the punctuation
`- _ . , ( ) + ' / &`. Use precomposed letters such as `é`. Controls, invisible characters,
direction marks and combining accents are rejected. Capitalisation is preserved. After lowercasing,
a label must differ from every other layout's label and automation name. Look-alike letters from
different alphabets are not detected. Existing keys that differ only by case remain valid.

**Changing the automation name breaks references to the old key.** Use
[`profiles rename`](#change-one-profile) only when you intend to change the key. It keeps any
explicit label. Update commands and automations, restart the daemon and review Home Assistant choices.

## Edit settings through JSON

Plain `config read` prints display and profile counts and whether MQTT is configured.
Run `display2mqtt.exe --json config read` for the full document. Use the same `--config PATH` on every call when
editing an alternate file. A new installation returns

```json
{"schema_version":1,"exit_code":0,"settings":null,"revision":null,"display_order":[],"profile_order":[],"password_stored":null,"effective_mqtt":null}
```

An invalid file returns exit 3 with `"code":"invalid_settings"` and a one-based `line` for
syntax errors (`invalid_toml`). Reads and writes include `field` and a stable `reason` where
known, for example `"field":"profiles.Desk.on[0].refresh","reason":"invalid_refresh"`.
Array indexes start at zero. Other reasons include `invalid_port`, `invalid_host`, `invalid_device_id`,
`invalid_topic_prefix`, `topic_overlap`, `invalid_topic`, `too_long`, `invalid_alias`, `invalid_profile_name`, `invalid_display_name`, `duplicate_display_name`,
`invalid_primary`, `empty_layout`, `overlap`, `invalid_resolution`, `invalid_display`, `invalid_position`,
`invalid_rule`, `unknown_field`, `password_forbidden`, `invalid_value` and `invalid_field`.
An unknown key reports its parent, or `settings` at the root. Paths stop at a password key.
Display and profile names appear only if validated in the existing configuration. Otherwise
the path uses `*`, for example `profiles.*.on[0].refresh`. Rejected values are omitted.
Keep the file for repair. Never treat a failed read as a missing file.

An existing configuration might return

```json
{
  "schema_version": 1, "exit_code": 0, "revision": "opaque",
  "display_order": ["dp"], "profile_order": ["Desk"], "password_stored": null, "effective_mqtt": null,
  "settings": {
    "displays": {"dp": {"technology": "displayport"}},
    "profiles": {"Desk": {"unattended": false, "on": [
      {"display": "dp", "primary": true, "resolution": "1920x1080", "refresh": "60000/1001"}
    ]}}
  }
}
```

`settings` contains the fields present in TOML. Omitted values use the same defaults as the CLI.
Keep exact refresh strings and captured `timing` objects. Treat the response as private because
matching rules can include device paths and MQTT settings can include a user name.
`password_stored` reports storage for the configured device ID, independent of the development
override. It is null without a device ID or when storage cannot be inspected.

`effective_mqtt` is null without MQTT settings. Otherwise it includes the resolved defaults.
For example, the MQTT section in the write example below produces this read-only object.

```json
{
  "host":"broker.example", "device_id":"desktop", "username":null, "tls":true, "port":8883,
  "topic_prefix":"display2mqtt", "allow_restore":false, "max_command_age_s":30,
  "discovery":{"enabled":false, "prefix":"homeassistant", "birth_topic":"homeassistant/status"}
}
```

Display these values but edit only `settings.mqtt` so omitted defaults can still follow changes
to TLS or the discovery prefix.

Use the order arrays for presentation. Join `display2mqtt.exe --json displays list` rows to settings
by `alias` to show the live `name`. Unmatched rows have a null alias. All aliases are null if
configuration loading or unambiguous resolution failed. The top-level `alias_error` is null
on successful resolution or one of `config_missing`, `config_io`, `invalid_settings`,
`display_ambiguous`, `display_double_match` and `resolution_failed`. The display list still works during setup.

### Preview first-time setup

With no file yet, `display2mqtt.exe --json config init --dry-run` captures the same proposed
settings as initialization, including available timing, without writing a file or changing
displays. The [preview fixture](../crates/app/tests/fixtures/settings.json) shows the whole
response. It contains `schema_version`, `exit_code`, `revision` (null), `settings`, `display_order`
and `profile_order`. Keep it in memory, edit it and send it directly to `config write` when
setup finishes. Only a successful preview with exit code zero can be submitted. An existing
file is refused. Preview cannot be combined with `--force`.

### Save all settings

Send one UTF-8 JSON object (up to 4 MiB) to `display2mqtt.exe --json config write` and close stdin.
All JSON requests reject duplicate keys at any depth with `invalid_input`.
Adding MQTT clears any saved password for the chosen device ID, even if the request omits
`clear_password`. For example, to add MQTT to the example above, supply the actual revision.

```json
{
  "schema_version": 1, "revision": "opaque",
  "display_order": ["dp"], "profile_order": ["Desk"],
  "settings": {
    "displays": {"dp": {"technology": "displayport"}},
    "profiles": {"Desk": {"unattended": false, "on": [
      {"display": "dp", "primary": true, "resolution": "1920x1080", "refresh": "60000/1001"}
    ]}},
    "mqtt": {"host": "broker.example", "device_id": "desktop", "tls": true}
  }
}
```

Supply the complete desired document. Omitting a field removes it. To create a profile, add it
to `profiles` or use `profiles capture NAME` for the live layout. MQTT approval defaults to false.
Order arrays are optional. Existing keys keep their positions. New entries follow the supplied
order, then any unlisted new names in sorted order. Each list must contain unique strings.

```json
{"schema_version":1,"exit_code":0,"changed":true,"password_cleared":false,"revision":"new-opaque","restart_required":true,"warnings":[]}
```

In this example there was no password to remove. `changed` reports a file change.
`password_cleared` reports whether the command removed at least one stored password.
A change to `display_name` alone keeps approvals and passwords and returns `restart_required: false`.
Changing daemon settings or clearing a password sets it to true.

Treat the revision as opaque and pass it back unchanged. Null means create only if absent.
The token detects ordinary edits between runs of the same program, including comment-only edits.
It is not a security check. On `config_changed`, reload and reconcile edits. Never retry a stale
document with a fresh token. The staging reservation serialises application writers. An independent
editor can still race the final file check and replacement.

The CLI validates the entire resulting configuration, including MQTT topics, before publication.
Changed files use the same protected replacement and independent backups described above.
A no-op keeps the original bytes and makes no backup. Edits preserve a UTF-8 byte order mark.
Comments follow display aliases when reordering `on` rows in inline arrays or arrays of tables.
Check `warnings` when removing entries because comments attached to them may disappear.

### Change one profile

Each command takes the same stdin envelope, for example
`{"schema_version":1,"revision":"opaque"}`. Use the latest returned revision for the next edit.

| Command after `display2mqtt.exe --json` | Success fields alongside the revision, restart flag and warnings |
| --- | --- |
| `profiles rename Desk Office` | `"previous_profile":"Desk","profile":"Office","unattended":false` |
| `profiles allow-mqtt Office --enable` | `"profile":"Office","unattended":true` |
| `profiles allow-mqtt Office --disable` | `"profile":"Office","unattended":false` |
| `profiles delete Office` | `"deleted_profile":"Office"` |

The CLI compares the parsed settings before and after an edit. Ask for confirmation before
changing the key of an approved profile, deleting it, changing its layout or the matching rules for any
alias it uses in `on` or `off`, or enabling MQTT restore. A complete write also requires
confirmation when it grants or revokes approval, including creation of the first file with
approved profiles. Adding the first broker activates existing `unattended = true` profiles and requires
`confirm_mqtt_change` when any such profile exists. So does removing the broker. Swapping layouts under existing names counts
as a change. Equivalent refresh spellings, comments and writing out existing defaults do not. An unconfirmed request returns

```json
{"schema_version":1,"exit_code":3,"code":"profile_mqtt_enabled","error":"Confirm the change to MQTT-approved profiles."}
```

After asking the user, repeat the same request with `"confirm_mqtt_change":true` at the top level.
A confirmed rename keeps the approval. Both dedicated `allow-mqtt` operations count as explicit
confirmation. Other edit errors include `invalid_input`, `invalid_settings`, `unknown_profile`,
`profile_exists` and `config_io`. A permissions warning after replacement means the save succeeded.
Do not repeat the write.

Saving leaves displays alone. A running daemon can still apply the old approved names until
restarted. Run `daemon restart` to load changes. After reconnect, discovery updates the
options on the same Home Assistant select. Removing the last approved profile removes that select
through the existing two-step discovery update. Update automations that send an old name.
See the [JSON fixtures](../crates/app/tests/fixtures/settings.json) for complete responses.

## Test, apply and restore

Substitute a name from `profiles list` for `dp_only`.

```text
display2mqtt profiles validate dp_only
display2mqtt profiles apply dp_only --dry-run
display2mqtt profiles apply dp_only --temporary 10
display2mqtt profiles apply dp_only --confirm 15
display2mqtt profiles apply dp_only
```

Every form of `profiles apply` accepts `--revision TOKEN`. Use the `revision` from the
`config read` that supplied the profile key. Even a label or comment edit invalidates it.
A mismatch returns exit code 3 and JSON code `config_changed` before display validation or
changes. Read the settings again and choose the layout again. Omit the option to apply
without checking a revision.

Validation and dry runs show the planned layout without applying it. Choose at most one test option.
Times are positive whole seconds. A temporary switch stays in the foreground until its deadline
and restores the previous layout. For confirmation, type **keep** and press Enter before the deadline.
The foreground sends the arrival time of the complete line to the watchdog. Either process can
finish an on-time confirmation, even if the session or lock only becomes available after the deadline.
Verification can take up to five seconds. A match commits the layout. If an on-time confirmation
ends in restoration, the command exits 6. If restoration fails, the engine tries to extend all outputs.
An empty line, other text or end of input requests immediate restoration. Silence restores at the
deadline. A successful requested restoration exits 0. An already matching layout needs no test.

### Ask for confirmation from a window

Run `display2mqtt.exe --json profiles apply Desk --confirm 15 --progress` with pipes for stdin
and stdout. Read one JSON object per line. Only after a verified change that needs an answer,
the program flushes an event like this one.

```json
{"schema_version":1,"event":"confirmation_required","profile":"Desk","remaining_ms":14320}
```

Show the question immediately. The time remaining is measured at emission against the original
watchdog deadline. Write `keep` followed by a newline to accept. Closing stdin, a failed progress
write or silence requests restoration immediately or at expiry. Keep reading until the final
result with `exit_code`. A failure before application or an already matching layout produces
only that result. Without `--progress`, the single JSON result is unchanged.

Plain apply requests a permanent change. Read the verified layout and save result separately.
A switch can succeed even when saving it for later fails. A storage warning can mean the journal or
known-good copy needs attention. Once accepted, the layout stays in place even if publishing the
known-good copy fails. After five seconds of retries the command succeeds with a warning. The next
display-changing start tries again. An unchanged layout makes no new save request.

| Command | Destination |
| --- | --- |
| `restore` | Layout before the last transition |
| `restore --known-good` | Last committed layout |
| `restore --extend` | All connected outputs, without requiring a saved layout |

With no running test or unfinished transition, a partial extension exits 7 and leaves the outputs it activated on so you can retry.

If the state folder is missing, refused or read-only, `restore --extend` can still run. It reports a
storage warning and requires the same console session and transition mutex as other changes. If a
mutex or folder is inaccessible, check ownership and permissions and retry from a normal console.
Mixing elevated and normal consoles can prevent access.

**Only one test can run per user.** During a test, other applies (including a second test),
`restore` and `restore --known-good` exit 9 without changing the layout or journal. Answer the
confirmation prompt, wait for the deadline, or run `restore --extend` to end the test and extend
all outputs. A new test can start once both processes have released the slot. A suspended
foreground command still holds it, even after emergency extension. Resume the command or
close its console before starting another test.

Ordinary display changes first recover interrupted work if the slot is free. Emergency extension
ends a test only after verifying that all connected outputs are extended. If the command fails or
is interrupted before verification, the test continues. With no guard, the next display change
repairs the unfinished entry. Doctor reports a running test even if its journal is missing and
leaves invalid files in place.
Run `doctor` before an interactive test. Its `watchdog` result indicates whether the terminal can start
an independent hidden process. If the terminal confines child processes to a job, open a normal
console window and run the command there. A failed readiness check stops the requested switch.

Keep the command open while testing. A watchdog can restore the previous layout if the foreground
process exits, including after Ctrl+C or console closure. If the watchdog exits unexpectedly the
foreground process requests restoration.
If the journal stays missing, damaged or unreadable for five seconds after timeout or parent loss,
an unretired guard restores from its last validated copy. Damaged files are kept beside the journal.
If the console session is unavailable the guard waits for its return. The timeout includes
startup and sleep. A deadline reached during sleep triggers recovery after resume.

If a process dies between recording acceptance and signalling retirement, and the watchdog also
cannot read the journal for over five seconds, it can restore the previously accepted layout.

Logoff or reboot can end both processes. The next display-changing command checks for interrupted
work before proceeding and restores an unconfirmed layout even if its old deadline appears to be
in the future. `status` and `doctor` leave the layout alone. Windows state lives under
`%LOCALAPPDATA%\Display2MQTT`. The watchdog records recovery results in `watchdog.log` (up to 4 KiB).
Display state describes the PC outputs. A monitor's selected input is unknown.

## Test broker settings before saving

Pipe one UTF-8 JSON line to `display2mqtt.exe --json config test-mqtt`, optionally followed
by one raw password line. Close stdin. Use the same MQTT fields as `settings.mqtt` and the
same password limits as `config set-password`. For example, an anonymous request is

```json
{"schema_version":1,"mqtt":{"host":"broker.example","device_id":"desktop","tls":true}}
```

With a username, supply the password or omit the second line to use the password stored
for that device ID. The development environment override does not participate in this test.
Keep the password out of JSON and arguments. The command saves nothing and starts no daemon.

```json
{"schema_version":1,"exit_code":0,"reachable":true,"tls":"verified","login":true,"subscribe":true,"publish":"unverified"}
```

The test uses a separate client ID, a clean session and no Last Will. It checks login and
the broker's QoS 1 acknowledgement for the two command subscriptions plus the birth topic
when discovery is enabled. It ignores incoming messages and publishes nothing. Publish
permission and message delivery in either direction remain unverified. With TLS off, `tls` is `disabled`. The network test has a
single 15-second limit including name resolution. A failed stage can finish earlier.

Use `code` on failure. Input and credential errors include `invalid_input`, `invalid_settings`,
`invalid_password`, `password_missing` and `password_unavailable`. Connection errors are
`broker_unreachable`, `tls_failed` and `broker_timeout`. CONNACK 2 gives `client_id_refused`,
3 gives `broker_unavailable`, and 4 or 5 gives `login_refused`. A broker refusal in a matching
SUBACK gives `subscription_refused` even if another result grants a lower QoS. CONNACK 1,
an unexpected packet ID, a wrong number of results or an unexpected QoS grant without a
refusal gives `broker_protocol`. See the [control fixtures](../crates/app/tests/fixtures/daemon-control.json).

## Run the MQTT daemon

Add the `[mqtt]` section from [the example](../config/example.toml) with your own broker settings
and a unique device ID. Test each layout locally before setting `unattended = true` for it.
If the broker requires a password, configure `mqtt.username` first. Then run

```text
display2mqtt config validate
display2mqtt config set-password
display2mqtt doctor
display2mqtt daemon
```

Enter the password once at the hidden prompt. Ctrl+C cancels. Ctrl+Break leaves the prompt active.
Paste only one line. The prompt rejects extra text it detects and discards queued console input
before restoring echo. A terminal can deliver more text later, when the shell may run it.

Redirected input supplies the first UTF-8 line, ending with LF, CRLF or EOF. Spaces count.
Empty lines, embedded NUL or CR,
invalid UTF-8 and passwords over 2,560 bytes are refused. The command stores the password
without contacting the broker. Keep it out of arguments and TOML.

Both password commands accept `--revision TOKEN`. Pass the exact token from `config read`
or the latest successful `config write`, with the same configuration path. With this guard
a missing file, a changed revision or a different configured device ID returns exit 3
and `code: config_changed` in JSON. No credential is changed. Reload before trying again.
The CLI checks before reading a password and again under the settings writer reservation
immediately before changing storage. The reservation contains no password. An independent
text editor can still race the final check. Without an explicit revision, `set-password`
uses the revision it read before prompting and takes the same reservation before storing.

For a window, start `display2mqtt.exe --json config set-password --device-id desktop --revision TOKEN` with an
anonymous stdin pipe, substituting the device ID from the settings the user saw. The CLI
checks the configured ID before reading input and immediately before storage. On a mismatch
it returns `config_changed` and stores nothing.
Write one raw UTF-8 line, close the writer and wipe the sender's temporary buffer. Do not send a
JSON string. Windows reads redirected input directly into the CLI's bounded buffer without the
console prompt. The CLI wipes that buffer on success and failure. This cannot erase copies in
the sender or the operating system. The response contains only status and the device ID.

```json
{"schema_version":1,"exit_code":0,"device_id":"desktop","password_stored":true,"restart_required":true}
```

Windows stores passwords per device ID for this user on this PC, so settings files for different
brokers need different device IDs. After validation and staging,
`config write` clears passwords for the current and proposed device IDs before publishing a new
MQTT connection or changing its effective host, port, encryption, user name or device ID.
Setting `clear_password` to false cannot override this. Discovery, topic prefix and profile
permissions alone leave passwords untouched. To remove a password without changing the
connection, set the top-level `clear_password` field to `true`, even if the file is unchanged.
A crash or power loss between clearing and replacement can leave the old settings without a password.

All password changes share one lock in the data directory across settings files. The CLI waits
up to three seconds for it after reading input and reserving the settings file when needed.
On `password_busy` (exit 9), wait and retry the unfinished command. The operating system releases
the lock when the process exits.

If clearing fails (`password_clear_failed`) or replacement is refused (`config_io` with
`reason` set to `replace_refused` for Windows file contention), the command restores usable
passwords while it still holds the writer reservation. Empty or oversized entries are discarded.
On `password_restore_failed`, the file is unchanged but a password must be entered again.
If the file's state is uncertain, check it before proceeding.
The command never restores credentials to an unconfirmed destination.

After success, set any replacement password with the returned revision and new device ID.
If storage fails, retry only `set-password`. Restart after removing a password even if the
file was unchanged.
Use `--config PATH` for another file. **Restart the daemon after changing operational settings or passwords.**

For development, a nonempty `DISPLAY2MQTT_MQTT_PASSWORD` overrides storage at startup.
A password requires a nonempty `mqtt.username`. Omit both for anonymous access.
Use TLS for a remote broker. Sending a password to a non-local
broker without TLS produces a warning. With a username configured, `config set-password`,
`startup enable` and `doctor` warn on stderr even with `--json`, before the daemon connects.
The warning leaves exit codes unchanged and excludes `localhost` and loopback IP addresses.
A refused login produces the log entry
`MQTT login refused, check user name and password`. A network failure produces
`MQTT connection failed`. Repeated attempts stay quiet until the reason changes or
the connection becomes ready again.

One daemon can run per state folder, even across different configurations. A second exits 9 with
“Display2MQTT daemon is already running in this state folder.” The operating system releases the
lock on process exit, including forced termination. Leave `daemon.lock` in place.

The daemon checks for interrupted changes before loading configuration or connecting.
It announces discovery when enabled, verified state and diagnostics before going online.
It accepts commands after the broker acknowledges availability.

| Startup condition | What the daemon does |
| --- | --- |
| Recovery has nothing left to do | Connects even in a remote session or with the monitor off. State can report zero active displays. Diagnostics report the observed session. |
| Display lock busy, local timed test running, or recovery blocked by missing outputs, session restrictions or a display API error | Stays offline and retries recovery. |
| Journal read or write failure, including a recovered layout whose entry could not be closed or removed | Stays offline while recovery is unfinished and retries. |
| Damaged journal | The engine keeps the damaged file beside the journal. The daemon logs the damage and continues after rechecking recovery. |
| Cannot open the private state folder or acquire its lock due to an access error | Exits 1. Check ownership and access permissions. |
| Username configured without a password | Exits 3. Run `display2mqtt config set-password`. |
| Password store unreadable | Stays offline, logs once and retries with the recovery delays below. |
| Missing or invalid configuration or MQTT settings | Exits 3. Run `config validate` and check the MQTT settings. |

Recovery retries after 1, 2, 4, 8, 16 and then 30 seconds between attempts. The daemon
logs the first failure and changes of reason. Ctrl+C stops the wait. The engine can still
try to extend connected outputs if none is active. A recorded failed rollback is never replayed.

Both MQTT command topics accept only configured profiles with `unattended = true`.
JSON `restore` requires `allow_restore = true` and restores the last accepted layout, like
`restore --known-good`. A local timed test or display lock timeout returns `busy`.
A locked console relies on Windows validation. Remote or disconnected sessions and access
denials return `session_unavailable` for changes. When the desktop is readable, diagnostics
report the session. A failed read keeps the last verified state and reports `internal`.
See [the MQTT contract](mqtt.md) for topics and results.

Press **Ctrl+C** for a clean stop. The daemon cancels waiting work, lets a running change
finish verification or rollback, publishes `offline` and disconnects. If MQTT shutdown times
out after 30 seconds, the broker's Last Will covers the lost connection and the process still
waits for the engine. A blocked driver call can delay exit beyond 30 seconds. Pressing
Ctrl+C a second time changes nothing. Closing the console, signing out or losing power can end the process
during a change. The next daemon start or display change checks the journal for recovery.

The private state folder under `%LOCALAPPDATA%\Display2MQTT` also contains these files.

- `daemon.log` records timestamps, start and stop, connection warnings, recovery and transition
  outcomes, durations and storage warnings. It keeps up to 64 KiB plus one 64 KiB backup
  (`daemon.log.1`). Even with `--verbose`, logs omit credentials, network addresses, payloads
  and device paths. Failed log writes do not stop the daemon or a switch. A switch still
  needs space for its recovery journal.
- `entities.json` records the discovery topic and component IDs and platforms after the
  broker acknowledges the final discovery message. Removing a profile updates the select
  options. Removing the last approved profile removes the select. Removed entities are
  announced with only their platform, then omitted. If the file is unreadable, the daemon
  logs a warning and publishes the current list. It may then be unable to remove old entities.

### Moving discovery

After changing the discovery prefix or device ID, or turning discovery off, restart the daemon.
[Cleanup](mqtt.md#moving-or-disabling-discovery) runs after the daemon comes online. It uses
the same broker connection. If the broker disconnects or fails to acknowledge, check write
permission on the old discovery topic and restart the daemon to retry.

The private version 1 `entities.json` also stores the exact broker `host` and `port` and up to
eight `pending` old discovery topics. The oldest is dropped with a warning if a ninth is added.
Before the first publication on a new topic, the daemon saves an optional `intent`. A later
start can clean up this topic even if the PC stopped before the acknowledgment was saved.
If neither write succeeds, follow the manual steps below. With discovery off, the last cleanup
acknowledgment removes the file. Older builds read the acknowledged topic and components,
ignore an intent-only file, discard extra fields when writing and lack the broker check.
An older file can supply component history on the same topic. It cannot authorize clearing
a device. A new acknowledged discovery publication records the broker.

If the log advises manual removal, verify the old device and broker. Clear only its obsolete
retained discovery topic on that broker with an empty retained payload. In Home Assistant,
open Settings > Devices & services > Devices, select the old device if still present and choose
Delete from the Device info menu. A retained discovery message can recreate the device.

## Inspect or restart the background daemon

Run `display2mqtt.exe --json daemon status` for the daemon’s last observation. Use
`status` for a fresh display read.

```json
{"schema_version":1,"exit_code":0,"running":true,"started":true,"connected":true,"last_error":null,"profile":"Desk","config_revision":"123-1234567890abcdef","config_path":"C:\\Example\\config.toml"}
```

With MQTT configured, `config read` and a running daemon’s `daemon status` also report
`runtime_revision` when available. The window compares these opaque values to avoid asking for
a restart after local label or formatting changes. Always use `revision` for edits.

`config_revision` identifies the exact text the daemon loaded, using the same revision as
`config read`. It stays unchanged when the file is edited. It is null until known, when stopped,
or for an older status file. This field is local only.

| `running` | `started` | Meaning |
| --- | --- | --- |
| false | false | Daemon stopped |
| true | null | Daemon present, no current snapshot available |
| true | false | Daemon starting, MQTT agent has yet to start |
| true | true | MQTT agent started, even if disconnected |

Recovery runs before status publication. The daemon updates private `daemon-status.json`
on changes. Readers require both the daemon lease and the exclusive lock for that particular
publication. A crash or failed replacement invalidates the old answer even if its file remains.
Failed writes retry with increasing pauses from 100 milliseconds to five seconds.

Without a current snapshot, `connected` is false and the path, profile and error are null.
`connected` becomes true after the broker acknowledges availability. `last_error` is a
connection or MQTT diagnostic code, or null. A disconnected daemon can report its last
verified profile. Incomplete, inconsistent or unreadable status returns `status_unavailable`.
An inaccessible state directory returns `state_unavailable`.

Run `display2mqtt.exe --json daemon restart` to load saved changes or resume after
`daemon stop`. Use `--config PATH` to choose another file. Otherwise the running daemon's
path wins. If stopped, the registered path wins, then the default. Both startup status
and restart require an absolute launcher path and an absolute configuration override.
An invalid registration gives a null path in startup status and `startup_unavailable`
when restart needs the registration. Keep the launcher beside
the executable. A restart leaves sign-in registration alone.

The command validates the configuration, required password and launcher before stopping.
It waits up to 30 seconds for an idle display lock and an empty timed-test slot.
`busy` or `restart_busy` (exit 9) leaves the daemon alone. It never interrupts a test or
kills a process. It waits up to 30 seconds for a graceful stop and allows five seconds for
the replacement to claim the daemon lock. It then releases the display lock so ordinary
startup recovery can run and waits separately up to 30 seconds for the MQTT agent to start.

```json
{"schema_version":1,"exit_code":0,"running":true,"restarted":true,"config_path":"C:\\Example\\config.toml"}
```

`restarted` is false if the daemon was stopped. A stopped daemon’s old status file is ignored.
If a running daemon’s status is unreadable, restart returns `status_unavailable` before
signalling it, even with an explicit configuration path.

During recovery, a missing or unreadable snapshot leaves readiness unknown. Restart waits
within the same 30-second limit for the replacement’s own `started: true` snapshot with
the selected path. Broker connectivity is optional. If the replacement exits or another
daemon publishes its own status, restart returns `start_failed`.
On `stop_failed` or `stop_timeout` no replacement is launched. A missing launcher gives
`launcher_missing`. On `start_failed` the old daemon may already be stopped. On
`start_timeout` the replacement may still come up. Check status before trying again.

## Start when you sign in

Keep `display2mqtt-launcher.exe` beside `display2mqtt.exe` in a permanent folder.
The [five-step sign-in test](startup-test.md) assumes MQTT is already configured.

| Command | Result |
| --- | --- |
| `startup enable` | Check configuration, MQTT topics, launcher and stored password if a username is configured. Register this user's next sign-in. |
| `startup status` | Show registration, a moved or unexpected target, running state and the last failure since the MQTT agent last started, with its UTC time. |
| `startup disable` | Remove the registration. A running daemon stays up. |
| `daemon stop` | Ask this user's foreground or background daemon to stop gracefully. |

At sign-in or on double-click, the launcher starts the daemon first and then
tries the optional sibling `display2mqtt-ui.exe --tray`. A missing or broken UI
does not interrupt the daemon. A daemon restart leaves the tray alone.
During maintenance the launcher skips the tray and the daemon logs the skipped start.

Double-click **display2mqtt-launcher.exe** to start now. After changing settings, run
`display2mqtt daemon restart`. If stopping takes more than
30 seconds, check status before restarting. A running transition can take longer to finish.
To uninstall, disable startup, stop the daemon and clear any stored password before removing the files.

In `startup status`, `config_path` is the absolute file selected for the next sign-in, including
the default for a registration without an override. It is null for a missing or unrecognised
registration. A readable moved target retains its configured path. Compare this with
`daemon status` before editing. The running instance may use a different file.

Pass `--config PATH` to enable for a different configuration. A double-click uses the
registered configuration even after a move. Status compares the two launcher files by identity.
A different spelling of the same file is fine. A missing or different file reports `moved`.
The combined quoted command must fit 260 UTF-16 code units. After moving the folder, run
enable again with the same configuration option. Windows may delay startup or disable a
registered entry. Check Settings > Apps > Startup. The program cannot read that switch. A crash requires
a manual launch or another sign-in. The environment password override cannot satisfy enable.

A successful agent start clears the failure even while the broker is unreachable.
Starting a second copy leaves the existing daemon and its startup status alone.
A background start that exits with code 9 records `background start skipped (exit 9)`
in the rotating daemon log. This entry does not count as a startup failure.

Enable, configuration validation, doctor and the daemon share the MQTT topic and username
checks. A username can take up to 65,535 UTF-8 bytes. Failed validation leaves registration intact.

Both launch modes allow about half a second for a brief status or stop probe to release
the daemon lock. At background startup, transient file errors retry after 1, 2, 4, 8 and
15 seconds per operation. Stopping during a retry ends the wait without recording a failure.
Invalid configuration, unsafe state paths and duplicate daemons fail promptly. Check
`daemon.log` for failures. A missing executable, inaccessible private state directory or unwritable
log can prevent a record. In that case run `daemon` from a terminal to see the error.

Windows display, device, session and resume messages request a read as soon as the engine is idle.
A second read follows after 500 ms. A five-second fallback covers missed notifications.
Switching users keeps the daemon running. Changes require the active console session.
At sign-out or shutdown the daemon requests the same stop as Ctrl+C. Windows may end it before
the transition or offline publication completes. The Last Will and journal still apply.

## Results and errors

Human results go to stdout. Prompts, warnings and errors go to stderr. With `--json`, stdout contains
one final object with `schema_version` 1 and numeric `exit_code`. Failures include `error` and still print a
human message on stderr. Human output renders control characters, invisible marks and direction
changes as visible escapes. JSON retains the original strings. For example, an unavailable command returns
`{"schema_version":1,"exit_code":1,"error":"not available yet"}`.

Display results contain `displays`. Active rows include `primary`, `position` and `mode`, with refresh
as a numerator and denominator pair. Status includes `profile` or null. Transitions report `outcome`
and `duration_ms`. Applied results include `persisted` and any storage `warning`. For `no_change`,
`persisted` is null. Doctor includes `profiles`, `errors` and, when readable, `unfinished`. With MQTT configured,
doctor reports whether the password is stored, even with an environment override. Without
`mqtt.username`, it says `MQTT password: not needed (no user name)` and ignores storage errors.
JSON still reports `password_stored` when the store is readable and omits it otherwise.
Doctor does not test the broker. It exits according to the first local failure.

| Exit | Meaning |
| --- | --- |
| 0 | Success, including no change or an intentional return to the previous layout |
| 1 | Unexpected failure, unfinished journal, unsupported platform or unavailable command |
| 2 | Invalid arguments |
| 3 | Invalid or missing configuration, profile, capture destination or snapshot |
| 4 | Missing, ambiguous, unexpected or changed display |
| 5 | Backend refused validation |
| 6 | Change failed and the previous layout was restored |
| 7 | Change and recovery failed |
| 8 | Session cannot change displays |
| 9 | Another transition is running or this user already has a daemon |

## Developer checks

Run `cargo test --locked -p display2mqtt --features sim` and `cargo test --locked -p display2mqtt`
separately. The first uses synthetic outputs and saves their state beside the journal under
`%LOCALAPPDATA%/Display2MQTT/sim` (relative to the working directory when LOCALAPPDATA is absent).
Use isolated APPDATA and LOCALAPPDATA directories for manual tests. The simulator writes
**plaintext test data** to `sim/test-password-<device_id>`. Use synthetic values only and supply
them through redirected input on macOS and Linux. The default executable has no
simulator. Only a Windows hardware run can verify an actual display switch.

## Installer maintenance

Setup uses the incoming CLI so a damaged installed program can be repaired.
The version marker identifies installations that support maintenance. The hold
refuses an older running daemon with `incompatible_version`. Close that version
and retry. Never kill a daemon or a watchdog. Removal needs working installed
programs to copy, so repair a damaged installation before removing it.

First ask the installed tray to exit with `display2mqtt-ui.exe --quit` and record
whether it was running. Launch a **temporary copy of the new CLI** asynchronously,
retaining its process handle.

```text
display2mqtt.exe --json maintenance hold --owner-pid PID --session DIRECTORY
```

Use the installer's own live PID and a fresh real temporary directory with no prior
signals. Keep that directory until the helper exits. No pipes are required. Poll for
`ready.json` and check for helper exit concurrently. A successful file looks like

```json
{"schema_version":1,"exit_code":0,"ready":true,"running":true,"config_path":"C:\\Example\\config.toml","recovery_pending":false}
```

Before signalling stop, the helper writes `state.json` atomically with the same
fields and `ready:false`. If this write fails, the daemon stays up. Keep this file
even on timeout, installer exit, helper death or failure to write `ready.json`.
**Only a live helper and its successful ready.json authorize changing files.**
Once ready, run `display2mqtt-ui.exe --quit` a second time during the hold, before
touching the programs. This catches a sign-in launch that raced the first quit.
The launcher checks maintenance before spawning the tray and the tray must check
again after taking its own lock and publishing its PID. A quiet launch exits silently
if maintenance is active or cannot be checked. A manual launch allows inspection
but disables display, daemon and sign-in changes until the check succeeds and
maintenance is over. Preserve a running answer from either quit.

A stopped daemon gives false and null. A running daemon without a current path causes
`status_unavailable`. Retry after startup recovery finishes. The helper reserves restart,
waits up to 30 seconds for the display mutex and both timed-test guards to leave, then
blocks new starts and allows 30 seconds for the ordinary graceful stop. A competing
installer or restart gets `restart_busy`, a busy desktop gets `busy` (both exit 9).
Stop failure or timeout never authorizes replacement. A stop already requested may
still complete. After a failure, wait for the helper to exit and check daemon status.
If `state.json` says `running:true` and the daemon has stopped, use the saved
`config_path` to start it again once the installed programs are intact. Keep the
record until the stop has settled and restart is confirmed. Never restart a
previously stopped daemon or start a duplicate.

Only proceed while this helper is alive and ready. During maintenance, new display
changes (including emergency extension) and daemon starts exit 9. Sign-in skips are
logged. The helper never changes displays or edits recovery records during an update.
An unfinished or damaged journal or unpublished acceptance sets `recovery_pending`.
Keep the state for ordinary recovery at the next start.

After replacement, create the empty file
`release`, wait for helper exit and restart only what was running, using the reported
configuration. On release the final command result has `ready:false`. Installer exit
also ends the hold. A suspended observer with an open maintenance event handle
can delay new starts until it closes the handle or exits.
After helper death or reboot, old signals mean nothing. Stop file
replacement immediately on helper loss and repair any partial installation before
starting the programs. A crash after stopping a daemon can leave it stopped.

### Optional removal during a hold

Before requesting permission, run `config remove-discovery --dry-run` with the
intended `--config PATH`. It reads only the configuration and returns the host,
port, discovery topic and the same opaque `revision` as `config read`, without
connecting or reading credentials. Show the destination to the user and retain
the revision for that confirmation. The preview does not check the discovery cache.
Actual removal requires a valid record whose acknowledged topic, host and port match
the confirmed destination. A pending intent alone cannot authorize this command.

After readiness, the installer passes the preview's exact token with
`config remove-discovery --revision TOKEN` and the same configuration path,
before clearing credentials or deleting settings. The command checks the revision
and reads the destination from the same copy of the file. A changed or missing file
gives `config_changed` (exit 3) before connecting. Preview again and ask the user
to confirm the new destination. Omitting `--revision` permits a manual request
using the current settings without this check.

The command uses the current topic
even if discovery is now disabled. A running daemon gives `daemon_running` (exit 9).
If `entities.json` is missing, `discovery_unknown` means there is no record of
publication. In Home Assistant, go to Settings > Devices & services > Devices,
open the device and choose Delete from the Device info menu. A retained discovery
message can recreate it. A different recorded topic gives `topic_changed` and
an unreadable record gives `discovery_unavailable`. Missing or different broker host or port
gives `broker_changed` (exit 1). Follow the [manual steps](#moving-discovery). These failures leave the
cache untouched and make no broker connection.

With a matching record the command opens a separate clean connection without
a Will or subscriptions, sends one empty retained QoS 1 publication and waits
up to 15 seconds overall for its matching PUBACK. The cache stays unchanged.

```json
{"schema_version":1,"exit_code":0,"acknowledged":true,"host":"broker.example","port":8883,"topic":"homeassistant/device/display2mqtt_desktop/config"}
```

`acknowledged:true` confirms receipt only. [MQTT 3.1.1 section 3.3.5](https://docs.oasis-open.org/mqtt/mqtt/v3.1.1/os/mqtt-v3.1.1-os.html)
allows a broker to acknowledge a publication it denies. Neither publish permission,
deletion of the retained message nor removal from Home Assistant is proven.
Check the device in Home Assistant. On failure assume the device stays. A lost
acknowledgement can leave the broker outcome uncertain.

With permission, use `config clear-password --device-id desktop` for the intended
device, including an old ID. Without the option the configured ID is used.

### Remove settings and state

Only after explicit confirmation, while the same helper is ready, create an empty
`remove-data` file in the session directory. This is a one-shot request to the
holder. Wait for its atomic `removed.json` reply before creating `release`.
For a full uninstall, quit the tray, take the hold, quit the tray again,
request discovery removal, clear the password, remove data and release.
Leave out any steps the user declines. Preserve settings
and credentials needed for a retry if broker removal fails.

```json
{"schema_version":1,"exit_code":0,"removed":7}
```

The count covers files actually deleted. Missing files are harmless. The holder
refuses with `recovery_pending` before deleting anything if recovery was pending
at readiness or is pending now. Start normally to settle recovery. A link,
unexpected directory or I/O error can cause `remove_failed`. Removal is not
transactional. If interrupted, inspect the remaining files before retrying.

Only the default `config.toml`, its `.bak` and canonical positive numbered
backups, and the following state files qualify. They are `journal.json`, `known-good.json`,
`daemon-status.json`, `entities.json`, `ui.json`, `ui.show`, `ui-panic.log`, `daemon.log`,
`daemon.log.1` and `watchdog.log`. The holder also removes `ui.pid` and leftover `ui-<digits>.pid`,
`ui-<digits>.quit`, `ui-<digits>.busy` and `ui-<digits>.tmp` in the state directory.
Each name must match exactly, with one or more ASCII digits.
The holder checks for links and reparse points, never recurses
and leaves directories, lock files, custom configurations, staging files,
quarantined records and other files in place. Keep other writers closed while
removing files from these user-owned directories.

After release and helper exit, the uninstaller deletes the application's known
lock files, including the tray's `ui.lock` and `ui.show.lock`, only once all programs
have exited and the locks are free. Never unlink an active lock or use a wildcard
to delete unrelated files.
