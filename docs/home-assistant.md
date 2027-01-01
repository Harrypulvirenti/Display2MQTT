# Display2MQTT in Home Assistant

The recommended integration gives you a button for each layout you choose.
It waits for the PC to report what happened. *This integration has not yet
been tested on a real Home Assistant.* You need Home Assistant 2026.12 or
later, its [MQTT integration](https://www.home-assistant.io/integrations/mqtt/)
and an up-to-date copy of Display2MQTT on the PC.

## Give the PC its own Mosquitto login

These steps use the [Mosquitto broker app](https://github.com/home-assistant/app-mosquitto/blob/main/mosquitto/DOCS.md).
If you already use it, keep your existing users and settings.

1. In Home Assistant, open *Settings → Apps → Mosquitto broker*. If it is
   missing, choose *Install app*, find *Mosquitto broker* and install it.
2. Open *Configuration*. Under `logins`, add a local login just for this PC.
   Use a name such as `gaming-pc` and a long, unique password. Save it in
   your password manager. The names `homeassistant` and `addons` are reserved.
3. Save and restart the app, or start it if this is the first time.
   Wait a couple of minutes and check its log for errors.
4. If MQTT is new to Home Assistant, go to *Settings → Devices & services →
   Integrations* and set up the discovered MQTT broker.

A separate login lets you change the PC password without changing the others.
By itself it does not limit which messages a login can send.

### Find Home Assistant’s own login

1. Open *Settings → Devices & services → MQTT*. Find the broker entry.
2. Open the three-dot menu beside that entry and choose *Reconfigure*.
3. Read *Username* and close the window without saving. Keep that name
   handy for the access list. Home Assistant can use a different login
   from both `homeassistant` and `addons`. See [MQTT broker settings](https://www.home-assistant.io/integrations/mqtt/).

### Optional access list

*Read this before changing anything.* When the broker enforces an access
list, every other login needs rules in that file too, including Home
Assistant’s own login. Devices and services without the right rules will
stop working. Keep a copy of the current settings and files.

> [Users of the Mosquitto broker app report](https://github.com/home-assistant/app-mosquitto/issues/5)
> that some 7.x versions, including 7.1.0, ignore the access list even when
> the log says it loaded. The report was still open on 30 December 2026.
> With an affected version, anyone with a login on that broker can switch
> the layouts you allowed. Consider who has access before choosing layouts.
> The app also accepts Home Assistant user accounts.

1. Open the Home Assistant `share` folder, for example through a network
   share (SMB). Create the `mosquitto` folder inside it if needed. If you
   already use a custom folder or access list, update those files instead
   of replacing them.
2. In that folder, create a plain text file named `accesscontrollist` with
   no extension. Start with the two accounts required by the app. Add the
   [PC rules](mqtt.md#credentials) below them. Replace the first `gaming-pc`
   with the PC login and the rest with the device ID. If you changed the
   topic prefix, change it here too.

```text
user homeassistant
topic readwrite #

user addons
topic readwrite #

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

3. If the *Username* you found above is different from both built-in
   accounts, add a separate `user` line with that exact name and put
   `topic readwrite #` on the next line for Home Assistant. Add a `user`
   line and the topics each remaining login needs. Keep the
   PC’s two control topics (`command` and `profile/set`) read-only for the
   PC. Avoid giving other devices permission to write to them.
4. In the same folder, create `acl.conf` with this single line for the
   default folder.

```text
acl_file /share/mosquitto/accesscontrollist
```

5. In the app’s *Configuration*, set `customize` to use these settings.
   Save, restart the app and check that all your devices still work.

```yaml
customize:
  active: true
  folder: mosquitto
```

To go back, restore your saved files and settings and restart the app.
If you started with custom settings off, set `customize.active` back to
`false`. If you already used other custom files, keep them enabled and
undo only the access list changes.

## Choose how the PC connects

Display2MQTT turns on **Encrypt connection** for a new connection.
The Mosquitto app needs a certificate and its matching key to offer
encryption. Choose the settings for your broker before entering the PC
password.

- *With a certificate*, follow the [Mosquitto app’s certificate instructions](https://github.com/home-assistant/app-mosquitto/blob/main/mosquitto/DOCS.md#option-certfile).
  Use a broker address that matches the certificate and make sure Windows
  trusts it. Leave **Encrypt connection** on. The usual **Port** is `8883`.
- *Without a certificate*, only use this option on a home network you
  trust. Anyone who can watch the traffic can read your password and commands.
  The usual unencrypted **Port** is `1883`.

### If you choose to connect without encryption

Only follow these steps if you know the broker has no certificate.
A failed test can have other causes.

1. On the connection screen, leave the suggested **Port** untouched.
   Enter **Broker address**, **Device name** and **User name**, choose
   **Add password**, enter the PC login password and choose **Test connection**.
2. After an encrypted test fails, the window offers **Try without encryption**.
   Read the warning before choosing it. This turns encryption off and
   automatically runs the test again. The default port changes to `1883`.
   You cannot turn off **Encrypt connection** directly.
3. If you typed a port yourself, the window keeps it. Check **Port**.
   If necessary, change it to `1883`, enter the password again and choose
   **Test connection**. Look for *Broker connection accepted* before saving.
   The test does not check whether messages reach Home Assistant or the PC.

## Prepare the PC

1. Try each layout at the PC. Keep [recovery instructions](recovery.md)
   on your phone. Remote changes have no return timer.
2. [Connect the PC](guide.md#connect-home-assistant) to the same broker
   using its own login. Allow only the layouts you tested.
3. In Display2MQTT open *Home Assistant*, turn off *Show this PC in Home
   Assistant* and choose *Save changes* before adding the integration.
   Leave MQTT connected.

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
   You can also enter the ID while the PC is listed as discovered.
   Confirm once. Home Assistant adds the PC when it receives an online
   announcement and compatible diagnostics with discovery off. It also
   asks for status. If the PC refuses or no reply arrives within five
   seconds, setup finishes with a [warning](#troubleshoot-setup).
   Resolve it before using layout buttons or automations.
4. All layouts already allowed on the PC appear immediately. Names like
   `unknown` get a label such as `unknown (layout)` so you can tell them
   apart from Home Assistant’s status messages. If none are allowed, setup
   still finishes. Allow a layout in Display2MQTT and choose *Configure*
   in Home Assistant to show it. Use *Configure* to
   add layouts allowed later, hide layouts or give them distinct names.
   If you withdraw approval on the PC, the button becomes unavailable
   and keeps its name for when the layout returns.
5. Open the PC under *Display2MQTT*. Try a button and check the picture.
   *Layout* shows *Unknown* if Windows uses a layout outside your choices.
   Each display shows whether Windows uses it. *Last error* shows the
   [error code](mqtt.md#result) when there is one. *Restore*, if allowed
   on the PC, asks for the last saved good layout.

A new button name keeps the same entity ID. Changing the PC's device ID
or topic prefix creates a different device. Add it again, update your
automations and remove the old entry. If a command times out, check the
current layout before trying again.

### Troubleshoot setup

If setup stops, use the exact topics in the message. For example, for
device ID `desk` and prefix `display2mqtt`, look for `online` on
`display2mqtt/desk/availability` and current settings on
`display2mqtt/desk/diagnostics`. If neither arrives, compare the ID, prefix
and broker on both sides. If one is missing, check delivery on that topic.
If the last message says `offline`, start Display2MQTT on the PC. If Home
Assistant lost MQTT, reconnect it and retry. Follow any instructions to
update the PC or disable *Show this PC in Home Assistant*.

If setup finishes with a warning, keep the entry. The broker may have
saved an old announcement. Check that the PC is running.

- Clock difference (`stale`) — The PC considered the request too old.
  Synchronize both clocks. A PC clock a minute ahead can cause this.
- Other refusal — Look up the [code](mqtt.md#result) reported by the PC.
- No reply — Check delivery from Home Assistant to the PC on
  `display2mqtt/desk/command` and back on `display2mqtt/desk/result`.
  A successful *Test connection* alone cannot confirm either direction.

If no layouts were allowed, resolve the warning first, then allow a tested
layout on the PC and choose *Configure* in Home Assistant.

## Switch computers with a KVM

[Check the cables](guide.md#use-a-kvm-switch) first. The KVM must keep HDMI
visible to Windows while the other computer is selected. Test two layouts,
one with HDMI alone and one with DisplayPort alone. Display2MQTT changes
Windows outputs. It cannot change the monitor’s input or operate the KVM.

### If Home Assistant can operate the KVM

Create two [scripts](https://www.home-assistant.io/integrations/script/)
under *Settings → Automations & scenes → Scripts*. Open the YAML editor
for each script and paste one example. Replace the KVM control and its
option names with yours. Find the entity IDs of the two layout buttons in
their settings and replace `button.desk_kvm` (HDMI alone) and
`button.desk_direct` (DisplayPort alone). Replace `select.desk_layout` with
the PC’s Layout control and `Direct` with the exact DisplayPort-only name
shown there. Run one script at a time.

Wake the laptop first. The first script selects it on the KVM and waits
for the KVM to confirm before asking Windows to use HDMI alone. If the
KVM does not confirm within ten seconds, the script stops.

```yaml
alias: Use the laptop
sequence:
  - action: select.select_option
    target:
      entity_id: select.kvm_computer
    data:
      option: "Laptop"
  - wait_template: "{{ is_state('select.kvm_computer', 'Laptop') }}"
    timeout: "00:00:10"
    continue_on_timeout: false
  - action: button.press
    target:
      entity_id: button.desk_kvm
```

On the way back, the second script waits for the PC to confirm DisplayPort
alone before switching the KVM back. If the button action fails or Layout
does not show the expected name within ten seconds of the reply, the
script stops. Check the picture before trying again.

```yaml
alias: Return to the Windows PC
sequence:
  - action: button.press
    target:
      entity_id: button.desk_direct
  - wait_template: "{{ is_state('select.desk_layout', 'Direct') }}"
    timeout: "00:00:10"
    continue_on_timeout: false
  - action: select.select_option
    target:
      entity_id: select.kvm_computer
    data:
      option: "Desktop"
```

### If you operate the KVM by hand

Use the two layout buttons on the PC’s device page from your phone.

1. Wake the other computer and select it on the KVM. Then press the HDMI-only
   button. Choose HDMI on the monitor if necessary.
2. To return, press the DisplayPort-only button first. Wait until *Layout*
   confirms it. Then switch the KVM back to the PC and choose DisplayPort
   on the monitor if necessary.

This [order worked in a prototype](hardware-validation.md). Restoring both
outputs before switching back left the monitor on HDMI in an application test.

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
