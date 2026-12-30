# 0009: A Home Assistant integration in this repository

2026-12-30 · Accepted. The maintainer asked for a dedicated integration with its own settings, in the same
repository, optional but recommended.

## Decision

An integration named `display2mqtt` lives in `custom_components/display2mqtt/`, with `hacs.json` at the root.
It uses Home Assistant's own MQTT integration and the [MQTT contract](../mqtt.md). It adds no network
listener, no polling and no Python requirement. Display switching, checks and recovery stay on Windows.

**What the PC tells it.** `diagnostics` gains three fields. This is an addition, so `schema_version` stays 1.

| Field | Meaning |
|---|---|
| `profiles` | names of the profiles approved for MQTT, in configuration order, possibly empty |
| `allow_restore` | whether the `restore` command is accepted |
| `discovery` | whether this PC announces itself through MQTT discovery |

**Setup.** The manifest names `display2mqtt/+/diagnostics`, so Home Assistant offers a PC it hears. A person
can also enter the device id and topic prefix. The person always confirms. The device id and topic prefix
identify an entry. The flow refuses with a clear reason when:

- the PC does not answer, or its messages lack the new fields (update Display2MQTT on the PC first)
- `schema_version` is not 1
- `discovery` is true: turn off **Show this PC in Home Assistant** in Display2MQTT. A PC uses one way or the other

**Initial layouts.** When a person adds a PC, save all layouts approved at confirmation as the initial
selection. They appear immediately under their profile names. Names that would read as `unknown` or
`unavailable` get distinct labels such as `unknown (layout)`. The profile name still identifies the button
and the command. An empty list also completes setup. The last step then explains how to allow a layout
in Display2MQTT and show it in Home Assistant.

**Configure.** Choose which approved layouts to show and an optional friendly name for each. The choice can
only narrow what the PC allows. A layout the PC no longer approves becomes unavailable and keeps its settings.
Layouts first approved after setup appear only when someone chooses them. A reload never resets the selection.

**Entities.** One device per PC.

| Entity | Notes |
|---|---|
| Layout, a select | the chosen layouts by friendly name, `unknown` when the current layout is not one of them |
| one button per chosen layout | its identity is the profile name, so a new friendly name never breaks an automation |
| Restore, a button | only when `allow_restore` is true |
| one connectivity-style binary sensor per display | whether Windows uses that display |
| Last error, a diagnostic sensor | the code from the contract |

**Commands** go to `command` as JSON with a new `request_id` and `issued_at`, QoS 1, never retained. The action waits
for its `result` and fails with a readable reason when the PC refuses, rolls back or does not answer. It never
repeats a command and never assumes success. The state shown always comes from `state`.

**While it runs.** Entities follow `availability`. Malformed, oversized or unknown messages are ignored without
an exception and logged at most once until a good one arrives. If discovery is turned on later, a repair notice
names the setting. The two devices are never kept in step.

## Consequences

- MQTT discovery stays for people who do not want to install an integration. It gets no new features for this.
- One repository means one version: the integration's manifest carries the version of the program, and a check
  compares them. Before the first release, Home Assistant installs the default branch.
- Changing over from discovery creates new entities. Automations need the new ids once.
- The PC's MQTT login needs no new right. Only Home Assistant may write to `command`.
- Tests use Home Assistant's test package and a simulated broker. Only a run at home proves the whole path.
