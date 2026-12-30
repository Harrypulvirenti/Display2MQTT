# Display2MQTT with Home Assistant

About 10 minutes, 5 steps. Do the display test in
first-run.txt before this one.

BEFORE YOU START
- Keep the files where first-run.txt put them, in
  your own user folder. Not directly on C: and not
  in a shared folder.
- On your MQTT broker, make a new user only for this
  PC, with a password you use nowhere else. Have the
  broker's address at hand.
- Open PowerShell in the folder: type powershell in
  the address bar of Explorer, press Enter.

1. Fill in your settings

   notepad "$env:APPDATA\Display2MQTT\config.toml"

   Add this at the end, with your own address and
   user name:

   [mqtt]
   host = "192.0.2.10"
   tls = false
   username = "your-mqtt-user"
   device_id = "gaming-pc"

   [mqtt.discovery]
   enabled = true

   Under dp_only and hdmi_only, change
   unattended = false to unattended = true. This
   allows Home Assistant to use them. Save.

   With tls = false the password crosses your home
   network unencrypted. That is why this PC gets its
   own user. Use tls = true if your broker supports it.

2. Save the password. It stays hidden while you type.

   .\display2mqtt.exe config set-password

3. Turn on the start at sign-in

   .\display2mqtt.exe startup enable

   It says "Registered for next sign-in". Anything
   else tells you what is missing.

4. Sign out of Windows and sign in again. Check whether
   a window appears.

5. In Home Assistant, open Settings, Devices & services, MQTT.
   Check that your PC appears online. Stop if it
   does not. Choose dp_only, then
   hdmi_only. These switches stay, they do not undo
   themselves. Choose dp_only again to go back, from
   your phone if the screen is dark.

   With the KVM, the order matters:
   - To the other computer: KVM first, then
     hdmi_only.
   - Back to the PC: dp_only first, wait until Home
     Assistant shows it, then the KVM.

NOT THERE OR OFFLINE?

   .\display2mqtt.exe startup status

   Keep the result private. Remove names, addresses,
   paths and device details before reporting a problem.

TO TURN IT OFF AGAIN

   .\display2mqtt.exe startup disable
   .\display2mqtt.exe daemon stop
   .\display2mqtt.exe config clear-password
