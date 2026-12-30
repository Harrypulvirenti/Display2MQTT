# Display2MQTT in Home Assistant

The recommended integration gives you a button for each layout you choose.
It waits for the PC to report what happened. *This integration has not yet
been tested on a real Home Assistant.* You need Home Assistant 2026.12 or
later, its [MQTT integration](https://www.home-assistant.io/integrations/mqtt/)
and an up-to-date copy of Display2MQTT on the PC.

## Prepare the PC

1. Try each layout at the PC. Keep [recovery instructions](recovery.md)
   on your phone. Remote changes have no return timer.
2. Use a separate Mosquitto login for the PC. Ask the person who runs the
   broker to apply [this access list](mqtt.md#credentials), replacing
   `gaming-pc` with your own login on the user line and your device ID in
   the topics. Adjust the prefix if you changed it. Give only Home Assistant
   permission to write to `command` and `profile/set`.
3. [Connect the PC](guide.md#connect-home-assistant) to the same broker as
   Home Assistant. Allow only the layouts you tested. In Display2MQTT open
   *Home Assistant*, turn off *Show this PC in Home Assistant* and choose
   *Save changes* before adding the integration. Leave MQTT connected.

> *Check the access list before allowing remote changes.*
> [Users of the Mosquitto broker app report](https://github.com/home-assistant/app-mosquitto/issues/5)
> that some 7.x versions, including 7.1.0, ignore the access list even when
> the log says it loaded. The report was still open on 30 December 2026.
> Ask the broker administrator to check that the PC login cannot write to
> either command topic, using an isolated test setup. If they cannot confirm
> that restriction, leave remote control off.

### Changing over from MQTT discovery

Note which automations and dashboards use the old controls. Disable those
automations before turning off *Show this PC in Home Assistant*. Keep the
old permissions until the PC has removed its announcement. If the old device
stays under MQTT, see [discovery cleanup](cli.md#moving-discovery).
The new controls have different entity IDs. Replace the old IDs and test
each automation before enabling it again.

## Install and choose layouts

1. As an administrator, open *Settings → Marketplace → Add from link*.
   Connect GitHub if asked. Paste the following under *GitHub link*.
   Choose *Add* and select *Integration* if asked for a type.

   `https://github.com/Harrypulvirenti/Display2MQTT`

2. Open *Display2MQTT*, choose *Install* and follow any restart prompt.
   Until the first release, you get the repository's default branch.
   See [Marketplace help](https://www.home-assistant.io/integrations/marketplace/#custom-repositories).
3. Keep the PC on. Under *Settings → Devices & services*, open the
   discovered Display2MQTT PC and confirm it. If missing, choose *Add
   integration → Display2MQTT* and enter the device ID and topic prefix
   (normally `display2mqtt`). A saved announcement can outlive a PC.
   If setup fails, check the device ID, connection and PC version.
4. Choose *Configure* on the entry. Select layouts, give each a distinct
   name and save. Repeat this step to add newly approved layouts. If you
   withdraw approval on the PC, the button becomes unavailable and keeps
   its name for when the layout returns.
5. Open the PC under *Display2MQTT*. Try a button and check the picture.
   *Layout* shows *Unknown* if Windows uses a layout outside your choices.
   Each display shows whether Windows uses it. *Last error* shows the
   [error code](mqtt.md#result) when there is one. *Restore*, if allowed
   on the PC, asks for the last saved good layout.

A new button name keeps the same entity ID. Changing the PC's device ID
or topic prefix creates a different device. Add it again, update your
automations and remove the old entry. If a command times out, check the
current layout before trying again.

## Follow a KVM switch

This example needs a KVM that reports its selected computer to Home Assistant
and keeps HDMI visible to Windows. [Check the cables](guide.md#use-a-kvm-switch)
first. Display2MQTT cannot operate the KVM or select an input on the monitor.

Open the settings of each layout button to find its entity ID. Create an
automation, open its YAML editor and replace the example IDs and KVM states
with yours. When the KVM switches away, Windows uses the HDMI layout.
When it switches back, Windows uses the direct cable.

```yaml
alias: Follow the KVM
triggers:
  - trigger: state
    entity_id: select.kvm_computer
    from: "Desktop"
    to: "Laptop"
    id: laptop
  - trigger: state
    entity_id: select.kvm_computer
    from: "Laptop"
    to: "Desktop"
    id: desktop
actions:
  - choose:
      - conditions:
          - condition: trigger
            id: laptop
        sequence:
          - action: button.press
            target:
              entity_id: button.desk_kvm
      - conditions:
          - condition: trigger
            id: desktop
        sequence:
          - action: button.press
            target:
              entity_id: button.desk_direct
mode: single
```

Wait for the picture before switching again. If the KVM has no Home Assistant
control, press the layout buttons on your phone instead.

## Using MQTT discovery alone

The remaining examples use the original MQTT controls. For this option
leave *Show this PC in Home Assistant* on and skip the separate integration.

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
