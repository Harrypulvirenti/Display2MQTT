param([string]$OutputFile)

function Find-Installation {
    $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Display2MQTT_is1'
    $app = Get-ItemProperty -LiteralPath $key -Name InstallLocation,DisplayVersion
    $dir = "$env:LOCALAPPDATA\Programs\Display2MQTT"
    if ($app.InstallLocation -notin $dir,"$dir\" -or $app.DisplayVersion -notmatch '^\d+\.\d+\.\d+$') {
        throw 'Unknown installation'
    }
    $info = @{
        Version = $app.DisplayVersion
        Build = (Get-CimInstance Win32_OperatingSystem -Property BuildNumber).BuildNumber
        Processor = (Get-CimInstance Win32_Processor -Property Name).Name -join ', '
        Logical = (Get-CimInstance Win32_ComputerSystem -Property NumberOfLogicalProcessors).NumberOfLogicalProcessors
    }
    $files = @{Daemon='display2mqtt.exe'; Tray='display2mqtt-ui.exe'}
    foreach ($role in $files.Keys) {
        $name = $files[$role]
        $path = "$dir\$name"
        $before = [DateTime]::Now
        $unreadable = $false
        try {
            $candidates = Get-CimInstance Win32_Process -Filter "Name='$name'" -Property ExecutablePath,CommandLine,ProcessId
        } catch { $candidates = @(); $unreadable = $true }
        $matchesFound = @(foreach ($p in $candidates) {
            if (!$p.ExecutablePath -or ($p.ExecutablePath -eq $path -and !$p.CommandLine -and $role -eq 'Daemon')) {
                $unreadable = $true
                continue
            }
            if ($p.ExecutablePath -ne $path) { continue }
            if ($role -eq 'Daemon' -and $p.CommandLine -notmatch '^(?:"[^"]+"|\S+)\s+daemon\s+--background(?:\s|$)') { continue }
            $p.ProcessId
        })
        $size = (Get-Item -LiteralPath $path -ErrorAction SilentlyContinue).Length
        $info[$role] = @{Path=$path; Before=$before; Size=$size; Ambiguous=$matchesFound.Count -gt 1
                         Unreadable=$unreadable -or !$size}
        if ($matchesFound.Count -eq 1) { $info[$role].Id = $matchesFound[0] }
    }
    $info
}

function Read-Sample($target) {
    if (!$target.Id -or !$target.Size) { return }
    try {
        $p = Get-Process -Id $target.Id -ErrorAction Stop
        if ($p.Path -ne $target.Path) { return }
        $row = @{
            Id=$p.Id; Start=$p.StartTime; Cpu=$p.TotalProcessorTime.TotalSeconds
            Bytes=$p.PrivateMemorySize64; Handles=$p.HandleCount; Threads=$p.Threads.Count
        }
        # Reject a PID reused between discovery and the first sample.
        if ($target.Before -and $row.Start -gt $target.Before) { return }
        if (!$p.HasExited -and $null -notin $row.Values) { $row }
    } catch { return }
}

function Measure-Samples($rows, $seconds, $logical, $other) {
    # Sum matching samples before taking the peak.
    $groups = ,$rows
    if ($null -ne $other) { $groups += ,$other }
    $peak = 0L
    $delta = 0.0
    for ($i = 0; $i -lt $rows.Count; $i++) {
        $sample = @{Bytes=0L; Handles=0; Threads=0}
        foreach ($series in $groups) {
            $r = $series[$i]
            if (!$r -or $r.Id -ne $series[0].Id -or $r.Start -ne $series[0].Start) { return }
            foreach ($key in 'Bytes','Handles','Threads') { $sample[$key] += $r[$key] }
            if ($i -eq 0) { $delta -= $r.Cpu }
            if ($i -eq $rows.Count - 1) { $delta += $r.Cpu }
        }
        if ($i -eq 0) { $first = $sample.Bytes }
        $peak = [Math]::Max($peak, $sample.Bytes)
    }
    @{Share=100 * $delta / $seconds / $logical; First=$first; Last=$sample.Bytes; Peak=$peak
      Handles=$sample.Handles; Threads=$sample.Threads}
}

function Invoke-Measurement($intervals = 120, $delay = 5) {
    $info = Find-Installation
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $daemon = ,(Read-Sample $info.Daemon)
    $tray = ,(Read-Sample $info.Tray)
    if (!$tray[0] -or !$daemon[0]) {
        $target, $name, $action = if (!$tray[0]) {
            $info.Tray, 'tray', 'start Display2MQTT from Start'
        } else {
            $info.Daemon, 'background program', 'choose Resume Home Assistant control in the tray menu'
        }
        if ($target.Ambiguous) { $action = 'close extra copies and try again' }
        elseif ($target.Id -or $target.Unreadable) { $action = 'use 64-bit Windows PowerShell' }
        Write-Host "Cannot measure the $name - $action."
        return
    }
    $minutes = $intervals * $delay / 60
    Write-Host "Measuring idle use for $minutes minutes."
    for ($i = 1; $i -le $intervals; $i++) {
        Start-Sleep -Seconds $delay
        $daemon += ,(Read-Sample $info.Daemon)
        $tray += ,(Read-Sample $info.Tray)
        if (($i * $delay) % 60 -eq 0) { Write-Host "Minute $($i * $delay / 60) of $minutes." }
    }
    $seconds = $clock.Elapsed.TotalSeconds
    "Display2MQTT $($info.Version) | Windows build $($info.Build) | $($info.Processor) | $($info.Logical) logical processors"
    "Samples: $($daemon.Count)"
    'Elapsed seconds: {0:F2}' -f $seconds
    "Executable bytes: daemon $($info.Daemon.Size), tray $($info.Tray.Size)"
    $results = @{
        Daemon = Measure-Samples $daemon $seconds $info.Logical
        Tray = Measure-Samples $tray $seconds $info.Logical
        Combined = Measure-Samples $daemon $seconds $info.Logical $tray
    }
    foreach ($role in 'Daemon','Tray','Combined') {
        $r = $results[$role]
        if (!$r) { "$role incomplete"; continue }
        "$role CPU {0:F4}% | private bytes start/end/highest {1}/{2}/{3} | handles {4} | threads {5}" -f
            $r.Share,$r.First,$r.Last,$r.Peak,$r.Handles,$r.Threads
    }
    'Switch time: read duration_ms in the JSON result of a separate profile apply.'
}

if ($MyInvocation.InvocationName -ne '.') {
    $ErrorActionPreference = 'Stop'
    try {
        if ($OutputFile -and ($OutputFile -notmatch '^[a-zA-Z0-9_-]+\.txt$' -or
            $OutputFile -match '^(con|prn|aux|nul|com[0-9]|lpt[0-9])\.')) { throw 'Invalid name' }
        $report = Invoke-Measurement
        if (!$report) { exit 1 }
        $report
        if ($OutputFile) {
            $report | Out-File -LiteralPath $OutputFile -NoClobber
        }
    } catch {
        'Could not measure or save. Check the installation and choose an unused local .txt name.'
        exit 1
    }
}
