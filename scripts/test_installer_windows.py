"""Destructive only in a fresh, disposable Windows account. See development.md."""
import argparse
from contextlib import contextmanager
import faulthandler
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import threading
import time
import zipfile


def require(condition, reason):
    if not condition:
        raise RuntimeError(reason)


def step(name):
    print(name, flush=True)


def remaining(end):
    return max(0, end - time.monotonic())


def until(name, condition):
    step(name)
    limit = time.monotonic() + 30
    while not (result := condition()):
        require(remaining(limit), f"{name} timed out")
        time.sleep(0.1)
    return result


def tray_generation(state, *, pid=None, previous=None, stale=None):
    import msvcrt

    def locked(file):
        # Probe byte zero exclusively, even on the empty lifetime lock file.
        try:
            msvcrt.locking(file.fileno(), msvcrt.LK_NBLCK, 1)
        except PermissionError:
            return True
        msvcrt.locking(file.fileno(), msvcrt.LK_UNLCK, 1)
        return False

    try:
        path = state / "ui.pid"
        # Opening the leftover file on Windows can prevent its replacement.
        if stale is not None and os.path.samestat(stale, path.stat()):
            return None
        # instance.rs publishes ui.pid under a shared lease after taking ui.lock.
        # Probe the lease first so we never compete with a starting tray for ui.lock.
        with path.open("rb") as marker:
            if not locked(marker):
                return None
            match = re.fullmatch(rb"([0-9]+) ([0-9]+)\n", marker.read(64))
            if not match:
                return None
            owner, generation = map(int, match.groups())
            if not 0 < owner < 2**32 - 1 or not 0 < generation < 2**128:
                return None
            if (pid is not None and owner != pid) or generation == previous:
                return None
            with (state / "ui.lock").open("rb") as lifetime:
                return generation if locked(lifetime) else None
    except OSError:
        return None  # Missing or temporarily inaccessible during replacement.


class Deadline(TimeoutError):
    def __init__(self, name, code, readers):
        self.open = {key: t for key, t in readers.items() if t.is_alive()}
        super().__init__(f"{name} timed out, exit={code if code is not None else 'still running'}, "
                         f"open={','.join(self.open) or 'none'}")


def call(name, args, timeout, *, data=b"", expected=0, eof=None, action=None, env=None):
    step(name)
    end = time.monotonic() + timeout
    # Raw pipes avoid a buffered reader lock during interpreter shutdown.
    child = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                             stderr=subprocess.PIPE, bufsize=0, env=env)
    outputs = {}
    readers = {}

    def drain(key, pipe):
        with pipe:
            outputs[key] = pipe.read()

    try:
        for key in ("stdout", "stderr"):
            t = threading.Thread(target=drain, args=(key, getattr(child, key)), daemon=True)
            readers[key] = t
            t.start()
        with child.stdin:
            if data:  # Only the small synthetic password.
                require(child.stdin.write(data) == len(data), "short input")
        if action:
            action(end)
            end = min(end, time.monotonic() + 100)  # Dialog driver after the broker reply.
        try:
            code = child.wait(timeout=remaining(end))
        except subprocess.TimeoutExpired:
            raise Deadline(name, child.poll(), readers) from None
        if eof is not None:
            step(f"{name} exited {code}, waiting up to {eof}s for both pipe ends")
            end = min(end, time.monotonic() + eof)
        for t in readers.values():
            t.join(remaining(end))
        if any(t.is_alive() for t in readers.values()):
            raise Deadline(name, code, readers)
        require(len(outputs) == 2, f"{name} output read failed")
        require(code == expected, f"{name} exited {code}, expected {expected}")
        return outputs["stdout"]
    finally:
        if child.poll() is None:
            child.kill()
            child.wait(timeout=5)


def cli(folder, *args, data=b"", timeout=100, eof=None):
    name = " ".join(args[2:4] if args[0] == "--config" else args[:2])
    return json.loads(call(name, [folder / "display2mqtt.exe", "--json", *args],
                           timeout, data=data, eof=eof))


def restart(folder):
    result = cli(folder, "daemon", "restart", eof=3)
    require(result["running"] is True, "restart did not start daemon")
    status = cli(folder, "daemon", "status")
    require(status["running"] is True and status["started"] is True, "daemon exited before EOF check")
    step("Both pipes reached EOF and the daemon is still running")


def silent(name, program, refusal=False):
    step(name)
    # Setup supplies its own capture pipes to maintenance. Outer pipes could
    # reach the resumed daemon as unrelated handles, unlike a desktop launch.
    child = subprocess.Popen([program, "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"],
                             stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        code = child.wait(timeout=200)
    except subprocess.TimeoutExpired:
        child.kill()
        child.wait(timeout=5)
        raise TimeoutError(f"{name} timed out") from None
    require(code == (7 if refusal else 0), f"{name} exited {code}")


def processes(work, app, *, stop=False):
    # Both directories were absent before this run. Restrict PID cleanup to our
    # exact binaries and retain the process handle across the path check.
    script = r"""
$ErrorActionPreference = 'Stop'
foreach ($p in @(Get-Process -Name display2mqtt,display2mqtt-launcher,display2mqtt-ui -ErrorAction SilentlyContinue)) {
    try {
        $null = $p.Handle
        if ($p.Path -and (Split-Path -Parent $p.Path) -in @($env:TEST_WORK, $env:TEST_APP)) {
            Write-Output "$($p.Id) $($p.ProcessName)"
            if ($env:TEST_STOP -eq 'yes') {
                $p.Kill()
                if (!$p.WaitForExit(3000)) { throw 'process did not stop' }
            }
        }
    } catch { if (!$p.HasExited) { throw } }
}
exit 0
"""
    result = call("Stop remaining test processes" if stop else "List test processes",
                  ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", script], 15,
                  env=dict(os.environ, TEST_WORK=str(work), TEST_APP=str(app),
                           TEST_STOP="yes" if stop else "no"))
    rows = result.decode("ascii").splitlines()
    step(", ".join(rows) or "No test processes running")
    return {row.split()[1].lower() for row in rows}


@contextmanager
def cleanup_on_failure(work, app, config):
    try:
        yield
    except BaseException as failure:
        step(f"Failure: {failure}")
        try:
            active = processes(work, app)
            if "display2mqtt-ui" in active:
                call("Cleanup tray", [work / "display2mqtt-ui.exe", "--quit"], 10)
            if "display2mqtt" in active:
                status = cli(work, "daemon", "status", timeout=10)
                step(f"Daemon running={status['running']} started={status['started']}")
                if status["running"] and status["config_path"] and Path(status["config_path"]) == config:
                    cli(work, "daemon", "stop", timeout=35)
        except Exception as error:
            step(f"Orderly cleanup failed: {error}")
        finally:
            processes(work, app, stop=True)
        if isinstance(failure, Deadline):
            end = time.monotonic() + 3
            for key, reader in failure.open.items():
                reader.join(remaining(end))
                step(f"{key} reader finished after cleanup={not reader.is_alive()}")
        raise


def packet(conn, end):
    def read(size):
        data = bytearray()
        while len(data) < size:
            conn.settimeout(min(10, remaining(end)))
            part = conn.recv(size - len(data))
            require(part, "truncated packet")
            data.extend(part)
        return bytes(data)

    kind = read(1)
    size = 0
    for shift in range(0, 28, 7):
        digit = read(1)[0]
        size |= (digit & 127) << shift
        if digit < 128:
            require(size <= 65536, "unexpected packet size")
            return kind, read(size)
    raise RuntimeError("invalid packet")


def acknowledge(listener, topic, end):
    step("Wait for discovery removal")
    listener.settimeout(min(90, remaining(end)))
    conn, _ = listener.accept()
    with conn:
        require(packet(conn, end)[0] == b"\x10", "missing CONNECT")
        conn.settimeout(min(10, remaining(end)))
        conn.sendall(b"\x20\x02\x00\x00")
        kind, payload = packet(conn, end)
        prefix = len(topic).to_bytes(2, "big") + topic
        require(kind == b"\x33" and payload[:-2] == prefix, "expected empty retained QoS 1")
        conn.settimeout(min(10, remaining(end)))
        conn.sendall(b"\x40\x02" + payload[-2:])


def run(old, new, archive, work, *, desktop):
    import winreg
    base = Path(os.environ["LOCALAPPDATA"])
    app = base / "Programs/Display2MQTT"
    state = base / "Display2MQTT"
    config = Path(os.environ["APPDATA"]) / "Display2MQTT/config.toml"
    shortcut = Path(os.environ["APPDATA"]) / "Microsoft/Windows/Start Menu/Programs/Display2MQTT.lnk"
    key = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Display2MQTT_is1"
    ui = app / "display2mqtt-ui.exe"

    def registered():
        try:
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key):
                return True
        except FileNotFoundError:
            return False

    def removed():
        return not registered() and not shortcut.exists() and not app.exists()

    terms = app / "MICROSOFT-TERMS.txt"

    def installed(*, legacy=False):
        require(registered() and shortcut.is_file() and ui.is_file(), "missing installation")
        require((app / "Inno-LICENSE.txt").stat().st_size, "missing notice")
        if not legacy:
            require(expected_terms and terms.read_bytes() == expected_terms, "wrong Microsoft terms")

    def uninstall():
        silent("Silent uninstall", next(app.glob("unins*.exe")))
        until("Wait for removal", removed)

    step("Check disposable account and extract portable programs")
    require(removed() and not state.exists() and not config.parent.exists(), "use a fresh disposable account")
    require("DISPLAY2MQTT_MQTT_PASSWORD" not in os.environ, "unexpected override")
    work.mkdir()
    with zipfile.ZipFile(archive) as z:
        expected_terms = z.read(terms.name)
        for name in ["display2mqtt.exe", "display2mqtt-launcher.exe", ui.name, "example.toml"]:
            (work / name).write_bytes(z.read(name))
    with cleanup_on_failure(work, app, config), socket.socket() as listener:
        require(not cli(work, "startup", "status")["registered"], "unexpected Run entry")
        require(not cli(work, "daemon", "status")["running"], "unexpected running daemon")
        config.parent.mkdir()
        listener.bind(("127.0.0.1", 0))
        port = listener.getsockname()[1]
        text = (work / "example.toml").read_text().replace("broker.example", "127.0.0.1")
        text = text.replace("8883", str(port)).replace("tls = true", "tls = false")
        if old is not None:
            preview = [work / "display2mqtt.exe", "maintenance", "preview",
                       "--owner-pid", str(os.getpid()), "--app", app]
            for label, contents in [("missing settings", None),
                                    ("local settings", text.split("[mqtt]", 1)[0])]:
                if contents is not None:
                    config.write_text(contents, encoding="utf-8")
                require(call(label, preview, 15).splitlines() == [b"No MQTT"], "unexpected MQTT prompt")
            for label, contents in [("unreadable text", b"\xff"),
                                    ("invalid broker", text.replace("gaming-pc", "invalid/id").encode())]:
                config.write_bytes(contents)
                result = json.loads(call(label, [preview[0], "--json", *preview[1:]], 15, expected=3))
                require("Check file permissions and MQTT settings" in result["error"], "missing advice")
        config.write_text(text.replace("gaming-pc", "ci-installer"), encoding="utf-8")
        original = config.read_bytes()
        require(not cli(work, "config", "read")["password_stored"], "unexpected credential")
        cli(work, "config", "set-password", "--device-id", "ci-installer", data=b"fixture\n")

        if old is None:
            restart(work)
            cli(work, "daemon", "stop")
            require(cli(work, "daemon", "status")["running"] is False, "daemon did not stop")
            return

        cases = [(False, False), (True, False)]
        if desktop:
            cases.extend([(False, True), (True, True)])
        for daemon, tray in cases:
            step(f"Case daemon={daemon} tray={tray}")
            silent("Install older version", old)
            installed(legacy=True)
            # The synthetic old installer includes terms. A real earlier release may lack them.
            terms.unlink(missing_ok=True)
            require(not cli(app, "startup", "status")["registered"], "unexpected sign-in")
            if not daemon and not tray:
                # The third replacement cannot proceed while this handle denies deletion.
                files = [app / name for name in ("Display2MQTT.version", "display2mqtt.exe",
                                                 "display2mqtt-launcher.exe", ui.name)]
                before = [f.read_bytes() for f in files]
                with files[2].open("rb"):
                    silent("Refuse locked upgrade", new, refusal=True)
                    require([f.read_bytes() for f in files] == before, "partial locked update")
                    require(not terms.exists(), "failed upgrade left Microsoft terms")
            if daemon:
                restart(app)
            if tray:
                step("Start tray")
                marker = state / "ui.pid"
                stale = marker.stat() if marker.exists() else None
                child = subprocess.Popen([ui, "--tray"], stdin=subprocess.DEVNULL,
                                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                generation = until("Wait for tray", lambda: tray_generation(state, pid=child.pid, stale=stale))
                stale = marker.stat()
            previous = (app / "Display2MQTT.version").read_bytes()
            silent("Upgrade", new)
            installed()
            current = (app / "Display2MQTT.version").read_bytes()
            require(current != previous, "version unchanged")
            require(config.read_bytes() == original, "settings changed")
            require(cli(app, "config", "read")["password_stored"], "password lost")
            status = cli(app, "daemon", "status")
            require(status["running"] == daemon and status["started"] == daemon, "daemon state")
            if tray:
                until("Wait for restarted tray",
                      lambda: tray_generation(state, previous=generation, stale=stale))
            quit_result = call("Quit tray", [ui, "--quit"], 10)
            require(json.loads(quit_result)["was_running"] == tray, "tray state")
            if daemon:
                cli(app, "daemon", "stop")
            if not daemon and not tray:
                damaged = app / "display2mqtt.exe"
                damaged.write_bytes(b"damaged")
                silent("Repair CLI", new)
                require(damaged.read_bytes() == (work / damaged.name).read_bytes(), "CLI repair failed")
            ui.unlink()
            terms.write_bytes(b"damaged")
            silent("Repair UI and terms", new)
            installed()
            require(ui.read_bytes() == (work / ui.name).read_bytes(), "repair failed")
            silent("Refuse downgrade", old, refusal=True)
            require((app / "Display2MQTT.version").read_bytes() == current and
                    ui.read_bytes() == (work / ui.name).read_bytes(), "downgrade succeeded")
            uninstall()
            require(config.read_bytes() == original, "silent removal lost data")
            require(cli(work, "config", "read")["password_stored"], "silent removal lost password")

        custom = work / "custom file.toml"
        custom.write_bytes(original)
        cli(work, "--config", custom, "startup", "enable")
        silent("Migrate portable registration", new)
        installed()
        status = cli(app, "startup", "status")
        require(status["registered"] and not status["moved"] and Path(status["config_path"]) == custom,
                "ZIP registration was not migrated")
        if not desktop:
            uninstall()
            require(not cli(work, "startup", "status")["registered"], "Run entry remains")
            require(custom.read_bytes() == original, "custom settings changed")
            return

        topic = "homeassistant/device/display2mqtt_ci-installer/config"
        record = dict(schema_version=1, host="127.0.0.1", port=port, topic=topic, components={})
        (state / "entities.json").write_text(json.dumps(record))
        listener.listen()
        driver = Path(__file__).with_name("test_uninstall_dialogs.ps1")
        call("Desktop uninstall", ["powershell.exe", "-NoProfile", "-File", driver,
                                  next(app.glob("unins*.exe"))], 200,
             action=lambda end: acknowledge(listener, topic.encode(), end))
        until("Wait for removal", removed)
        require(custom.read_bytes() == original and not config.exists(), "settings scope")
        require(not cli(work, "--config", custom, "config", "read")["password_stored"], "credential")
        require(not cli(work, "startup", "status")["registered"], "Run entry remains")


if __name__ == "__main__":
    require(sys.platform == "win32", "Windows only")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", type=Path, nargs="+", help="[old new] archive work")
    parser.add_argument("--disposable-account", action="store_true", required=True)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--desktop", action="store_true")
    mode.add_argument("--hosted", action="store_true")
    mode.add_argument("--probe", action="store_true", help="only test restart from the portable ZIP")
    args = parser.parse_args()
    if len(args.paths) != (2 if args.probe else 4):
        parser.error("expected archive work" if args.probe else "expected old new archive work")
    paths = [path.resolve() for path in args.paths]
    faulthandler.dump_traceback_later(300 if args.probe else 1200, exit=True)
    try:
        run(*([None, None] if args.probe else []), *paths, desktop=args.desktop)
    finally:
        faulthandler.cancel_dump_traceback_later()
