Display2MQTT switches Windows 11 x64 display profiles from the tray, command line
or Home Assistant over MQTT. Choose the per-user installer or extract the entire
portable ZIP and start `display2mqtt-ui.exe`.

**Changes in this version** — [Maintainer fills in changes and known issues.]

The programs and installer are unsigned. Windows may show an unknown publisher
or SmartScreen warning. Smart App Control or local policy may block them.

In PowerShell, run `Get-FileHash .\FILENAME -Algorithm SHA256` for the file you
downloaded. Compare the whole hash with its entry in `SHA256SUMS`. Stop on a
mismatch. A matching checksum alone does not establish who built the file.

Before updating, back up your configuration. To go back, quit the tray and stop
the daemon. Uninstall the newer version, keeping your data, then install the
previous release. For portable use, switch back to the complete previous folder.
Restore a compatible configuration and recheck sign-in.
