# Installing Display2MQTT on Windows 11 x64

## Install for your account

Open `Display2MQTT-<version>-windows-x86_64-setup.exe` from your normal Windows
account. Check the source of the download. An unsigned build may trigger a
[Windows trust warning](adr/0008-installer.md). A checksum helps detect a damaged
download but cannot prove who made it. Leave Windows protections enabled.
Setup requires no administrator approval.

Read the [Microsoft runtime terms](../packaging/MICROSOFT-TERMS.txt).
They apply only to the Microsoft runtime. Display2MQTT's own code remains
under the MIT licence. Each interactive install, update or repair shows the
terms once. Select *I accept the agreement* to continue or cancel Setup.
Setup keeps `MICROSOFT-TERMS.txt` in the program folder.

With `/SILENT` or `/VERYSILENT`, Setup skips the wizard, including the
acceptance page. Only `/SILENT` shows installation progress. Review the
terms before running either command.

Setup puts the programs in your own Programs folder and adds Display2MQTT to
Start and Settings > Apps > Installed apps. The first interactive install opens
the window. Follow the [first steps in the window](guide.md#save-your-first-layouts).
Starting at sign-in is optional. See the [tray guide](tray.md) for daily use.

## ZIP and migration

For portable use, read `MICROSOFT-TERMS.txt` in the ZIP. Unpack the archive
in a permanent folder you trust. Keep the three
programs together and open `display2mqtt-ui.exe`. The ZIP has no uninstaller.
Both distributions use the same Windows account's settings, state and saved password.

Run Setup to move from the ZIP. Setup leaves that folder alone. If you already
start Display2MQTT at sign-in, Setup directs sign-in to the installed copy and
keeps your selected settings file. This also works if you moved or deleted the
old ZIP folder. Check Settings > Apps > Startup after the move.

If the move stops or you cancel it, open Display2MQTT from your ZIP folder to
start it again.

## Update or repair

Run a newer installer to update or the same version to repair missing or damaged
programs. Setup refuses older versions. Finish any **Keep this layout?** question
first. Setup waits for display changes to finish. If it reports that Display2MQTT
is busy, wait and retry.

Updates keep your settings, password and sign-in choice. Setup restarts the tray
and background program only if they were running. If you cancel an update, Setup
tries to restore the previous version. After an interruption or a repair warning,
run the same or a newer installer again before opening Display2MQTT. If Home Assistant control does not resume,
[check the connection](guide.md#check-the-connection).

The ZIP includes `example.toml` and `SHA256SUMS`. Setup and removal leave any
files with those names in your installation folder alone.

## Remove

Choose Display2MQTT under Installed apps and select *Uninstall*. If the programs
are damaged, run Setup to repair them first. Each available choice defaults to *No*.

1. Request Home Assistant removal. Check the device, broker, port and topic first.
   A broker acknowledgement only confirms receipt. Check Home Assistant afterwards.
2. Delete the saved MQTT password for that device only.
3. Delete default settings, backups, logs and local state together. Custom files stay.

Without a settings file or an MQTT section, only the data question appears.
The question mentions a possible remaining device if the discovery record lists
an earlier topic, pending cleanup or an intent to publish. A crash after publication
can leave only the intent on disk. A missing record adds no message.
If the record cannot be checked, the question says so.
Keep the data to investigate before deleting the record. Only Home Assistant
can confirm which devices remain.

An unreadable or invalid configuration gives a warning
and skips both MQTT choices. Keep the data if you need it to check earlier settings.

Removal uses only the current configuration for MQTT cleanup. It cannot identify
every previous device or password. Check earlier devices in Home Assistant and
review entries starting with `Display2MQTT/MQTT/` in Windows Credential Manager.
Deleting local data also deletes the discovery record and the private window crash
log (`ui-panic.log`). Keeping data keeps both.

The status line describes the work while the progress bar waits for the program
to finish. A cleanup notice may appear before Windows reports removal complete.

Resolve any unfinished display recovery before deleting state. A failed optional
step stops further optional cleanup. Removal continues. Check the result for anything
left behind. A later failure cannot undo completed deletions.
For a remaining device, follow [manual discovery cleanup](cli.md#moving-discovery).
See [the other eligible files](cli.md#remove-settings-and-state) and the
[password commands](cli.md#run-the-mqtt-daemon) for old device IDs.

For portable removal, disable sign-in if it points to this copy.
[Pause control](tray.md#pause-and-resume) and quit the tray.
Complete any desired discovery and password cleanup before removing
the extracted files. Keep any custom settings you need.
