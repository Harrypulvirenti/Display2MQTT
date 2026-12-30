"""Run the measurement code with recorded samples and the test host itself."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


def hosts():
    override = os.environ.get("DISPLAY2MQTT_PWSH")
    local = ROOT / ".tools/pwsh/pwsh"
    if override or local.is_file():
        return [override or str(local)]
    return [path for name in ("pwsh", "powershell") if (path := shutil.which(name))]


SHELLS = hosts()
LOAD = ". ./scripts/measure.ps1\n"


@unittest.skipUnless(SHELLS, "PowerShell unavailable. Set DISPLAY2MQTT_PWSH to run measurement tests.")
class Measurements(unittest.TestCase):
    def run_ps(self, code):
        for shell in SHELLS:
            with self.subTest(shell=shell), tempfile.TemporaryDirectory(dir=ROOT) as home:
                env = dict(os.environ, HOME=home, POWERSHELL_TELEMETRY_OPTOUT="1",
                           POWERSHELL_UPDATECHECK="Off")
                result = subprocess.run(
                    [shell, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
                     "-Command", "$ErrorActionPreference = 'Stop'\n" + code],
                    cwd=ROOT, env=env, capture_output=True, text=True, timeout=30)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout.strip(), "ok")

    def test_allowed_commands(self):
        self.run_ps(r"""
$tokens = $errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile(
    "$PWD/scripts/measure.ps1", [ref]$tokens, [ref]$errors)
if ($errors) { throw $errors[0] }
$allowed = 'Get-ItemProperty','Get-Item','Get-CimInstance','Get-Process','Start-Sleep','Write-Host',
           'Find-Installation','Read-Sample','Measure-Samples','Invoke-Measurement','Out-File'
$writes = 0
foreach ($node in $ast.FindAll({ $true }, $true)) {
    if ($node -is [System.Management.Automation.Language.CommandAst]) {
        $name = $node.GetCommandName()
        if ($name -notin $allowed -or $node.InvocationOperator -ne 'Unknown') { throw $node.Extent.Text }
        if ($name -eq 'Out-File') {
            $writes++
            if ($node.Extent.Text -ne 'Out-File -LiteralPath $OutputFile -NoClobber') { throw 'write' }
        }
        foreach ($arg in $node.CommandElements) {
            if ($arg.Splatted) { throw 'splat' }
            if ($arg -is [System.Management.Automation.Language.CommandParameterAst] -and
                $arg.ParameterName -notin 'LiteralPath','Name','Property','Filter','Id','ErrorAction','Seconds','NoClobber') {
                throw $arg.Extent.Text
            }
        }
    }
    if ($node -is [System.Management.Automation.Language.RedirectionAst]) { throw 'redirect' }
    if ($node -is [System.Management.Automation.Language.InvokeMemberExpressionAst] -and
        $node.Extent.Text -notin '[Diagnostics.Stopwatch]::StartNew()', '[Math]::Max($peak, $sample.Bytes)') {
        throw $node.Extent.Text
    }
}
if ($writes -ne 1) { throw 'output' }
'ok'
""")

    def test_installed_copy(self):
        self.run_ps(LOAD + r"""
$folder = "$env:LOCALAPPDATA\Programs\Display2MQTT"
function Get-ItemProperty($LiteralPath,$Name) {
    if ($LiteralPath -ne 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Display2MQTT_is1' -or
        ($Name -join ',') -ne 'InstallLocation,DisplayVersion') { throw 'registry' }
    @{InstallLocation="$folder\";DisplayVersion='1.2.3'}
}
function Get-Item { @{Length=555} }
function Get-CimInstance($ClassName,$Property,$Filter) {
    switch ("$ClassName/$($Property -join ',')") {
        'Win32_OperatingSystem/BuildNumber' { return @{BuildNumber='123'} }
        'Win32_Processor/Name' { return @{Name='Test CPU'} }
        'Win32_ComputerSystem/NumberOfLogicalProcessors' { return @{NumberOfLogicalProcessors=16} }
        'Win32_Process/ExecutablePath,CommandLine,ProcessId' {
            if ($Filter -eq "Name='display2mqtt-ui.exe'") {
                if ($denied) { throw 'unreadable' }
                @{ProcessId=4;ExecutablePath="$folder\display2mqtt-ui.exe"}
                if ($duplicate) { @{ProcessId=5;ExecutablePath="$folder\display2mqtt-ui.exe"} }
                return
            }
            if ($Filter -ne "Name='display2mqtt.exe'") { throw 'filter' }
        }
        default { throw 'unexpected CIM query' }
    }
    @{ProcessId=1;ExecutablePath='other\display2mqtt.exe';CommandLine='app daemon --background'}
    @{ProcessId=2;ExecutablePath="$folder\display2mqtt.exe";CommandLine='app daemon status'}
    $path = if (!$missing) { "$folder\display2mqtt.exe" }
    @{ProcessId=3;ExecutablePath=$path;CommandLine='"my app" daemon --background --config test'}
}
$info = Find-Installation
if ($info.Daemon.Id -ne 3 -or $info.Tray.Id -ne 4) { throw 'wrong copy' }
if ($info.Logical -ne 16 -or $info.Processor -ne 'Test CPU' -or $info.Build -ne '123') { throw 'machine' }
$duplicate = $missing = $true
$info = Find-Installation
if ($info.Tray.Id -or !$info.Tray.Ambiguous -or $info.Daemon.Id -or !$info.Daemon.Unreadable) { throw 'ambiguous or missing path' }
$denied = $true
if (!(Find-Installation).Tray.Unreadable) { throw 'inaccessible tray' }
'ok'
""")

    def test_first_sample_stops_before_sleep(self):
        self.run_ps(LOAD + r"""
function Find-Installation { @{Tray=$trayTarget;Daemon=$daemonTarget} }
function Start-Sleep { throw 'waited' }
function Read-Sample($target) {
    $script:reads++
    if ($target.Id -eq 1) { @{Id=1} }
}
$good = @{Id=1}
foreach ($case in @(
    @(@{},$good,'*tray*Start*'),
    @($good,@{},'*background program*Resume Home Assistant control*'),
    @(@{Id=2},$good,'*tray*64-bit Windows PowerShell*'),
    @($good,@{Unreadable=$true},'*background program*64-bit Windows PowerShell*'),
    @(@{Ambiguous=$true},$good,'*tray*extra*')
)) {
    $trayTarget,$daemonTarget,$expected = $case
    $script:reads = 0
    $message = @(Invoke-Measurement 6>&1)
    if ($reads -ne 2 -or $message.Count -ne 1 -or "$message" -notlike $expected) { throw "bad advice $message" }
}
'ok'
""")

    def test_progress_and_late_exit(self):
        self.run_ps(LOAD + r"""
function Find-Installation { @{Tray=1;Daemon=2;Logical=4} }
function Start-Sleep { $script:waits++ }
function Write-Host($line) { $script:messages += "$waits $line" }
function Read-Sample($target) {
    if (!$waits -or $target -eq 2) { @{Id=$target;Start=1;Cpu=1;Bytes=2} }
}
$script:waits = 0
$script:messages = @()
$report = @(Invoke-Measurement)
if ($messages.Count -ne 11 -or $messages[0] -notlike '0 *10 minutes*') { throw 'duration' }
for ($i=1; $i -le 10; $i++) {
    if ($messages[$i] -notlike "$($i*12) *$i of 10*") { throw 'minute' }
}
if ($report -like '*minute*' -or $report -notcontains 'Tray incomplete' -or
    $report -notcontains 'Combined incomplete' -or !($report -like 'Daemon CPU*')) { throw 'report' }
'ok'
""")

    def test_share_and_simultaneous_peak(self):
        self.run_ps(LOAD + r"""
$a = @(@{Id=1;Start=5;Cpu=7;Bytes=10}, @{Id=1;Start=5;Cpu=8;Bytes=50}, @{Id=1;Start=5;Cpu=9;Bytes=20})
$b = @(@{Id=2;Start=9;Cpu=1;Bytes=50}, @{Id=2;Start=9;Cpu=2;Bytes=20}, @{Id=2;Start=9;Cpu=3;Bytes=40})
$x = Measure-Samples $a 10 4
if ($x.Share -ne 5 -or $x.Peak -ne 50 -or $x.First -ne 10 -or $x.Last -ne 20) { throw 'single' }
$x = Measure-Samples $a 10 4 $b
if ($x.Share -ne 10 -or $x.Peak -ne 70 -or $x.First -ne 60 -or $x.Last -ne 60) { throw 'sum' }
'ok'
""")

    def test_incomplete(self):
        self.run_ps(LOAD + r"""
$s = @{Id=1;Start=5;Cpu=7;Bytes=10}
foreach ($bad in @($null, @{Id=2;Start=5;Cpu=8}, @{Id=1;Start=6;Cpu=8})) {
    $broken = @($s,$bad,$s)
    if (Measure-Samples $broken 10 4) { throw 'lost process' }
    if (Measure-Samples @($s,$s,$s) 10 4 $broken) { throw 'partial sum' }
}
'ok'
""")

    def test_two_samples_of_self(self):
        self.run_ps(LOAD + r"""
function Find-Installation {
    $p = Get-Process -Id $PID
    @{Version='1.2.3';Build='123';Processor='Test CPU';Logical=4
      Daemon=@{Id=$PID;Path=$p.Path;Size=123};Tray=@{Id=$PID;Path=$p.Path;Size=456}}
}
$lines = @(Invoke-Measurement 1 1 6>$null)
if ($lines -notcontains 'Samples: 2' -or !($lines -like 'Daemon CPU*') -or
    !($lines -like 'Tray CPU*') -or !($lines -like 'Combined CPU*')) {
    throw ($lines -join ',')
}
if (($lines -join ' ') -like "*$PWD*") { throw 'private path' }
'ok'
""")
