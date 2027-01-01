# Disposable runner only. Locate controls in the actual native window by PID.
param([int]$UiProcess, [string]$Scenario)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -AssemblyName WindowsBase
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class Pointer {
    [StructLayout(LayoutKind.Sequential)]
    public struct Mouse {
        public int x, y;
        public uint data, flags, time;
        public UIntPtr extra;
    }
    [StructLayout(LayoutKind.Sequential)]
    public struct Input { public uint type; public Mouse mouse; }
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] static extern uint SendInput(uint count, Input[] events, int size);
    public static bool Click() {
        var pair = new Input[2];
        pair[0].mouse.flags = 2;
        pair[1].mouse.flags = 4;
        return SendInput(2, pair, Marshal.SizeOf(typeof(Input))) == 2;
    }
}
'@
$process = Get-Process -Id $UiProcess
$root = [System.Windows.Automation.AutomationElement]::RootElement
$children = [System.Windows.Automation.TreeScope]::Children
$descendants = [System.Windows.Automation.TreeScope]::Descendants
$mine = [System.Windows.Automation.PropertyCondition]::new(
    [System.Windows.Automation.AutomationElement]::ProcessIdProperty, $UiProcess)
$button = [System.Windows.Automation.PropertyCondition]::new(
    [System.Windows.Automation.AutomationElement]::ControlTypeProperty,
    [System.Windows.Automation.ControlType]::Button)

function Test-PointerTarget($Box, [string]$Label) {
    $x = [int]($Box.Left + $Box.Width / 2)
    $y = [int]($Box.Top + $Box.Height / 2)
    if (![Pointer]::SetCursorPos($x, $y)) { throw 'Input desktop unavailable' }
    Start-Sleep -Milliseconds 150
    $hit = [System.Windows.Automation.AutomationElement]::FromPoint([Windows.Point]::new($x,$y))
    if (!$hit) { return $false }
    $target = $hit.Current
    if (!$target) { return $false }
    if ($target.ProcessId -ne $UiProcess) { throw 'Pointer target covered' }
    $hitName = $target.Name
    if (!$hitName) { return $false }
    if ($hitName -ne $Label) { throw 'Wrong pointer target' }
    return $true
}

function Find-Control([string]$Label, $Condition = $button, [switch]$PointerClick) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $seen = $false
    while ($timer.Elapsed.TotalSeconds -lt 15) {
        if ($process.HasExited) { throw "UI exited waiting for $Label" }
        try {
            foreach ($window in $root.FindAll($children, $mine)) {
                $windowInfo = $window.Current
                if (!$windowInfo -or $windowInfo.IsOffscreen) { continue }
                $seen = $true
                foreach ($element in $window.FindAll($descendants, $Condition)) {
                    $info = $element.Current
                    if (!$info) { continue }
                    # A refresh can temporarily leave a control without a name.
                    $name = $info.Name
                    if (!$name -or ($name -ne $Label -and !$name.StartsWith("$Label, "))) { continue }
                    $box = $info.BoundingRectangle
                    if (!$info.IsEnabled -or $info.IsOffscreen -or !$box -or $box.IsEmpty) { continue }
                    if ($PointerClick -and !(Test-PointerTarget $box $Label)) { continue }
                    return $element
                }
            }
        } catch [System.Windows.Automation.ElementNotAvailableException] {
            # A refresh or a closing confirmation replaced the native tree.
        }
        Start-Sleep -Milliseconds 120
    }
    throw "Timeout waiting for $Label, visible window=$seen, responding=$($process.Responding)"
}

function Press-Button([string]$Label, [switch]$PointerClick) {
    Write-Host "Waiting for $Label"
    # Retry only the lookup. Never repeat a click or invocation.
    $element = Find-Control $Label -PointerClick:$PointerClick
    if ($PointerClick) {
        Write-Host "Pointer click $Label"
        if (![Pointer]::Click()) { throw 'Pointer input unavailable' }
    } else {
        Write-Host "Invoke $Label"
        $element.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    }
}

if ($Scenario -eq 'F') {
    Press-Button 'Desk'
    Press-Button 'Keep layout'
    $null = Find-Control 'Cable'
    if (!(Test-Path 'kept')) { throw 'No keep response' }
    Press-Button 'Cable'
    Press-Button 'Undo'
    $null = Find-Control 'Connect Home Assistant'
    if (!(Test-Path 'rolled-back')) { throw 'No rollback response' }
}
if ($Scenario -eq 'D') {
    $null = Find-Control 'Connect Home Assistant'
    Press-Button 'Home Assistant' -PointerClick
    $null = Find-Control 'Copy device ID'
    $null = Find-Control 'Copy topic prefix'
    $null = Find-Control 'Test connection'
    Press-Button 'Startup' -PointerClick
    $null = Find-Control 'Refresh'
    Press-Button 'Log' -PointerClick
    $null = Find-Control 'Background log' ([System.Windows.Automation.Condition]::TrueCondition)
    Press-Button 'About' -PointerClick
    $null = Find-Control 'Set up again'
    Press-Button 'Displays' -PointerClick
    Press-Button 'Manage profiles'
    Press-Button 'Back'
    $null = Find-Control 'Connect Home Assistant'
    Press-Button 'About'
    Press-Button 'Set up again'
    Press-Button 'Continue'
} elseif ($Scenario -eq 'E') {
    Press-Button 'Save profiles'
}

if ($Scenario -in 'D', 'E') {
    # Two consecutive setup pages share the Continue label.
    $null = Find-Control 'Rename'
    Press-Button 'Continue'
} else {
    Press-Button 'Connect Home Assistant' -PointerClick:($Scenario -ne 'C')
}

function Complete-Setup {
    $null = Find-Control 'Skip for now'
    $null = Find-Control 'Copy device ID'
    $null = Find-Control 'Copy topic prefix'
    Write-Host 'Broker page reached'
    if ($Scenario -in 'B', 'C', 'F') { Start-Sleep -Milliseconds 800 }
    Press-Button 'Skip for now'
    Press-Button 'Done'
    $null = Find-Control 'Connect Home Assistant'
    Write-Host 'Displays page responsive again'
}

Complete-Setup
if ($Scenario -eq 'G') {
    foreach ($delay in 0, 2200) {
        Start-Sleep -Milliseconds $delay
        Press-Button 'Connect Home Assistant' -PointerClick
        Complete-Setup
    }
}

Write-Output "WINDOW-PASS $Scenario"
