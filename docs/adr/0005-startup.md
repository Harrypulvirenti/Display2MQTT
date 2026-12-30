# ADR 0005 · Start the daemon at sign-in

Accepted. Use a single current-user Run value and a small GUI launcher.
This keeps the command line usable in a normal terminal. The launcher can also run on demand.

| Mechanism | Ordinary user | Delay | Crash restart | Path | Disable and inspect |
|---|---|---|---|---|---|
| [HKCU Run](https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys) | Yes | Windows may defer | No | [Quote executable](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-createprocessw) and config separately, 260 characters total | Compare registered command. Check Startup apps manually. |
| [User Startup folder](https://support.microsoft.com/en-us/windows/experience/startup-boot/configure-startup-applications-in-windows) | Yes | Same possible delay | No | Separate [shortcut target and arguments](https://learn.microsoft.com/en-us/windows/win32/shell/links) | Inspect or remove shortcut. Check Startup apps manually. |
| [Task Scheduler](https://learn.microsoft.com/en-us/windows/win32/taskschd/security-contexts-for-running-tasks) | Own interactive token, least privilege | [Configurable](https://learn.microsoft.com/en-us/windows/win32/taskschd/logontrigger-delay) | [Configurable](https://learn.microsoft.com/en-us/windows/win32/taskschd/tasksettings-restartcount) if monitoring the daemon itself | Separate [path and arguments](https://learn.microsoft.com/en-us/windows/win32/taskschd/execaction) | Use Task Scheduler and read [Enabled](https://learn.microsoft.com/en-us/windows/win32/taskschd/registeredtask-enabled). |

Settings and Task Manager allow disabling listed startups. Verify listing on the PC.
[StartupTask](https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.startuptask)
requires a package manifest. For this portable program we have no documented way to query that switch.
Report registration, a moved target and running status separately. Scheduler would also require
managing task lifetime, including the [default 72-hour limit](https://learn.microsoft.com/en-us/windows/win32/taskschd/tasksettings-executiontimelimit).

| Launch method | Terminal and sign-in behaviour | Kit and [PE check](https://learn.microsoft.com/en-us/windows/win32/debug/pe-format) |
|---|---|---|
| GUI launcher beside CLI | Starts the console program with [CREATE_NO_WINDOW](https://learn.microsoft.com/en-us/windows/win32/procthread/process-creation-flags). The CLI keeps standard streams, pipes and foreground lifetime. | Package and hash both. Require GUI for the launcher, console for the CLI. |
| GUI program with [AttachConsole](https://learn.microsoft.com/en-us/windows/console/attachconsole) | Standard handles may be absent or inherited. Attaching cannot make a shell wait. Microsoft [documents early prompt return](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/start) for 32-bit GUI applications. Treat x64 shell behaviour as unverified. | Single GUI executable. |
| Console parent with detached child | Child flags take effect only at child creation. The parent's console can already be visible. | Single console executable. |

Status compares [volume serial number and file ID](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_id_info)
from two open handles. A missing file also counts as moved. A manual launch uses the registered
configuration independently of this check. Both launches use the sibling executable by absolute path. No shell is involved.
The watchdog already uses CREATE_NO_WINDOW and CREATE_BREAKAWAY_FROM_JOB. A daemon transition
is unattended and does not launch a watchdog. A Windows test must confirm absence of a flash.

## Session lifetime

The foreground daemon loads User32. Microsoft [documents that its console handler
will miss logoff and shutdown](https://learn.microsoft.com/en-us/windows/console/setconsolectrlhandler).
Both modes therefore own an invisible top-level window on a dedicated thread.
[A message-only window misses broadcasts](https://learn.microsoft.com/en-us/windows/win32/winmsg/window-features).
The foreground [console control handler](https://learn.microsoft.com/en-us/windows/console/handlerroutine)
also requests the same stop for Ctrl+C, Ctrl+Break, close and any end-session signal it receives.

Return true immediately to [WM_QUERYENDSESSION](https://learn.microsoft.com/en-us/windows/win32/shutdown/wm-queryendsession).
A cancelled [WM_ENDSESSION](https://learn.microsoft.com/en-us/windows/win32/shutdown/wm-endsession)
leaves the daemon running. On confirmation, stop admitting work and wait up to four seconds
for the normal MQTT and transition shutdown. This is a local budget within the
[documented five-second threshold for hidden windows](https://learn.microsoft.com/en-us/windows/win32/shutdown/shutdown-changes-for-windows-vista).
Windows can terminate the process sooner. A timeout releases the window callback without
terminating the worker. Last Will and the existing journal cover interruption.

The message thread [waits for input and an event](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-msgwaitformultipleobjectsex).
The stop event uses the user's SID and the same private owner and access checks as the watchdog.
Reject an [existing object](https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-createeventexw)
at creation. Verify it again when [opening for signalling](https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-openeventw).
The event covers sign-in retries before the daemon can take its state-folder file lock.
Status checks both. The lock remains mandatory before recovery and MQTT startup.

[Display](https://learn.microsoft.com/en-us/windows/win32/gdi/wm-displaychange),
[device](https://learn.microsoft.com/en-us/windows/win32/devio/wm-devicechange),
[resume](https://learn.microsoft.com/en-us/windows/win32/power/wm-powerbroadcast) and
[session](https://learn.microsoft.com/en-us/windows/win32/termserv/wm-wtssession-change)
notifications request a fresh read. Return TRUE for device changes. A five-second fallback
covers missed notifications, including changes while a monitor sleeps. Retry [session registration](https://learn.microsoft.com/en-us/windows/win32/api/wtsapi32/nf-wtsapi32-wtsregistersessionnotification)
when services are late. The transition engine still checks the
[physical console](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-wtsgetactiveconsolesessionid)
before applying any change.

Accepted limit: a status or stop command that holds the state-folder lock for over half a second, at the instant the daemon
starts, makes that start end as a duplicate. The next start works.
