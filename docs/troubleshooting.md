# Troubleshooting

[Screen dark? Start here.](recovery.md) Otherwise, find the message in the window or **Log**.

## Displays and settings

| What you see | Likely reason | What to do |
| --- | --- | --- |
| The connected displays changed. Check the cables and refresh the layout. | A saved connection is missing or unclear. | Check cables and the KVM. Choose **Refresh** on **Displays**. |
| Windows refused the layout. Choose another profile. | Windows rejected that combination. | Try another profile. Check the resolution and refresh rate in Windows. |
| Another change is in progress. Wait for it to finish and try again. | A switch or test may still be running. | Answer the open question or wait for the test to end. |
| Recovery was incomplete. Check your cables and try Turn all displays on. | The previous layout could not be restored fully. | Follow [recovery](recovery.md). |
| Use the Windows desktop on this PC and try again. | You may be using Remote Desktop. | Sign in at the PC and try there. |
| Settings changed elsewhere. Reload and review your changes. | Another save changed the settings. | Choose **Reload** and review your edits again. |
| Cannot read or save the settings file. Check that you can open and change it. | The window can show this for a busy file or a permissions problem. | Close any editor using the file and try again. If it persists, check write access and whether the file is read-only. |

The command line can report “Settings not saved. Windows refused to replace the file.
Close any program using it, check your permissions and try again.” A program reading
the file or insufficient access to the settings folder can cause this refusal.

If the command cannot confirm whether the settings were saved, check the settings before
saving again. Keep any staging file until you have compared the versions.

If the command reports an existing staging file, wait for any active save to finish.
If the file remains, [keep both versions and review them](cli.md#start-with-the-current-layout)
before saving again.

## Home Assistant

If the PC connects but setup stops or finishes with a warning, follow
[the setup checks](home-assistant.md#troubleshoot-setup) for the topic or refusal code shown.

| What you see | Likely reason | What to do |
| --- | --- | --- |
| Cannot reach the broker. Check the address and port. | The PC cannot reach that address. | Check that the broker is running and the address works from this PC. |
| The broker refused sign-in. Check the user name and stored password. | The broker rejected the account details. | Check the spelling and [replace the password](tray.md#change-a-connection). |
| The encrypted connection failed. Check the broker certificate. | The name, port or certificate may be wrong. | Check the encrypted port and the name on the certificate with the broker administrator. |
| The broker won’t allow commands. Check your permissions. | The PC cannot listen for commands. | Ask the broker administrator to check [topic permissions](mqtt.md#credentials). |
| No password is stored. Enter it again to connect. | The account needs a password. | Choose **Add password** on **Home Assistant**. |

## Startup and installation

| What you see | Likely reason | What to do |
| --- | --- | --- |
| The startup program moved. Turn start at sign-in off and on again. | Windows remembers a different copy. | Open the copy you want. Clear **Start at sign-in** and select it again. |
| The program versions differ. Reinstall Display2MQTT. | Files from different versions are mixed. | [Repair the installation](installation.md#update-or-repair) or extract the complete ZIP again. |

## The window disappeared

Check the tray first. If the window program exited unexpectedly, check the modification
time of `%LOCALAPPDATA%\Display2MQTT\ui-panic.log`. The program tries to record its latest
Rust panic there, replacing the previous entry. The line gives the source location and
a short diagnostic. Unrecognised messages appear as `message withheld`. The panic handler writes
directly to the file when it is available. If the program ends without a Rust panic,
there is no new entry. Display recovery works independently.

In Event Viewer → Windows Logs → Application, look for Application Error
(event ID 1000) for `display2mqtt-ui.exe` at that time. Note the exception code
and faulting module name. Keep the event details private.

## Report a problem

Include the version, what you tried, the exact message and what you saw.
Remove names, addresses and device details. Keep settings, passwords and logs private.
[Report security problems privately](../SECURITY.md).
