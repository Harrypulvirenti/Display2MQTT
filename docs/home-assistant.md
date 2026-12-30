# Home Assistant examples

[Connect the PC](guide.md#connect-home-assistant) first. You can already
choose a layout from the device page. These examples add shortcuts.
They follow the Home Assistant documentation and still need a live test.

## Find your controls

Open Settings → Devices & services → MQTT and find your PC.
Open each control's settings to find its entity ID, the name Home Assistant
uses in automations. Replace these examples everywhere below.

- `select.gaming_pc_profile` lets you choose an allowed profile.
  It's absent if you haven't allowed any profiles.
- `sensor.gaming_pc_current_profile` reports the layout Windows is using.
  It can show a private layout or an unknown value.

Here `gaming` uses DisplayPort alone and `kvm` uses HDMI alone.
Replace them with your exact profile names, including capital letters.
Try each at the PC first. Home Assistant changes have no return timer.
Keep [recovery](recovery.md) open on your phone.

## Add a dashboard button

Add a button card. Open its code editor and paste this example.

```yaml
type: button
name: Use DisplayPort
icon: mdi:monitor
entity: select.gaming_pc_profile
tap_action:
  action: perform-action
  perform_action: select.select_option
  target:
    entity_id: select.gaming_pc_profile
  data:
    option: "gaming"
```

Tap the button. Check the current profile on the device page and look
at the monitor. The app can only report what Windows is sending.

[Button card](https://www.home-assistant.io/dashboards/button/) ·
[Dashboard actions](https://www.home-assistant.io/dashboards/actions/) ·
[Select option](https://www.home-assistant.io/actions/select.select_option/)

## Switch layouts on a schedule

This requests DisplayPort at 8 am only if the current profile is `kvm`.
It cannot tell who's using the monitor. Choose a suitable time before
enabling it. In a new automation, open the YAML editor and use this example.

```yaml
alias: Use DisplayPort in the morning
description: Switch from the KVM layout to the direct cable.
triggers:
  - trigger: time
    at: "08:00:00"
conditions:
  - condition: state
    entity_id: sensor.gaming_pc_current_profile
    state: "kvm"
actions:
  - action: select.select_option
    target:
      entity_id: select.gaming_pc_profile
    data:
      option: "gaming"
mode: single
```

[Automation format](https://www.home-assistant.io/docs/automation/yaml/) ·
[Time trigger](https://www.home-assistant.io/triggers/time/) ·
[State condition](https://www.home-assistant.io/conditions/state/) ·
[Actions](https://www.home-assistant.io/docs/automation/action/)

## Use two buttons with a KVM

Check [the cables](guide.md#use-a-kvm-switch). This example needs a KVM
that keeps HDMI visible to Windows while the other computer is selected.
Use the dashboard on your phone. Both buttons change Windows outputs.
You operate the KVM by hand.

Add a [horizontal stack card](https://www.home-assistant.io/dashboards/horizontal-stack/)
and paste this into its code editor.

```yaml
type: horizontal-stack
cards:
  - type: button
    name: Use the KVM
    icon: mdi:monitor
    entity: select.gaming_pc_profile
    tap_action:
      action: perform-action
      perform_action: select.select_option
      target:
        entity_id: select.gaming_pc_profile
      data:
        option: "kvm"
  - type: button
    name: Use DisplayPort
    icon: mdi:monitor
    entity: select.gaming_pc_profile
    tap_action:
      action: perform-action
      perform_action: select.select_option
      target:
        entity_id: select.gaming_pc_profile
      data:
        option: "gaming"
```

### Go to the other computer

1. Wake the other computer and select it on the KVM.
2. Tap *Use the KVM* on your phone. Check that the current profile changes to `kvm`.
3. If necessary, select HDMI on the monitor.

### Return to the Windows PC

1. Tap *Use DisplayPort* on your phone.
2. Wait until the current profile shows `gaming`. If it doesn't change,
   [check the connection](guide.md#check-the-connection) before continuing.
3. Switch the KVM back to the PC. Select DisplayPort on the monitor if needed.

This order worked in an earlier prototype. The [application test](hardware-validation.md)
restored both outputs before switching the KVM back. The monitor stayed on HDMI.

## Remove an old device

If the PC appears twice after a change, check which device is still updating.
Keep the old broker permissions until cleanup finishes. See [discovery cleanup](cli.md#moving-discovery)
before removing anything. A saved announcement can bring an old device back.

For details see [the MQTT contract](mqtt.md#home-assistant-discovery),
[device discovery](https://www.home-assistant.io/integrations/mqtt/#device-discovery-payload)
and [MQTT Select](https://www.home-assistant.io/integrations/select.mqtt/).
