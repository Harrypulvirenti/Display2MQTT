# Display2MQTT on Windows 11: the full test (optional)

> DARK SCREEN — read on your phone
>
> 1. Do not type keep. Wait out the test (20 seconds,
> or 10 + 30 for the KVM). After keep or plain
> restore there is no timer. Recovery may take
> 15 seconds (estimate). Allow up to 30 seconds
> more than the deadline before using Rescue.
> Without a timer allow 30 seconds from the change.
> A driver can hang.
> 2. Still dark? Switch the KVM back to this PC.
> Select this PC's input on the monitor. Only use
> keys if you're sure the keyboard controls this PC.
> From the test window press Alt+Tab
> once to the prepared rescue window, then Enter.
> Only do this if you know which window has focus.
> The waiting line should be
>
> .\display2mqtt.exe restore --extend
>
> Expect a brief blank as both outputs come on.
> No timer. Allow 30 seconds. Rates may differ.
> 3. Still dark? Press Win+Ctrl+Shift+B to reset
> graphics. Wait for a beep or flicker. Then try
> Win+P, release, P, Enter. Pause between tries.
> This cycles display modes. It may blank again.
> 4. Restart as a last resort. Forced shutdown
> risks unsaved work. Restart ends both guards.
> Stop testing and record where recovery worked.
>
> Microsoft Support, Windows shortcuts [1, 5].

## First evening · 30–45 minutes · steps 1–17

The full procedure is still untested on Windows.
See first-run.txt in the test kit for the short test.
Save your work. Keep this page on a
phone. Use the signed-in PC directly, on DisplayPort
(DP), with the KVM on the PC. Start with both outputs
already active in Extend. If not, stop here.

In Explorer open the copied folder. Type powershell
in the address bar and press Enter. Repeat for a
second window. Use normal rights. Call the windows
Test and Rescue. Use Test unless specified.

Run `Get-Location` in each. Both must show the copied
folder. Lost a window on the invisible desktop?
Select it with Alt+Tab, then Win+Shift+Left or Right
to move it to DP [6].

Use the single table in hardware-validation.txt.
For each step record the expected detail below or
the exact error. **Stop on any difference**, including
unexpected warnings or blanks. Use the box if dark.
Never post verbose output (--verbose), config.toml,
journal.json or backups publicly. They can identify
devices. Redact personal paths and IDs before sharing.

All quoted app text below came from the simulator.
It used two synthetic 1920x1080 panels at 60000/1001 Hz,
isolated folders and a native executable. Windows
uses .\display2mqtt.exe and your real paths and rates.
PowerShell, physical actions, blanking and Windows
recovery are untested. A brief blank means a few
seconds of signal negotiation, an estimate only.

1. Check the copy before running anything [2].

   `Get-FileHash .\display2mqtt.exe -Algorithm SHA256`

   Compare all 64 digits, ignoring case, with the
   original display2mqtt.exe.sha256 on the build Mac.
   Widen the window if cut off. Record the match and
   build.txt version and commit. A hash checks the
   copy only. SmartScreen may warn because this
   build is unsigned [3]. Only run your trusted
   build. Stop if blocked. Leave protections enabled.

1a. Check for an old setup before starting the app.

   `Test-Path "$env:APPDATA\Display2MQTT","$env:LOCALAPPDATA\Display2MQTT"`

   Expect False twice. These are the config and
   state folders. Stop if either exists, even if
   doctor would be quiet about a finished journal.

2. Check the session and version.

   `.\display2mqtt.exe doctor`

   Look for “Session: Console”, “Watchdog available”
   and the build version. On a fresh PC only, expect
   “Cannot read configuration”. Stop for any
   other failure or unfinished work.

2a. Immediately check the last program's exit code.

   `$LASTEXITCODE`

   Expect 3 here and 0 after step 7. Check the
   same way whenever a step mentions an exit code.

3. Check both cables before capturing their timings.

   `.\display2mqtt.exe displays list`

   Record both positions and primary. Expect only
   direct DP at 3440x1440 around 144 Hz and KVM HDMI
   at 3440x1440 around 85 Hz, both active. Compare
   fractions as rates. An off output lacks timing.

4. Capture now, with both on.

   `.\display2mqtt.exe config init`

   Expect “Captured current” and the config path.
   Record success. Leave example.toml alone. Its
   names and hardware IDs are examples only.

5. Check the file.

   `.\display2mqtt.exe config validate`

   Expect “Configuration valid”.

6. Check generated names.

   `.\display2mqtt.exe profiles list`

   Expect current, dp_only and hdmi_only.

7. Check every profile and watchdog again.

   `.\display2mqtt.exe doctor`

   All three must be valid. No config error now.

8. Check the first destination.

   `.\display2mqtt.exe profiles validate dp_only`

   Expect “dp_only valid”, DP primary at [0, 0],
   144 Hz and HDMI off in the plan only.

9. Preview the switch.

   `.\display2mqtt.exe profiles apply dp_only --dry-run`

   Expect the same plan. Both outputs stay on.

10. Preview the other cable.

    `.\display2mqtt.exe profiles apply hdmi_only --dry-run`

    Expect only HDMI primary at [0, 0], 85 Hz.
    No switch yet.

11. In Rescue make sure this exact line is waiting.
    Type it only if empty. **Do not press Enter.**

    `.\display2mqtt.exe restore --extend`

    Before EVERY switch (12–14, 16, 19, 22 and
    later trials), reopen Rescue if closed, reload
    if used and check the line. Select Test, Alt+Tab
    to Rescue, then back to Test. Stop if either
    window is hidden or the order is wrong.

    Start timing at launch. The deadline includes
    startup, switching and verification. The prompt
    gives no extra time.

12. First switch. Start a phone timer as you press Enter.

    `.\display2mqtt.exe profiles apply dp_only --temporary 20`

    DP alone for up to 20 seconds. Expect a brief
    blank on switch and return. Wait without typing,
    even if silent. Expect “rolled back” and both
    original rows. Record blank and return times.

13. Let confirmation expire.

    `.\display2mqtt.exe profiles apply dp_only --confirm 20`

    Expect a brief blank each way and a keep prompt.
    Press nothing, including Enter. After 20 seconds
    expect “rolled back” and both original rows.

14. Accept only a usable DP picture.

    `.\display2mqtt.exe profiles apply dp_only --confirm 20`

    Brief blank on switch, possibly again on save.
    If the picture and prompt are clear, type keep
    and press Enter within 20 seconds. Otherwise
    wait for rollback and stop. Expect “applied”,
    “Saved for later: true” and HDMI off. After
    acceptance there is no automatic return.

15. Check the saved choice.

    `.\display2mqtt.exe status`

    Expect “Profile: dp_only” and DP at 144 Hz.

16. Return to the previous layout.

    `.\display2mqtt.exe restore`

    No timer. Expect a brief blank, both original
    rows and “Saved for later: true”. If still
    dark after 30 seconds use Rescue.

17. Check the baseline.

    `.\display2mqtt.exe status`

    Expect “Profile: current” and the step 3 layout.
    **Enough for tonight.** If stopping, clear Rescue
    with Ctrl+C before closing it. Keep the results.

## Optional KVM test · not yet performed

18. Start from step 17 with the other computer awake.
    Reopen Rescue if closed. Only proceed if the KVM
    button is in reach and you have proved you can
    switch back by touch alone. The keyboard leaves
    the PC with the KVM. Repeat 7–11, then 14–15.
    Record DP only. Repeat 11 and read through 20.

    Start a phone timer with step 19. Missed the
    first 10 seconds? Leave the KVM on the PC and
    let the timer finish. No picture on the other
    computer? Wait out the timer and recovery,
    switch the KVM back to the PC, then use the
    dark-screen box if needed. Record a failed trial.

19. In Test enter this entire line once [4].

    `Start-Sleep -Seconds 10; .\display2mqtt.exe profiles apply hdmi_only --temporary 30`

    During the first 10 seconds select the other
    computer on the KVM. Then Windows goes HDMI only.
    Expect a brief blank and the other computer's
    picture. Leave the KVM there. Record what you see.
    Windows cannot tell which picture you see.

20. After 30 more seconds Windows should restore DP
    by itself. Expect a brief blank. **DP on first,
    then KVM back to PC.** The other picture may
    stay until you switch back. Wait the full 40
    seconds plus 30 for recovery before switching
    back if uncertain. If DP fails, return the KVM
    to the PC for keyboard control and use Rescue.

    `.\display2mqtt.exe status`

    Expect “rolled back” from step 19 and now
    “Profile: dp_only” at 144 Hz. Record both.

21. Preview the captured layout. Plain restore here
    left DP alone in rehearsal.

    `.\display2mqtt.exe profiles apply current --dry-run`

    Check both rows against step 3.

22. Check Rescue again (11). Return to both outputs.

    `.\display2mqtt.exe profiles apply current --confirm 20`

    Expect a brief blank on switch and possibly save.
    With a good picture type keep and press Enter
    within 20 seconds. Otherwise wait for DP and
    stop. Expect “Saved for later: true” and both
    outputs active. After keep there is no timer.
    Repeat 17.

## Second session and removal

Use hardware-validation.txt for interruption and power
tests. For complete removal, first verify step 17 and
that no test or watchdog is running. Close both windows.
This portable kit installs no service or startup entry.
Remove the copied kit and these two application folders
after saving any results and config you want to keep.

- %APPDATA%\Display2MQTT (config.toml and backups)
- %LOCALAPPDATA%\Display2MQTT (journal.json,
  known-good.json and watchdog.log)

Removing files does not undo Windows display settings.

## Microsoft references

[1] https://support.microsoft.com/en-us/windows/hardware/display-graphics/troubleshooting-blank-screens-in-windows

[2] https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.utility/get-filehash

[3] https://learn.microsoft.com/windows/apps/package-and-deploy/smartscreen-reputation

[4] https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.utility/start-sleep

[5] https://support.microsoft.com/en-us/windows/experience/how-to-multitask-in-windows

[6] https://support.microsoft.com/en-us/accessibility/windows/keyboard-shortcuts-in-windows
