# Tray controls

[First setup and switching](guide.md) · [Dark screen recovery](recovery.md)

Click the icon beside the clock for the small panel.
Right-click for the menu. Choose **Settings** to open the full window.
The panel, menu and **Keep this layout?** question use the name you set in
[Manage profiles](guide.md#save-or-change-a-layout). Without one they show the automation name.

## Read the icon

- A check means the PC is connected to its MQTT broker. Check the device
  in Home Assistant separately.
- A dash means disconnected.
- A warning triangle means something needs attention. Open **Settings**
  and check **Log**. It shows up to 40 recent entries from the last 16 KiB
  of the log, newest first. Some unfamiliar entries may be left out.

## Pause and resume

**Pause Home Assistant control** stops the background program after
current work finishes. Choose **Resume Home Assistant control** to start it again.

With **Start at sign-in** selected, control can start again next time
you sign in. Clearing that box leaves the running program alone.
If startup fails, check Windows Settings → Apps → Startup.

**Quit tray** closes the window and icon. A running background program
continues. A switch already in progress can finish after the tray closes.

## Change a connection

Open **Home Assistant**. Choose **Display2MQTT integration (recommended)**
or **MQTT discovery**. Changing only this choice needs no test or password.
Choose **Save changes**. [Check your automations](home-assistant.md#changing-over-from-mqtt-discovery)
before switching away from discovery.

Scroll down to review profile access and the last working layout control.

- Choose **Add password** or **Replace**. Use one line, up to 2,560 UTF-8 bytes.
  Paste with Ctrl+V or Shift+Insert. The field changes from **Not set** to **Entered, not saved**.
  Only **Saved** confirms storage. The password stays hidden.
  **Remove** also clears the user name.
- Change the address, port, user name and device ID before entering
  the password. Editing those details discards a password you just typed.
  Changing the address turns encryption back on. The port returns to 8883
  unless you entered a port yourself.
  Changing encryption also requires you to enter a stored password again.
- Changing the device ID clears passwords under both IDs. Adding the first
  broker clears any password under the chosen ID. If Windows refuses the save
  and the program confirms the old settings are still in place, it puts back
  the usable passwords. If it can’t confirm which settings are in place, the
  window shows a file access message. Check the settings and the saved password.
  If a password couldn’t be restored, the window asks you to reload and enter it again.
- Choose **Test connection**, then **Save changes**. **Discard** cancels
  unsaved edits. If prompted, **Try again** retries the unfinished step.
  Earlier saves still count. **Reload** reads changes made elsewhere.

After a failed test, **Save anyway** saves the details for later.
**Try without encryption** becomes available only after an encrypted test fails
at the current address. It retries on port 1883 unless you supplied a port.
In that case, choose which port to try first. Anyone watching the network could read your password and commands.

The first broker starts control. Later edits can restart it if running.
If the program asks for **Restart**, use it to load the new settings.

## Use the keyboard

Use Tab and Shift+Tab to move, Enter or Space to choose a button,
and Space to change the sign-in checkbox. Focus the display map,
settings path or log and use the arrow keys or Page Up and Page Down to scroll.
