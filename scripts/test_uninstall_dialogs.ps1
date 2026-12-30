# English disposable desktop only. Exercise the shipping confirmation UI.
param([Parameter(Mandatory)][string]$Uninstaller)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
$root = [System.Windows.Automation.AutomationElement]::RootElement
$any = [System.Windows.Automation.Condition]::TrueCondition
$children = [System.Windows.Automation.TreeScope]::Children
$descendants = [System.Windows.Automation.TreeScope]::Descendants
$invoke = [System.Windows.Automation.InvokePattern]::Pattern

function Confirm-InstallerDialog([string]$Expected, [string]$Label) {
    $deadline = (Get-Date).AddSeconds(45)
    while ((Get-Date) -lt $deadline) {
        foreach ($window in $root.FindAll($children, $any)) {
            if ($window.Current.Name -notlike '*Display2MQTT*') { continue }
            $controls = $window.FindAll($descendants, $any)
            $text = ($controls | ForEach-Object { $_.Current.Name }) -join ' '
            if ($text -notlike "*$Expected*") { continue }
            foreach ($control in $controls) {
                if ($control.Current.Name.Replace('&','') -eq $Label) {
                    $control.GetCurrentPattern($invoke).Invoke()
                    return
                }
            }
        }
        Start-Sleep -Milliseconds 150
    }
    throw "Missing uninstall confirmation for $Expected"
}

$process = Start-Process -FilePath $Uninstaller -ArgumentList '/NORESTART' -PassThru
Confirm-InstallerDialog 'completely remove' 'Yes'
Confirm-InstallerDialog 'Request removal from Home Assistant' 'Yes'
Confirm-InstallerDialog 'saved MQTT password' 'Yes'
Confirm-InstallerDialog 'Delete default settings' 'Yes'
Confirm-InstallerDialog 'Broker acknowledged receipt only' 'OK'
Confirm-InstallerDialog 'successfully removed' 'OK'
if (-not $process.WaitForExit(30000) -or $process.ExitCode -ne 0) { throw 'Removal failed' }
