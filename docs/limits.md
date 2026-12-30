# Limits and privacy

## What the PC can change

Display2MQTT is designed for the local Windows 11 x64 desktop.
It can switch active outputs, main screen, positions, resolutions and
refresh rates. Use the PC directly. Remote Desktop cannot switch layouts.

- The app cannot change a monitor's input, power or settings. It cannot
  see the picture or operate a KVM. See [the wiring example](guide.md#use-a-kvm-switch).
- If Windows cannot tell two connections apart, the app may refuse a
  switch. Moving a cable can change how Windows identifies it.
- A graphics driver can change how a picture fits the screen. Check the
  picture after a switch, even if Windows reports the expected layout.
- An active output can still leave you with a dark screen. Keep
  [recovery](recovery.md) handy.

## What leaves your PC

Local switching needs no network. The app has no telemetry, listening
port or automatic updater. With Home Assistant control on, the PC connects
to your MQTT broker. It can send profile and display names, active
connections, resolutions, refresh rates, version and error codes.
The broker can keep the last state and discovery details while the PC is off.
Choose names you are comfortable sharing.

## Who can switch your displays

Give the PC its own broker account. Use encryption to protect passwords
and commands in transit. Limit permission to send commands to Home Assistant.
Anyone who can send to the command topics can request allowed profiles.
These switches need no confirmation. The optional restore control requests
the last accepted layout. It may already be the current one.

Keep commands off the broker's retained message list. A live copy can
still run. See [broker permissions](mqtt.md#credentials).

## What stays on the PC

Windows Credential Manager holds the saved password for your Windows
account and device name. Other programs running as you may read it.
Keep your settings, backups, logs and recovery files private. They can
identify your PC, displays or network. [Removal](installation.md#remove)
keeps these by default. [Report a security problem privately](../SECURITY.md).

## What has been tested?

The [hardware record](hardware-validation.md) covers one PC and two
connections to one monitor. Installation, local switching and timed return worked.
Hosted Windows tests verified that **Connect Home Assistant** opens setup.
Live Home Assistant control, switching at the lock screen and behaviour after
sleep, restart or a crash remain untested.
