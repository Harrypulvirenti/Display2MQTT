# MQTT contract, schema version 1

The contract between Display2MQTT and anything that talks to it. The code, this page and the fixtures in
`crates/mqtt/tests/fixtures/` change together. Adding a field keeps the version. Removing or changing one
raises `schema_version`.

## Topics

`<base>` is `<topic_prefix>/<device_id>`, by default `display2mqtt/<device_id>`. The prefix is one or more
levels of `[a-z0-9_-]`, the device id is one level of `[a-z0-9_-]`, 1 to 64 characters.

| Topic | Direction | QoS | Retained | Content |
|---|---|---|---|---|
| `<base>/availability` | out | 1 | yes | `online` or `offline`; `offline` is also the Last Will |
| `<base>/state` | out | 1 | yes | the verified display state |
| `<base>/diagnostics` | out | 1 | yes | version, session, MQTT permissions, discovery, last transition and last error |
| `<base>/result` | out | 1 | no | one answer per command, subject to the overload rules below |
| `<base>/command` | in | 1 | no | JSON command |
| `<base>/profile/set` | in | 1 | no | a profile name as plain text, for simple clients |
| `<discovery_prefix>/device/display2mqtt_<device_id>/config` | out | 1 | yes | Home Assistant discovery |
| `<discovery_prefix>/status` (configurable) | in | 1 | n/a | Home Assistant's birth message; must differ from every other topic here |

Two installations with one device id would fight over the client id and disconnect each other, so the device
id must be unique on a broker. The client id is `display2mqtt-<device_id>`.

## State

```json
{
  "schema_version": 1,
  "device_id": "gaming-pc",
  "profile": "gaming",
  "transitioning": false,
  "active_display_count": 1,
  "primary_display": "direct_dp",
  "displays": [
    {
      "id": "direct_dp", "technology": "displayport", "available": true, "active": true, "primary": true,
      "width": 3440, "height": 1440, "refresh_hz": 144.0, "refresh": "144/1", "hdr_enabled": false
    },
    {
      "id": "kvm_hdmi", "technology": "hdmi", "available": true, "active": false, "primary": false,
      "width": null, "height": null, "refresh_hz": null, "refresh": null, "hdr_enabled": null
    }
  ],
  "unknown_active_displays": 0,
  "last_request_id": "a1b2",
  "ts": 1767225600000
}
```

- Every value comes from reading Windows, never from the request. The state describes Windows, not which
  input the monitor shows.
- `profile` is the one configured profile that matches the actual state, or `null` when none does. If several
  match, the last one applied wins, otherwise the first by name.
- `displays` lists the configured aliases, in configuration order. Other active outputs are only counted.
- `null` means unknown or not applicable. `refresh` is the exact rational, `refresh_hz` is rounded to three
  decimals.
- `ts` is epoch milliseconds. A new state is published when anything but `ts` changes, and after each connect.

## Commands

```json
{ "action": "apply", "profile": "gaming", "request_id": "a1b2", "issued_at": 1767225600000 }
{ "action": "status", "request_id": "a1b3" }
{ "action": "restore", "request_id": "a1b4" }
```

| Field | Rule |
|---|---|
| `action` | `apply`, `status` or `restore`. `restore` only if `allow_restore = true` |
| `profile` | required for `apply`: a configured profile with `unattended = true` |
| `request_id` | required, 1 to 64 characters of `[A-Za-z0-9._:-]` |
| `issued_at` | optional, epoch milliseconds. Older than `max_command_age_s` (30): rejected as `stale` |

A payload over 1024 bytes, invalid UTF-8, invalid JSON, or an unknown field is rejected. `profile/set` takes
the profile name only (at most 64 bytes) and gets a generated `request_id`.

**Old commands never run.** `issued_at` is checked on receipt and again when a waiting command is about to start; one
that expired while waiting gets `stale`. So does one issued more than 2 seconds before the agent came online;
the margin allows for clocks that differ a little. The broker never delivers what was published while the agent was away; only a
sender that repeats a command itself, within those 2 seconds, can still get it run, and that is accepted. The client connects with a clean session, so the broker queues nothing while it is
away. A message with the retained flag is rejected (`retained_command`). Connecting, reconnecting or a Home
Assistant restart never changes a display.

**Order and repetition**, in this order:

1. A `request_id` seen in the last 10 minutes of elapsed time, whatever the wall clock does (up to 256 are remembered), is not run again. If its result is
   known, that result is published again subject to the overload rules below. If it is still waiting or running,
   nothing is sent until it ends. When the history fills, the agent keeps live requests and gives priority to
   transitions that ran over status requests and commands that never started.
2. One transition runs at a time, and at most one waits. A newer `apply` or `restore` replaces the waiting
   one, whose result is `superseded`. The running one is never interrupted. The last request wins.
3. `status` does not queue. A remembered ID returns its original result without reading Windows again.
   A new status request never displaces a transition that ran. If all 256 entries belong to live requests
   or transitions that ran, the agent replies with `busy` even during a transition. It does not read the
   displays, spend a read allowance or remember the ID. The client can retry that ID when space opens.
   During a transition, an admitted request uses the last verified state. Otherwise the agent allows two immediate
   reads and restores one allowance per second of elapsed time, up to two. A failed read consumes an allowance.
   Over the limit the agent rejects the request with `busy`. It does not remember that ID, so the client can
   retry it. A changed `state` is published before success. If Windows cannot be read or the displays cannot
   be matched, the result is `internal` with a null `actual_profile`. An old state never counts as a successful read.
4. A request for the state Windows is already in succeeds with `"changed": false` and touches nothing.

`restore` returns to the last committed configuration (`known-good`), not to the state before the last transition: a message
must lead to a layout someone accepted. If Windows is already in it, the result has `"changed": false`.

## Result

```json
{
  "schema_version": 1,
  "request_id": "a1b2",
  "action": "apply",
  "success": true,
  "changed": true,
  "requested_profile": "gaming",
  "actual_profile": "gaming",
  "duration_ms": 223,
  "error": null,
  "ts": 1767225600223
}
```

On failure, `error` is `{ "code": "...", "message": "..." }`. The message is for people and may change; the
codes are part of the contract:

| Code | Meaning |
|---|---|
| `invalid_command`, `payload_too_large`, `retained_command`, `stale` | rejected before anything ran |
| `unknown_profile`, `profile_not_allowed`, `action_not_allowed` | not configured, or not approved for MQTT |
| `superseded` | a newer request took its place |
| `cancelled` | it was still waiting when the connection was lost or the agent stopped; it never ran |
| `display_missing`, `display_ambiguous`, `unexpected_display` | the hardware does not match the profile |
| `session_unavailable` | no interactive console session, or Windows denied access |
| `validation_failed` | Windows refused the configuration; nothing changed |
| `rolled_back` | the change failed and the previous state was restored |
| `recovery_failed` | the change and the restore failed |
| `busy` | another process held the display lock for too long, a timed test is running at the PC, or `status` has no read allowance or no room in request history |
| `internal` | anything else |

`success` is published after the read-back matches, and after the new `state`: a subscriber that sees a
success already has the state it refers to. A rejected message without a usable `request_id` or `action`
gets a result with `null` for that field.

## Diagnostics

```json
{
  "schema_version": 1, "version": "0.1.0", "session": "console",
  "profiles": ["gaming", "Desk"], "allow_restore": false, "discovery": true,
  "last_transition_ms": 223, "last_error": null, "last_error_ts": null, "ts": 1767225600223
}
```

`session` is `console`, `remote`, `disconnected` or `unknown`. `last_error` is a code from the table above.

- `profiles` lists the names accepted by MQTT `apply` (`unattended = true`) in configuration order.
  It is `[]` when no profiles are approved. At most 128 profiles can be approved, even before a broker
  is configured. Set `unattended = false` on any others. Local-only profiles have no count limit.
- `allow_restore` is true when MQTT `restore` is allowed.
- `discovery` is true when this PC announces itself through MQTT discovery.

Restart the daemon after changing settings. It publishes the new values on connection, even with discovery disabled.
There are no device paths, user names, broker addresses or serial numbers.

## Connection

- MQTT 3.1.1, clean session, keep-alive 30 s.
- On connect, subscribe, then publish discovery (if enabled), state, diagnostics and `online`, in that order.
  Old discovery topics wait until the broker acknowledges `online` and the publish queue is empty.
- On a clean stop: `offline`, then disconnect. Otherwise the broker sends the Last Will.
- Reconnect after 1 s, doubling to 60 s, each wait multiplied by a random factor from 0.5 to 1. The delay
  resets after a connection has lasted 60 s.
- `online` is sent only after a `state` verified in this run. Until the first successful read the agent stays connected, reports
  `internal` in diagnostics, tries again and ignores commands. A finished transition is taken into account before that `state`.
- A clean stop while connecting may simply close if `online` was never sent on this connection and the broker has not
  accepted it; once accepted, it sends `offline` and disconnects.
- A lost connection cancels the waiting command. The running one finishes, and the agent reconnects meanwhile.
- The next command starts only after the broker has confirmed the previous result.
- A failed read of the displays never drops the connection: the last verified state stands and diagnostics reports `internal`.
- The broker's delivery confirmation means received, not executed. Only `result` tells what happened.
- When 48 or more publications await confirmation, the agent reserves space for state, diagnostics,
  availability and the original results of commands that ran. It may omit rejections, repeated replies
  and `superseded` results. It ignores new `status` requests without reading displays or remembering
  their IDs. Treat a missing reply as a timeout. Retry with the same ID while it is within the repetition
  limits above. Periodic refreshes and Home Assistant birth announcements wait for capacity.
- Results that could not be sent are dropped at disconnect; the state published on reconnect is the truth.
- TLS uses the system's trust store and always verifies the certificate and host name. An extra CA file can
  be given. There is no option to turn verification off. A password over an unencrypted connection to a host
  that is not local gives a warning.

## Credentials

With a username configured, run `display2mqtt config set-password` to store the password in
Windows Credential Manager under `Display2MQTT/MQTT/<device_id>` for this user on this PC.
Changing the ID leaves the old entry in place. Use `config clear-password` with the old ID to remove it.
The daemon reads the password at startup. A nonempty `DISPLAY2MQTT_MQTT_PASSWORD` overrides it
for development. Never put the password in arguments or `config.toml`.
The app wipes its input and storage buffers but cannot guarantee erasure of the process environment
or copies held by the MQTT client after handover.

Recommended broker access list (Mosquitto):

```text
user gaming-pc
topic write display2mqtt/gaming-pc/availability
topic write display2mqtt/gaming-pc/state
topic write display2mqtt/gaming-pc/diagnostics
topic write display2mqtt/gaming-pc/result
topic read  display2mqtt/gaming-pc/command
topic read  display2mqtt/gaming-pc/profile/set
topic write homeassistant/device/display2mqtt_gaming-pc/config
topic read  homeassistant/status
```

Whoever may write to `command` or `profile/set` can switch these displays. Give that right only to Home
Assistant.

## Home Assistant discovery

One [device discovery](https://www.home-assistant.io/integrations/mqtt/#device-discovery-payload) message.
It is retained, because a PC is often off when Home Assistant restarts and its entities should then show as
unavailable instead of disappearing. When the birth message `online` arrives, discovery and state are
published again after a random delay of up to 5 s.

`unique_id` is `display2mqtt:<device_id>:<key>` and never changes between versions. The colon cannot appear in a device
id or an alias, so two installations can never produce the same id. Component ids equal the
keys. Every entity uses the availability topic. Nothing is optimistic.

| Key | Entity | Category | Default |
|---|---|---|---|
| `profile` | select: approved profiles; absent when there are none. State from `state`, command to `profile/set` | | on |
| `refresh` | button: `status` command | diagnostic | on |
| `restore` | button, only if `allow_restore` | config | on |
| `current_profile` | sensor, `unknown` when no profile matches | | on |
| `active_displays`, `primary_display`, `resolution`, `refresh_rate` | sensors | | on |
| `transition_ms`, `version`, `last_error` | sensors | diagnostic | off, except `last_error` |
| `<alias>_active` | binary sensor | | on |
| `<alias>_available`, `_primary`, `_resolution`, `_refresh_rate`, `_technology`, `_hdr` | sensors | diagnostic | off |

The buttons send a JSON command. A Home Assistant button can render a template, so each press gets its own
`request_id`.

**Removing entities.** The last published component list is kept in the state folder. When a component is
gone, the message is first published with that component reduced to its `platform`, then without it, as Home
Assistant documents. Only the final acknowledgment advances the component list. The daemon
rejects a cache with more than 2,048 components. If adding removed components would exceed the
1 MiB outgoing packet limit, it logs a warning and sends only the current configuration. Stale
entities may then need manual removal.

### Moving or disabling discovery

After a device ID or discovery prefix change, or when discovery is disabled, the daemon sends an
empty retained QoS 1 message to each obsolete device discovery topic. This is how
[Home Assistant removes a device's components](https://www.home-assistant.io/integrations/mqtt/#device-discovery-payload).
The device disappears when nothing else references it. State, diagnostics and availability are left
alone. They do not announce devices and may still be in use, especially after a discovery prefix change.

The daemon uses the normal connection after startup, one topic at a time, while idle. Commands
continue to follow the usual rules. A disconnect or missing PUBACK during cleanup triggers normal
reconnection. Cleanup then waits for the next daemon start, even on a Home Assistant birth message.
A broker that refuses the old topic cannot cause a reconnect loop. Keep write access to the old
discovery topic until cleanup completes. [MQTT 3.1.1 §3.3.5](https://docs.oasis-open.org/mqtt/mqtt/v3.1.1/os/mqtt-v3.1.1-os.html)
allows an acknowledgment even when the broker denies a publish.

The daemon trusts the private `entities.json` file like the settings. Protect both from other
writers. The daemon checks the topic format and exact configured host and port. It cannot verify
ownership of another installation's valid topic on that broker.

Before publishing on a new topic, the daemon records the intended topic in `intent`. A crash can
leave that entry even if the message never reached the broker. The next start treats it as an old
topic if discovery moved or was turned off. Clearing an unpublished topic is harmless. If the
intent cannot be stored, the daemon still publishes and logs manual cleanup advice once.
If the final acknowledgment also cannot be saved, a later start can miss that device.

Settings edits alone add no topics. Returning to a topic protects it from cleanup. The daemon keeps up to eight distinct
old topics, oldest first, and drops the oldest on overflow. A topic stays pending until its PUBACK
is recorded locally. A crash or failed write in between can repeat the empty message.

For a missing broker identity, changed broker, invalid or dropped topic, [remove the old device
manually](cli.md#moving-discovery). For uninstall, `display2mqtt config remove-discovery` targets
only the configured discovery topic with a matching saved broker and topic.
