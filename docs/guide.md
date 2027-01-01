# Set up Display2MQTT

[Screen dark? Open recovery on your phone.](recovery.md)

## Install on Windows 11 x64

There is no public release yet. If you have a trusted installer, open
`Display2MQTT-<version>-windows-x86_64-setup.exe` in your usual Windows account.
See [installation](installation.md) for Windows warnings or the portable ZIP.

The first install should open Display2MQTT. You can open it again from Start.
See the [first Windows test results](hardware-validation.md).

## Save your first layouts

Save your work. Sit at the PC. If you use a KVM switch, select this PC.

A profile is a saved layout. It tells Windows which screens to use,
where to put them and which one is the main screen.

1. Look at **Displays**. Each line shows a connection from your PC.
   One monitor on two cables can appear twice.
2. To include a connection that is off, choose **Turn all displays on** to extend
   the desktop. Windows may put part of your desktop out of sight.
3. If all connections are on, choose **Save profiles**.
   To leave a connection off, choose **Use active displays** instead.

Setup saves your current layout. It offers separate layouts only for active
connections it can tell apart. Missing a layout? Finish setup, arrange the screens
in Windows display settings, then [choose **Save current layout**](#save-or-change-a-layout).

![First setup showing the connections Windows can see](images/setup.png)

*Generated preview. Your connections may look different.*

**Back** and **Leave setup** discard unsaved edits. Saved steps stay.
To review existing profiles, choose **About** → **Set up again** → **Continue**.
This keeps your saved layouts and their names. Older layouts without a separate name still
show their automation name. **Rename** suggests a name when the connections are clear.
Only saving the edit changes what you see.

## Try a layout

Only one layout? You can rename it and continue without a test.
Read this before you switch. The screen may go dark for a moment.

1. In **Profiles**, choose **Try** beside a layout.
2. If you can see and use the desktop, choose **Keep layout**.
3. To undo, choose **Undo**, press Escape or close the question.
   If you can't see it, wait. The app tries to undo the change when time runs out.

![Keep this layout question with Undo and Keep layout](images/keep-layout.png)

*Generated preview. The 15 seconds include time spent switching.*
If the layout is already active there may be no question.
Once you choose **Keep layout**, there is no timed return.

To change a name, choose **Rename**, type the new name and choose **Rename** again.
When you've tried the layouts you plan to use, choose **Continue**.

## Finish setup

To connect now, follow [Connect Home Assistant](#connect-home-assistant).
For tray-only use, **Skip for now** takes you straight to **Ready**, where you can choose **Done**.

## Switch layouts from the tray

Click the Display2MQTT icon beside the clock. Check under the arrow for hidden icons.
Choose a profile. If the picture looks right, choose **Keep layout**.

![Tray panel with a list of profiles and the emergency button](images/tray.png)

*Generated preview with example profiles.*

Right-click the icon for **Settings** and [other tray controls](tray.md).

## Save or change a layout

Arrange your screens in Windows Settings under System → Display.
Open Display2MQTT and choose **Displays** → **Manage profiles**.

- Choose **Save current layout**. Replace **My layout** with a name you recognise.
  Check the **Automation name** below it before choosing **Save changes**. For example,
  **Desk + TV** becomes `desk_tv`. The app uses lowercase English letters and digits,
  separates groups with underscores, falls back to `layout` and adds a number if needed.
- Choose **Rename**, edit the name and choose **Rename** again. This changes the name on
  this PC only. The automation name stays the same and no restart is needed.
  [Changing the automation name](cli.md#layout-names) breaks commands using the old one.
- To remove a profile, choose **Delete**, check the name and choose **Delete** again.
- If asked about Home Assistant access, review the change before choosing **Continue**.

## Connect Home Assistant

For layout buttons and replies from the PC, start with the
[Display2MQTT integration](home-assistant.md). The connection steps below
apply to both methods. The [connection check](#check-the-connection) describes
MQTT discovery alone. Choose one method to avoid duplicate controls.

An MQTT broker passes messages between your PC and Home Assistant.
On Home Assistant OS, look for the Mosquitto Broker app (formerly an add-on)
when setting up the [MQTT integration](https://www.home-assistant.io/integrations/mqtt/).

Use the same broker as Home Assistant. Have its address, port and a
separate sign-in for this PC ready. Ask whoever manages the broker if unsure.

1. If you skipped this step earlier, open **Displays** → **Connect Home Assistant**.
   For an existing connection, follow [Change a connection](tray.md#change-a-connection).
2. Enter the **Broker address** your PC can reach and the **Port**.
   Encryption is tried first. For a broker without a certificate,
   read [the connection choices](home-assistant.md#choose-how-the-pc-connects)
   before entering your password.
3. Check **Device ID**. Give each PC a different ID, such as `desk-pc`.
   Enter **User name**, choose **Add password**, then type your password.
4. Choose **Test connection**. This checks that the broker accepts the connection
   and command subscriptions. It does not test message delivery in either direction. [If the test fails](tray.md#change-a-connection).
5. Choose **Display2MQTT integration (recommended)** for layout buttons and replies,
   or **MQTT discovery** for a device under MQTT. Use **Copy** beside **Device ID**
   and **Topic prefix** if the integration asks for them.
   Choose **Save and continue**. If asked to grant access here or in the next step,
   check the profiles before choosing **Continue**.
6. On **Access**, allow only tested layouts. Home Assistant switches without asking.
   There is no timer. Choose **Save and continue**, or **Continue** if nothing changed.
7. On **Startup**, select **Start at sign-in** if you want control at each sign-in.
   Choose **Continue**, then **Done** on **Ready**.

## Check the connection

Open Settings → Devices & services in Home Assistant. Find MQTT and
open the PC's device. The tray check mark only confirms a broker connection.

If the device is missing, open **Home Assistant** in Display2MQTT.
For this method, select **MQTT discovery**. Choose
**Save changes** if you changed it. The profile list needs at least
one allowed profile. See [connection problems](troubleshooting.md#home-assistant).

With your phone handy, choose a tested profile on the device page.
Check the current profile and the actual picture. Choose your usual
profile again to go back. [Optional dashboard and automation examples](home-assistant.md).

## Use a KVM switch

A KVM lets two computers share a keyboard, mouse and monitor.
Here the Windows PC also has a direct cable to the same monitor.

```mermaid
flowchart TD
    PC[Windows PC] -->|DisplayPort| M[Monitor]
    PC -->|HDMI| K[KVM]
    O[Other PC] --> K
    K -->|HDMI| M
```

Windows can stop sending a picture down the direct cable. The monitor
may then choose HDMI. If it doesn't, select HDMI on the monitor yourself.
Display2MQTT cannot see the input or operate the KVM.
See [the order for switching both ways](home-assistant.md#use-two-buttons-with-a-kvm).

## Update or repair

Finish any layout test first. Follow [Update or repair](installation.md#update-or-repair).

## Remove Display2MQTT

Use Installed apps in Windows. Review [the three cleanup choices](installation.md#remove)
before deleting anything.

[Recovery](recovery.md) · [Troubleshooting](troubleshooting.md) · [Limits and privacy](limits.md)
