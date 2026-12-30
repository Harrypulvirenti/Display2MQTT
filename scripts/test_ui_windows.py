"""Run only on a fresh hosted desktop. Never request a real layout change."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import zipfile

HERE = Path(__file__).resolve().parent
CLI = "display2mqtt.exe"
UI = "display2mqtt-ui.exe"

SETTINGS = """
[displays.dp]
technology = "displayport"
[displays.hdmi]
technology = "hdmi"
[profiles.Desk]
off = ["hdmi"]
[[profiles.Desk.on]]
display = "dp"
primary = true
resolution = "1920x1080"
refresh = "60"
[profiles.Cable]
off = ["dp"]
[[profiles.Cable.on]]
display = "hdmi"
primary = true
resolution = "1920x1080"
refresh = "60"
[[profiles.Both.on]]
display = "dp"
primary = true
resolution = "1920x1080"
refresh = "60"
[[profiles.Both.on]]
display = "hdmi"
resolution = "1920x1080"
refresh = "60"
"""


def sibling(work, replies):
    # Compile outside the archive, installer and Cargo workspace. Only the
    # fixture sits beside the UI during clean setup and confirmation tests.
    shutil.copyfile(HERE / "ui_sibling.rs", work / "ui_sibling.rs")
    fixture = json.loads((HERE.parent / "crates/app/tests/fixtures/settings.json").read_bytes())
    dp, hdmi = fixture["displays"]["displays"]
    replies["preview"] = fixture["preview"]
    replies["before"] = dict(profile="Both", displays=[dp, hdmi])
    replies["after"] = dict(profile="Desk", displays=[dp, dict(hdmi, active=False, mode=None)])
    for name, reply in replies.items():
        fields = {k: v for k, v in reply.items() if k not in ("schema_version", "exit_code")}
        (work / f"{name}.json").write_text(json.dumps(fields)[1:-1], encoding="ascii")
    subprocess.run(["rustc", "--edition=2024", "-Dwarnings", "ui_sibling.rs", "-o", CLI],
                   cwd=work, check=True, timeout=90)


def prepare(archive, work, env, scenario):
    digest = hashlib.sha256(archive.read_bytes()).digest()
    original = work / "original"
    original.mkdir()
    with zipfile.ZipFile(archive) as z:
        z.extract(UI, work)
        z.extract(CLI, original)
    config = Path(env["APPDATA"]) / "Display2MQTT/config.toml"
    Path(env["APPDATA"]).mkdir()
    if scenario != "E":
        config.parent.mkdir()
        config.write_text(SETTINGS, encoding="ascii")

    def read(*args):
        return json.loads(subprocess.check_output(
            [original / CLI, "--json", *args], env=env, timeout=15))

    doc = read("config", "read")
    if scenario == "E":
        if config.exists() or doc["settings"] is not None:
            raise RuntimeError("Expected first run without settings")
    elif set(doc["profile_order"]) != {"Desk", "Cable", "Both"} or doc["effective_mqtt"] is not None:
        raise RuntimeError("Unexpected configuration")
    if read("daemon", "status")["running"] is not False:
        raise RuntimeError("Expected stopped daemon")
    if scenario in ("E", "F"):
        sibling(work, dict(version=read("--version"), path=read("config", "path")))
    else:
        shutil.copyfile(original / CLI, work / CLI)
    if hashlib.sha256(archive.read_bytes()).digest() != digest:
        raise RuntimeError("Probe changed the portable archive")


def exception_code(pid):
    # Event 1000 can arrive late or be absent. Never print the event or paths.
    command = r"""
    $filter = @{LogName='Application'; ProviderName='Application Error'; Id=1000;
                StartTime=(Get-Date).AddMinutes(-3)}
    foreach ($event in (Get-WinEvent -FilterHashtable $filter -ErrorAction SilentlyContinue)) {
        $fields = @{}
        foreach ($data in ([xml]$event.ToXml()).Event.EventData.Data) {
            $fields[$data.Name] = $data.'#text'
        }
        if ($fields.AppName -eq 'display2mqtt-ui.exe' -and
            [int]$fields.ProcessId -eq TARGET_PID -and
            $fields.ExceptionCode -match '^(0x)?[0-9a-f]{8}$') {
            Write-Host "Application Error 1000 exception $($fields.ExceptionCode)"
            break
        }
    }
    """
    try:
        subprocess.run(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
                        command.replace("TARGET_PID", str(pid))], timeout=8, stderr=subprocess.DEVNULL)
    except (OSError, subprocess.TimeoutExpired):
        print("Application event unavailable")


def exercise(archive, work, scenario):
    local = work / "local"
    local.mkdir()
    env = dict(os.environ, APPDATA=str(work / "roaming"), LOCALAPPDATA=str(local))
    prepare(archive, work, env, scenario)
    log = local / "Display2MQTT/ui-panic.log"
    ui = subprocess.Popen([work / UI], cwd=work, env=env)
    print(f"Scenario {scenario}, UI pid={ui.pid}", flush=True)
    try:
        driver = subprocess.run(
            ["powershell.exe", "-NoProfile", "-NonInteractive", "-File",
             HERE / "test_ui_windows.ps1", str(ui.pid), scenario],
            cwd=work, stdout=subprocess.PIPE, timeout=75)
        print(driver.stdout.decode("ascii", "replace"), end="", flush=True)
        driver.check_returncode()
        if driver.stdout.splitlines()[-1:] != [f"WINDOW-PASS {scenario}".encode("ascii")]:
            raise RuntimeError(f"Missing or incorrect completion marker for scenario {scenario}")
        if ui.poll() is not None or (log.exists() and log.stat().st_size):
            raise RuntimeError("UI exited or panicked")
        if scenario == "E":
            saved = json.loads(subprocess.check_output(
                [work / "original" / CLI, "--json", "config", "read"], env=env, timeout=15))
            if len(saved["profile_order"]) != 3 or saved["effective_mqtt"] is not None:
                raise RuntimeError("Clean setup did not save three local profiles")
        subprocess.run([work / UI, "--quit"], cwd=work, env=env,
                       check=True, timeout=12, stdout=subprocess.DEVNULL)
        if ui.wait(timeout=10) != 0:
            raise RuntimeError("Unexpected UI exit")
    finally:
        if ui.poll() is None:
            print("UI still running at harness failure", flush=True)
            ui.kill()
            ui.wait(timeout=10)
        else:
            print(f"UI exit 0x{ui.returncode & 0xffffffff:08X}", flush=True)
            if ui.returncode:
                exception_code(ui.pid)
        if log.exists() and log.stat().st_size:
            with log.open("rb") as f:
                print("UI panic", f.read(160).decode("ascii", "replace").strip(), flush=True)
            raise RuntimeError("Panic record present")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scenario", choices=["B", "C", "D", "E", "F", "G"])
    args = parser.parse_args()
    if os.name != "nt" or os.environ.get("GITHUB_ACTIONS") != "true":
        parser.error("Requires a disposable Windows Actions runner")
    archive, = Path("portable").glob("Display2MQTT-*.zip")
    with tempfile.TemporaryDirectory() as folder:
        exercise(archive.resolve(), Path(folder), args.scenario)
