# Hardware validation

Display2MQTT is in early development with no public release. The build IDs below identify
pre-publication tests and are outside the public Git history.

What only a real Windows PC can prove. A result is recorded here only after someone performed it on that
hardware with the named build.

For everyday use see [dark screen recovery](recovery.md).

## First-time setup · Windows checks still to run

- Use a fresh Windows test account. Check the names and lit cables against Windows, including
  one inactive output and two monitors on the same connection type. Try **Turn all displays on**.
- At 100% and 200%, use Tab and Narrator through all six pages. Check high contrast, the emergency
  button on each page and the timed return after **Try** without choosing **Keep layout**.
- Leave and resume after saving profiles. Skip the broker, then add it. Check the access choices,
  sign out and back in, and compare **Ready** with the actual connection and sign-in behaviour.
- Open a copy of the older configuration. Check that setup stays closed and the file is unchanged.

## 2026-12-28 · 0.1.0, build `baa2014`, short first test

Run by the maintainer on the reference setup below, in a normal console.

| Check | Result |
| --- | --- |
| Both programs match their SHA-256 | pass |
| `displays list` tells the two connections of one monitor apart, and shows HDMI as off before Extend | pass |
| `config init`, then `doctor`: watchdog available, three valid profiles | pass |
| `dp_only --temporary`, 20 s and 10 s | pass, both outputs back with the same positions and rates |
| `hdmi_only --temporary 30` with the KVM on the other computer | pass, both outputs back with the same positions and rates |
| The monitor returns to DisplayPort by itself after the KVM is back on the PC | **not shown**, it stayed on HDMI |

- **The timed layouts were read back.** The program compares the layout (rate included) with the request right after each
  switch, and prints an error under "rolled back" if it differs. None was reported. This follows from the code and the
  reported output; nobody ran `status` during a test.
- **Why the monitor stayed on HDMI: probably the guide, not the program (assumed).** The timer restored *both* outputs, so
  the PC was sending a picture on HDMI again when the KVM came back. The monitor only leaves an input that loses its
  signal. In the proof of concept DisplayPort alone was active at that moment. Step 5 of `docs/first-run.md` now keeps
  that order; the new sequence has run on the simulator only.
- **Inside an agent sandbox** setup fails with `PermissionDenied` and the watchdog is unavailable. Use a normal console.

**Still untested on that date:** the return with DisplayPort alone, repeated cycles, a killed process, sleep and restart, MQTT, Home
Assistant, start at sign-in.

## 2026-12-30 · 0.1.0, build `4b9596d`, installer and tray

Run by the maintainer on the reference setup below, with the installer built by the hosted Windows machine.

| Check | Result |
| --- | --- |
| Install, open from the installer, tray icon visible | pass |
| Switch to DisplayPort alone, then to HDMI alone | pass |
| HDMI layout left unanswered: the monitor returns to DisplayPort by itself | pass; one active output at 3440 × 1440, 144 Hz read afterwards. The time it took was not measured |
| **Connect Home Assistant** without a broker | **fail**, the window program crashed once from the Displays page. |
| Remove, keeping settings and data | pass; program folder and Start entry gone, settings and watchdog log kept |
| Messages and progress during removal | **fail**: MQTT warning without a broker, empty bar, two success messages |

The navigation crash was fixed after this test. On hosted Windows, automated tests
clicked **Connect Home Assistant** in the packaged app, opened setup and returned to
**Displays**. Clicks on every sidebar page passed, and so did the sequence that keeps one
layout, undoes another and then connects, with simulated layout changes.
The original sequence still needs verification on the reference PC.

Removal messages have since changed. The new dialogs still need a Windows desktop test.

**Not yet performed:** broker and Home Assistant, start at sign-in, sleep, a KVM round trip with the automation, idle measurement, removal of the device and the stored password.

## One result sheet per build

Record [idle use and switch time](performance.md) separately for the installed build.

**Optional.** The short test in first-run.txt is enough for a first try. Step numbers refer to docs/full-test.md in the repository.
Keep the completed table private. Replace each result with pass or fail,
the observation requested and the exact error text, including the step.
Keep an unedited local copy. Redact personal paths and device identifiers
before sharing. Never post --verbose output, config.toml or the journal publicly.
Leave skipped rows marked **not yet performed**.

| Check | Result |
| --- | --- |
| 1 · Version, commit, SHA-256 match, SmartScreen | not yet performed |
| 2 · Console, watchdog, missing file | not yet performed |
| 3 · Both modes, positions and primary | not yet performed |
| 4–6 · Capture, validation, names | not yet performed |
| 7–10 · Doctor, validation and both previews | not yet performed |
| 11 · Rescue focus rehearsed | not yet performed |
| 12 · DP only, blank and return times | not yet performed |
| 13 · Silence, return time and layout | not yet performed |
| 14–15 · Keep, save, second blank, DP rate | not yet performed |
| 16–17 · Restore both, compare baseline. End first evening | not yet performed |
| 18–19 · KVM away before HDMI only, visible picture | not yet performed |
| 20 · DP first, then KVM back, rate and keyboard | not yet performed |
| 21–22 · Both restored and saved | not yet performed |
| A · Normal and elevated diagnostics | not yet performed |
| B · Rewrite, backup, permissions | not yet performed |
| C · Busy refusal, original timer intact | not yet performed |
| D · Emergency extension, no late rollback | not yet performed |
| E · Ctrl+C | not yet performed |
| F · Close test window | not yet performed |
| G · End foreground process | not yet performed |
| H · Sleep past deadline | not yet performed |
| I · Sign out and recover | not yet performed |
| J · Observed layout after sleep and restart | not yet performed |

## Second session · increasing risk

Save work first. Stop at any unexpected result. Keep the rescue box
available. Reopen Test and Rescue in the kit folder. Verify 17 and
repeat 7–11 before each trial, with the KVM on the PC. Keep Rescue
loaded and rehearse step 11 again before every display change.
After a trial use only the status check in 17. Leave Rescue open.
Never elevate a display change. Record elapsed time, blank periods,
both modes, warnings and any intervention. After B the simulator
reported “Profile: baseline” for the same layout as current.
Accept either name only if the rows match step 3.

A. Run step 7 normally. Only for a separate, authorised comparison
repeat doctor in an elevated console under the same account, then close
it. Compare session, watchdog and access errors. If elevation is
unavailable, skip it. Continue in normal windows only.

B. In a disposable first-run setup, inspect config.toml in Explorer,
Properties → Security → Advanced. Record inheritance and access rules
privately. Use a fresh name and stop if baseline already exists.

1. `.\display2mqtt.exe profiles capture baseline`

   Expect a capture and unchanged access rules. Check step 17.

2. Record the original SHA-256 privately.

   `(Get-FileHash "$env:APPDATA\Display2MQTT\config.toml").Hash`

3. `.\display2mqtt.exe profiles capture baseline --force`

   Expect another capture. Check the rewritten file and new backup
   retain the prior permissions. Stop for wider access, no backup or
   staging residue.

4. Compare all 64 digits with step B2. Use the actual new suffix
   if Windows shows a numbered backup such as .bak.1.

   `(Get-FileHash "$env:APPDATA\Display2MQTT\config.toml.bak").Hash`

   Stop on mismatch. Repeat step 5.

For C–I start **one fresh step 12** per row. Expect a brief blank
on each switch and return, DP alone for at most 20 seconds under
normal conditions, then both original outputs. Intervene while DP
is alone. If late, record a missed trial. After interruption the
watchdog may restore early. After the 20-second deadline, recovery
may take 15 seconds (estimate). Allow up to 30 before using the box.
Sleep and sign-out can delay recovery until the session returns.
Keep Rescue open and check focus again after changing windows.
Never press Enter blindly after losing focus.

C. Open a third normal window in the kit folder before step 12.
With Rescue loaded, run step 16 there while the timer is active.
Expect refusal, no blank and no change. Simulator wording began
“Another transition is running.” (exit 9). Let the first test finish.

D. During a fresh test execute the prepared step 11 line.
Expect a brief blank and both outputs, no timer on extension.
Allow 30 seconds. Check again past the old deadline for a late switch.
In simulation the first command reported “Transition no longer pending”
(exit 1) while extension succeeded with “Saved for later: false”.
Compare actual modes. Extension can choose different rates and leave
the profile unknown. **Reload Rescue and rehearse 11** before 21–22.
With a usable picture, use those steps to recover the captured modes.
If already there, expect “no change” and “No new save requested”
without a prompt. Check the rows and repeat doctor.

E. Press Ctrl+C in Test once. Check both outputs return.

F. Close only Test. Keep Rescue loaded. Once both outputs return,
reopen Test in the kit folder and check the rows.

G. Before starting step 12 press Ctrl+Shift+Esc. In Task Manager
choose Details, right-click a column heading, Select columns,
check Command line and click OK. Rehearse 11. Start 12, then
find display2mqtt.exe whose path is followed by exactly
`profiles apply dp_only --temporary 20`. Right-click that row,
End task, confirm End process. Never end __watchdog or the process
tree. Skip if uncertain. Return focus to Test and check both outputs.

H. Sleep from Start during the test. Wait at least 30 seconds,
wake and unlock. Expect darkness during sleep, then a brief blank
and restoration. Allow 30 seconds after unlock.

I. Sign out during the test, then sign in locally. Expect darkness
during the session change. Both guards may be gone. There is no
reliable return timer. If still dark after 30 seconds, switch the KVM
and monitor input back to this PC. Check the keyboard controls this PC
before using the box's Windows shortcuts. The old Rescue window is gone.

1. Reopen both windows, check their folders and prepare Rescue (11).
   Run doctor (7). Record “Unfinished transition” (exit 1) if present.
   Even if both outputs look right, any unfinished entry needs repair.
   Read-only checks cannot complete it. Stop for unrelated errors.
2. For unfinished work rehearse 11 and follow 21–22. Expect a brief
   blank during repair. Recovery can run before the timed switch.
   The simulator printed `Startup recovery: "rolled_back"` and
   “Interrupted transition”, then the same no-prompt result as D,
   with either DP alone or both active initially. These messages
   alone are no reason to stop. If prompted follow 22 within its
   original 20 seconds. Allow 30 seconds for recovery.
3. Require doctor (7) to exit 0 and the rows in 17 to match step 3.
   Otherwise stop and report the exact text. Do not retry in a loop.

J. With both outputs active, sleep, wake and compare step 17.
Rehearse 11 before restarting. After sign-in reopen both windows,
prepare Rescue and repeat 7 and 17. Expect darkness during sleep
and boot, no test timer. Allow 30 seconds after sign-in. Record
what returned. Windows may already remember this layout, so a
match cannot establish that the application saved it.

## Reference setup

Windows 11, AMD Radeon RX 9070 XT, one LG 34GN850-B connected twice: DisplayPort directly (3440x1440 at
144 Hz) and HDMI through a KVM with EDID emulation (3440x1440 at 85 Hz).

## Proven by the earlier proof of concept (PowerShell and C#, not this application)

- DisplayPort only at 144 Hz and HDMI only at 85 Hz, both switched as a normal user, in 200 to 240 ms.
- The monitor moves to the other input when the active one loses its signal.
- HDMI stays available to Windows while the KVM shows another computer.
- A separate watchdog process restores the extended desktop.
- Structure sizes 72, 20, 48 and 64 bytes; validation with flags `0x60`.
- `SetDisplayConfig` fails with access denied inside an agent sandbox and works outside it.

## What its code and logs show

- **Modes were reused, never invented.** Each single-output layout copied the source and target mode captured
  while both outputs were active, with the origin moved to (0,0). Asking for a rate without a captured target
  mode was never tried.
- An output that is off has no mode in the all-paths query, but it is still listed as available, with its device
  path. The path, target id and source id were the same before and after each switch.
- Applied with `0xA0` (`SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG`). Nothing was saved to Windows' database, so
  persistence after sleep or reboot is unproven.
- The first read-back matched right after each successful switch. Restoring the extended layout took about half a
  second including its checks, and its recovery was built to retry for up to 31 attempts.
- Its watchdog used named events for ready, armed, verified, keep and abort, and watched the controller process.
  Timed restoration ran on hardware. A killed controller and a missing connector were only simulated.
- The order that worked: select the other computer on the KVM, then HDMI only; on the way back DisplayPort only,
  then select the PC on the KVM. The reverse order was not tested.

## Open questions for hardware

1. Does a requested 144 Hz without a captured timing give 144/1? The proof of concept always reused one.
2. Does saving a verified configuration avoid a second blank screen, and does it survive sleep and reboot?
3. What does Windows answer to validation and apply on the lock screen?
4. Does the HDMI output stay available through a KVM power cycle?
5. Do the EDID product codes and technology alone separate the two outputs after a driver update?

## Tray and confirmation

Pending Windows 11 checks for the maintainer. Use the existing recovery precautions and a test broker.

1. Start with `--tray`. Expect one icon, no window and no console flashes. Launch normally twice, including
   once with the window minimised. Check focus, a single instance, both click actions, icons on both taskbar
   themes, keyboard use, Narrator and 100–200% scaling. Compare idle CPU, private memory and child starts
   with the panel open and closed.
   In light and dark mode, check the product icon on the title bar of the main window, confirmation
   question and notice, on the taskbar and in Alt+Tab. Check the Start menu shortcut, Installed apps
   and display2mqtt-ui.exe in Explorer. These icon checks have not yet run on Windows.
2. Switch away from the output holding the panel with another program focused. Check the on-top question on
   the new primary, including mixed DPI. Try Keep, Undo, unanswered expiry, closing the tray and terminating
   just the UI during the question. Verify restoration on every unanswered run. Confirm that `--quit`
   refuses during the question, then succeeds when idle and reports no owner on a second request.
3. Try extension during a test and with an invalid configuration. Check all active outputs and ensure the
   old watchdog never undoes a successful extension. Check busy feedback during a competing transition.
4. Pause and resume with a non-default configuration. Verify the registration and next sign-in separately.
   End the test daemon abruptly. Check the icon corrects itself even when an old status file remains.

## Optional custom scaling check · not yet performed

Only on a PC already using driver custom scaling, with a second usable output and Rescue ready,
capture both outputs and check for the warning. Validate, then run a timed switch that disables
the custom output. Check the picture and scaling after automatic restore. Repeat with a confirmed
reactivation and check again after saving. Record whether Windows still reports custom scaling,
whether the image fits as before and whether a substitution produced a warning. A working
layout with different scaling should stay active. Restore the preference in the graphics driver
and capture again if necessary. Skip this check if the driver does not report custom scaling.

## Installer · pending Windows validation

On the real Windows 11 x64 PC, use a fresh disposable standard account with
default folders and an unlocked English desktop. Repeat the [installer test](development.md#installer-build-and-windows-job)
with `--desktop` in place of `--hosted`. This adds upgrades with the tray alone
and with both tray and daemon running, plus the three removal questions using UI Automation,
synthetic credentials and a loopback broker. Discard the account afterwards.
When available, also test the actual previous installer. Record both versions.
Check the following separately on the PC.

1. As a standard user, [install](installation.md) and check trust prompts, no elevation,
   Start, Installed apps and the first window.
2. Migrate the ZIP with sign-in enabled. Sign out and back in. Check the selected file,
   saved credential, tray and daemon.
3. Try updating during a layout question and an active switch. Verify that confirmation
   or watchdog recovery completes normally and that a retry restores the running components.
4. With a disposable configuration, check the three removal prompts, retained files,
   removed registration and actual Home Assistant device after acknowledgement.
5. Run Setup in its window. Check that the Microsoft terms appear once, that the page says they cover
   only the Microsoft parts and not the MIT code, that Next stays disabled until "I accept the
   agreement" is selected, and that Cancel leaves nothing installed. A silent installation shows no terms page.
6. Uninstall with no settings file, then with valid local-only settings. Check that only the data
   question follows confirmation and defaults to No. Repeat with an earlier discovery record.
   Check for one sentence in that question, no destination details and no separate MQTT prompt.
   With damaged `entities.json`, check that the question says history could not be checked and
   removal still works. With only a publication intent, check for the same single sentence
   as for an earlier device. With no discovery file, check that the sentence is absent.
   Verify the old credential stays. Keep data once and delete it once, checking `ui-panic.log` too.
7. With malformed settings or an invalid broker, check for advice on file permissions and settings,
   no MQTT questions and the separate data choice. Check that no private values appear in the advice.
8. During a slow removal, check the status line before and after the questions. Cover and uncover
   the window while it waits. It should repaint without "Not responding". The bar may stay empty
   during cleanup. The progress window must close before the single success message appears.
9. Try discovery with and without a broker acknowledgement. Check the receipt caveat or the
   unconfirmed result before the final message. On failure check that password and settings stay.
   A fatal removal error must stop removal without a success message.
