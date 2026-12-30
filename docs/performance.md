# Measuring Display2MQTT

## Idle use

Open **Display2MQTT** from Start. Right-click its icon beside the clock and
choose [Resume Home Assistant control](tray.md#pause-and-resume) if paused.
Close Settings, keep the PC awake and leave the layout alone for ten minutes.

Save a trusted copy of [measure.ps1](../scripts/measure.ps1) in any local folder.
Open that folder in Explorer, type `powershell` in the address bar and press Enter.
Windows 11 opens [64-bit Windows PowerShell](https://learn.microsoft.com/en-us/powershell/scripting/windows-powershell/starting-windows-powershell)
by default. Paste this line without opening an administrator window.

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\measure.ps1
```

[Bypass applies only to this PowerShell process](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_powershell_exe?view=powershell-5.1#-executionpolicy).
It changes no stored policy. [Your organisation's policy takes precedence](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_execution_policies?view=powershell-5.1#execution-policy-scope).
The result appears on screen. To save a copy in the same folder, add
`-OutputFile idle.txt` to the line. Use a new name. Existing files are left alone.

The script checks both programs before waiting, then samples every five seconds.
Progress appears on screen every minute. If a program stops, restarts or becomes
unreadable, its result and the combined result are incomplete.

CPU is the change in processor seconds divided by elapsed seconds and the
number of logical processors, expressed as a percentage of the whole PC.
Private memory is in bytes. The combined high is the largest sum observed
in one sample. Short peaks between samples can be missed. Handles and threads
are final counts. File sizes are in bytes. One MB is 1,000,000 bytes.

## Switch time

The script never switches displays. During a separate planned switch, read
`duration_ms` from the successful `profiles apply` JSON result (`--json`)
or the MQTT result for a changed layout. Skip no-change results. This measures
the application transition. Time until the picture returns can differ.

## Results

Goals for the two programs together are below 0.1% idle CPU and below 20 MB
private memory. The goal for each executable is below 10 MB.

Version, Windows build and processor — not measured yet.

| Program | CPU % | Private MB (start / end / high) | Handles | Threads | File MB |
| --- | --- | --- | --- | --- | --- |
| Background | not measured yet | | | | |
| Tray | not measured yet | | | | |
| Combined | not measured yet | | | | — |

Switch time (ms) — not measured yet.
