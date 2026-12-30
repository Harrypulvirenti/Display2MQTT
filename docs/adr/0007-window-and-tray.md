# ADR 0007 · A window and tray icon in a separate program

2026-12-28 · Accepted after the build measurements. The maintainer decided that there is a window and that nobody has to edit a text
file, and approved the Slint royalty-free licence with its credit in the About screen.

**Decision.** `display2mqtt-ui.exe` shows the tray icon and the settings window. It contains no display, MQTT or password logic: it runs the
`display2mqtt.exe` beside it, by absolute path and without a console window, and reads its JSON. Secrets go through a pipe, never an argument.

**Why.** Every switch keeps passing through the one tested program with its lock, watchdog and rollback. A crash of the window cannot stop the daemon
or leave a layout behind. The daemon stays small, and the program still works without the window.

**Consequences.** What the window needs becomes a command that people can use too. Both programs are installed and updated together;
the window refuses a version that differs from its own. There is still no network listener, no service and no administrator right.

## Library

| | Slint 1.19 | egui | Plain Win32 controls |
|---|---|---|---|
| Tray icon | [built in](https://docs.slint.dev/latest/docs/slint/reference/window/systemtrayicon/) | another crate | by hand |
| Review on the Mac | yes | yes | no |
| `unsafe` code of our own | none | none | much, in `crates/windows` |
| Licence | [royalty-free](https://github.com/slint-ui/slint/blob/master/LICENSES/LicenseRef-Slint-Royalty-free-2.0.md) with attribution; our code stays MIT | MIT or Apache-2.0 | none |

Chosen: **Slint**, with its attribution in the About screen. The build measurements and remaining native checks follow.

The two-week rule has one approved exception for `field-offset` 0.3.8, whose type invariance fixes a soundness issue in the yanked releases.

## Preview measurements

The Windows x64 MSVC release with AccessKit, Winit, a tray menu, About and the
two-output example measures **17,475,584 bytes** (limit 20,000,000). The static
CRT build passed the GUI PE, System32 load flag and import checks. All 19
imports are Windows libraries or API sets. No separately shipped DLL is
needed according to the import table. Windows runtime behaviour, memory use
and screen-reader support still require a native run.

The first cross-build of the empty accessible window took 103 seconds on the
Mac with the SDK cached. The first preview relink took 48 seconds. The reviewed UI rebuild took
200 seconds while other checks ran. The lockfile grew by 453 external packages plus the UI.
Counting distinct packages in normal and build dependency trees, the UI has
243 on Windows (208 beyond the existing workspace) and the Mac picture build
has 209 (172 beyond the existing workspace with simulator features). Ordinary
checks exclude the UI from compilation. The locked graph includes optional
backends that neither target compiles.

Use [Slint 1.19.1](https://docs.rs/crate/slint/1.19.1) with defaults disabled.
The Windows features are compat-1-18, std, backend-winit, renderer-software,
system-tray and accessibility. Software rendering keeps GPU contexts, graphics
driver requirements and the Skia and wgpu backends out of the application.
The small static scene needs CPU pixel buffers and font caches. A GPU might
help sustained animation, but comparative memory or speed has not been measured.
The Mac proof verified curves with rounded ends, dashes, rounded rectangles
and antialiased text at all three scales.

The maintainer kept the interpreter to avoid generated unsafe code, although compiled Slint reduced the Windows release from 17.5 to 9.9 MB and first-window creation on the Mac from 24 ms to under 1 ms.
The generated Rust from Slint's macro conflicts with the crate's unsafe-code
ban (E0453 in ItemTreeVTable_static). The linked Slint interpreter instead
compiles only embedded markup using built-in widgets. This adds startup work
and keeps the parser in the executable. The About menu opens the actual
[AboutSlint widget](https://docs.slint.dev/latest/docs/slint/reference/std-widgets/misc/aboutslint/).

A per-user file lock in the protected state directory lives as long as
the tray. The owner checks one empty show-request marker twice per second.
A second launch waits up to five seconds (ten normal polls) for acknowledgement
and can take over if the owner exits. If the marker remains, the launcher
reports that the UI is unresponsive and exits with failure. A new owner starts
immediately even if cleanup fails. Its first window covers any readable stale
request. The timer retries cleanup and warns on the third consecutive busy
poll or immediately for other errors. Only a state directory that cannot be
created or verified permits an unguarded start with a warning. A running
owner continues polling after errors and retries a failed acknowledgement
without reopening the window. Each new launch advances an existing marker’s
modification time by at least two seconds, even on a coarse clock. The owner
remembers the last stamp it handled. A short lock on `ui.show.lock` protects
renewal, startup cleanup and compare-and-delete so an older acknowledgement
cannot erase a newer request. It costs no extra idle polling.

These measurements predate daemon and switching integration.

## Tray integration

The one exception to version matching is the fixed recovery command `--json restore --extend`.
It receives no settings path or user input. All other actions require a matching sibling.
The UI uses the existing safe console-hiding wrapper and the pinned Slint 1.19.1 Winit accessor
for window placement and focus. The second launch grants foreground permission to the PID
published separately from the exclusively locked file. Windows can still refuse focus.

The owner checks show and quit markers every 500 ms. A quit marker belongs to one owner generation
and requires a live sender holding its lock. An installer waits for the lifetime lock or a busy response.
The ordinary Quit action closes an open question. The installer request refuses it.

Every two seconds the tray samples sibling and status metadata and probes the daemon lock.
These hints never establish connection state. Only the CLI checks the publication lease.
An unchanged idle interval costs no child process until a 60-second reconciliation.
A changed hint or reconciliation normally costs two short processes with a running daemon
(version and daemon status). A full refresh also reads startup status, configuration and display
status, with one extra path lookup if needed. Opening the panel or finishing an action requests
a full refresh. Closed windows have only weak references. Windows measurements are still pending.
