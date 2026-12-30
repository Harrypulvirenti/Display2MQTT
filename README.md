# Display2MQTT

Display2MQTT is in early development. There is no public release yet.

Switch between saved display layouts on a Windows 11 x64 PC.
Choose a layout from the icon beside the clock or use Home Assistant.

[Get started](docs/guide.md) · [Screen dark?](docs/recovery.md) · [Troubleshooting](docs/troubleshooting.md)

![Displays window showing the active cable and saved layouts](docs/images/displays.png)

*Generated preview with example layouts.*

## Will it work for me?

You can save a layout for your desk and another for a single screen.
You can also connect one monitor twice, directly and through a KVM switch.
Windows can stop sending a picture down one cable. Your monitor decides
which input to show. You still operate the KVM yourself.

You can use the tray on its own. Home Assistant control needs an MQTT broker.
See [what the app can change and what it shares](docs/limits.md).

## Install and get started

When available, open
`Display2MQTT-<version>-windows-x86_64-setup.exe` in your usual Windows account.
In the window, save your layouts and try one while you're at the PC.
Follow the [first steps](docs/guide.md) or see [portable ZIP instructions](docs/installation.md#zip-and-migration).

## What has been tested?

On 2026-12-30 the installer opened the app and the tray icon appeared on one Windows 11 PC.
Switching to DisplayPort alone and HDMI alone worked. Leaving the HDMI change unanswered
returned the picture to DisplayPort. Uninstalling while keeping data worked, with confusing messages.

After the navigation fix, hosted Windows tests clicked *Connect Home Assistant* and
opened setup successfully. We still need to repeat the test on the original PC and
try live Home Assistant control. See the [test record](docs/hardware-validation.md).

## Read more

- [Tray controls](docs/tray.md) · [Home Assistant setup and examples](docs/home-assistant.md)
- [Command line](docs/cli.md) · [Configuration](docs/architecture.md#configuration) · [MQTT contract](docs/mqtt.md)
- [Report a security problem](SECURITY.md) · [Contribute](CONTRIBUTING.md) · [MIT licence](LICENSE)
