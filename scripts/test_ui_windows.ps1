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

function Find-Control([string]$Label, $Condition = $button) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $seen = $false
    while ($timer.Elapsed.TotalSeconds -lt 15) {
        if ($process.HasExited) { throw "UI exited waiting for $Label" }
        try {
            foreach ($window in $root.FindAll($children, $mine)) {
                if ($window.Current.IsOffscreen) { continue }
                $seen = $true
                foreach ($element in $window.FindAll($descendants, $Condition)) {
                    $info = $element.Current
                    if (($info.Name -eq $Label -or $info.Name.StartsWith("$Label, ")) -and
                        $info.IsEnabled -and !$info.IsOffscreen -and !$info.BoundingRectangle.IsEmpty) {
                        return $element
                    }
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
    $element = Find-Control $Label
    if ($PointerClick) {
        $box = $element.Current.BoundingRectangle
        $x = [int]($box.Left + $box.Width / 2)
        $y = [int]($box.Top + $box.Height / 2)
        if (![Pointer]::SetCursorPos($x, $y)) { throw 'Input desktop unavailable' }
        Start-Sleep -Milliseconds 150
        $hit = [System.Windows.Automation.AutomationElement]::FromPoint([Windows.Point]::new($x,$y))
        if (!$hit -or $hit.Current.ProcessId -ne $UiProcess -or $hit.Current.Name -ne $Label) {
            throw 'Pointer target unavailable or covered'
        }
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
