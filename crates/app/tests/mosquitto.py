"""Black-box MQTT 3.1.1 test. Only children started here are signalled.

SIGKILL of this script cannot run cleanup. There is no portable parent-death
signal for Mosquitto, so use SIGINT or SIGTERM to interrupt the test.
"""
from contextlib import ExitStack
import json
import os
from pathlib import Path
import secrets
import signal
import socket
import subprocess as sp
import sys
import tempfile
import time

HOST = "127.0.0.1"
BASE = "display2mqtt/gaming-pc/"
COMMAND = BASE + "command"
RESULT = BASE + "result"
AVAIL = BASE + "availability"
DISCOVERY = "homeassistant/device/display2mqtt_gaming-pc/config"
MARKER = "fixture/stored"


# Defer interruption between spawning a child and registering its cleanup.
# Blocking the signals at OS level would also mask them in the child.
starting = False
pending = None


def interrupt(sig, _frame):
    global pending
    if starting:
        pending = sig
        return
    if sig == signal.SIGALRM:
        raise TimeoutError("Mosquitto test exceeded 48 seconds")
    raise SystemExit(128 + sig)


def child(stack, *args, **kwargs):
    global starting
    starting = True
    try:
        proc = stack.enter_context(sp.Popen(args, **kwargs))
        stack.callback(reap, proc)
    finally:
        starting = False
    if pending is not None:
        interrupt(pending, None)
    print(f"started {Path(args[0]).name} pid={proc.pid}", flush=True)
    return proc


def reap(proc):
    if proc.poll() is None:
        proc.kill()
    proc.wait()


def until(check, what):
    end = time.monotonic() + 8
    while not check():
        if time.monotonic() >= end:
            raise TimeoutError(what)
        time.sleep(0.025)


class Case:
    def __init__(self, exe, folder):
        self.root = Path(folder)
        self.password = secrets.token_hex(16)
        with socket.socket() as reservation:
            reservation.bind((HOST, 0))
            self.port = reservation.getsockname()[1]
        # Isolate both client option files, including on Mosquitto 2.0.
        env = dict(PATH=os.environ["PATH"], HOME=folder, XDG_CONFIG_HOME=folder,
                   APPDATA=folder, LOCALAPPDATA=folder, TMPDIR=folder)
        self.local = dict(cwd=folder, env=env, stdin=sp.DEVNULL, stderr=sp.DEVNULL)
        self.client = ["-h", HOST, "-p", str(self.port), "-V", "mqttv311", "-q", "1"]
        # Keep the generated password out of process arguments.
        for name in ("mosquitto_pub", "mosquitto_sub"):
            (self.root / name).write_text(f"-u fixture\n-P {self.password}\n")
        (self.root / "users").write_text(f"fixture:{self.password}\n")
        sp.run(["mosquitto_passwd", "-U", "users"], **self.local,
               stdout=sp.DEVNULL, timeout=5, check=True)
        profiles = (Path(__file__).resolve().parents[3] / "config/example.toml").read_text()
        profiles = profiles.split("[mqtt]")[0].replace(
            "[profiles.kvm]\nunattended = true", "[profiles.kvm]\nunattended = false")
        (self.root / "config.toml").write_text(profiles + f"""
[mqtt]
host = "{HOST}"
port = {self.port}
tls = false
device_id = "gaming-pc"
username = "fixture"
allow_restore = true
[mqtt.discovery]
enabled = true
""")
        self.cli = [exe, "--config", "config.toml", "--json"]

    def broker(self, stack, persist):
        (self.root / "broker.conf").write_text(
            f"listener {self.port} {HOST}\nallow_anonymous false\npassword_file users\n"
            f"persistence {'true' if persist else 'false'}\npersistence_location ./\n"
            "persistence_file fixture.db\n")
        proc = child(stack, "mosquitto", "-c", "broker.conf",
                     **self.local, stdout=sp.DEVNULL)

        def ready():
            assert proc.poll() is None, "test broker exited before listening"
            try:
                with socket.create_connection((HOST, self.port), timeout=0.25):
                    return True
            except ConnectionRefusedError:
                return False
        until(ready, "test broker did not start")
        return proc

    def daemon(self, stack, valid=True):
        password = self.password if valid else secrets.token_hex(16)
        opts = dict(self.local)
        del opts["stdin"]
        result = sp.run([*self.cli, "config", "set-password"], **opts,
                        input=password.encode(), stdout=sp.PIPE, check=True, timeout=5)
        assert password.encode() not in result.stdout
        return child(stack, *self.cli, "daemon", **self.local, stdout=sp.DEVNULL)

    def publish(self, topic, payload, retain=False):
        args = ["mosquitto_pub", *self.client, "-t", topic, "-m", payload]
        if retain:
            args.append("-r")
        sp.run(args, **self.local, check=True, timeout=4)

    def subscribe(self, *topics):
        args = ["mosquitto_sub", *self.client, "-F", "%r %t %p"]
        for topic in topics:
            args.extend(["-t", topic])
        return args

    def late(self, *topics):
        args = self.subscribe(*topics) + ["-C", str(len(topics)), "-W", "3"]
        lines = sp.check_output(args, **self.local, timeout=5).decode().splitlines()
        messages = {}
        for line in lines:
            retained, topic, payload = line.split(" ", 2)
            assert retained == "1", f"expected retained delivery on {topic}"
            messages[topic] = payload
        assert set(messages) == set(topics)
        return messages

    def snapshot(self):
        messages = self.late(DISCOVERY, BASE + "state", BASE + "diagnostics", AVAIL)
        assert messages[AVAIL] == "online"
        components = json.loads(messages[DISCOVERY])["components"]
        assert components["profile"]["options"] == ["gaming"]
        assert "restore" in components
        assert json.loads(messages[BASE + "diagnostics"])["session"] == "console"
        state = json.loads(messages[BASE + "state"])
        assert state["transitioning"] is False
        return state

    def observe(self, stack):
        # A retained marker is a subscription barrier, without a timing sleep.
        self.publish("fixture/ready", "ready", retain=True)
        args = self.subscribe(AVAIL, RESULT, COMMAND, "fixture/ready")
        self.sub = child(stack, *args, **self.local, stdout=sp.PIPE)
        assert self.receive("fixture/ready", "1") == "ready"

    def receive(self, expected, flag="0"):
        while True:
            line = self.sub.stdout.readline()
            assert line, "observer exited"
            retained, topic, payload = line.decode().rstrip("\n").split(" ", 2)
            if topic == expected and retained == flag:
                return payload

    def command(self, action, request, profile=None, retain=False):
        payload = dict(action=action, request_id=request)
        if profile:
            payload["profile"] = profile
        self.publish(COMMAND, json.dumps(payload), retain)
        if retain:
            # Even a retained publish is delivered live with RETAIN cleared.
            assert json.loads(self.receive(COMMAND)) == payload
        result = json.loads(self.receive(RESULT))
        assert result["request_id"] == request
        return result

    def run(self, stack, interrupt=False):
        broker = self.broker(stack, True)
        bad = self.daemon(stack, valid=False)
        log = self.root / "Display2MQTT/sim/daemon.log"
        until(lambda: log.exists() and "MQTT login refused" in log.read_text(),
              "wrong password was not rejected")
        stop(bad, signal.SIGINT)
        self.publish(MARKER, "survives", retain=True)
        # Seed an approved, state-changing request before the subscription.
        self.publish(COMMAND, json.dumps(dict(action="apply", profile="gaming",
                                             request_id="stored")), retain=True)
        self.observe(stack)
        daemon = self.daemon(stack)
        assert self.receive(AVAIL) == "online"
        rejection = json.loads(self.receive(RESULT))
        assert rejection["error"]["code"] == "retained_command"
        assert self.snapshot()["active_display_count"] == 2
        assert not (self.root / "Display2MQTT/sim/journal.json").exists()
        if interrupt:
            print(f"ready {self.port}", flush=True)
            signal.pause()
            raise AssertionError("expected interruption")
        self.exercise_commands()
        for persist in (True, False):
            broker = self.restart(stack, broker, daemon, persist)
        self.check_shutdown(stack, daemon)
        assert self.password not in log.read_text()
        stop(self.sub, signal.SIGTERM)
        stop(broker, signal.SIGTERM)

    def exercise_commands(self):
        # Replace the stored command with a harmless status. The live copy
        # reaches an existing subscription as an ordinary command.
        assert self.command("status", "live", retain=True)["success"]
        applied = self.command("apply", "apply", "gaming")
        assert applied["success"] and applied["changed"] and applied["actual_profile"] == "gaming"
        self.publish(BASE + "profile/set", "kvm")
        refused = json.loads(self.receive(RESULT))
        assert not refused["success"] and not refused["changed"] and refused["request_id"]
        assert refused["error"]["code"] == "profile_not_allowed"
        sp.run([*self.cli, "restore", "--extend"], **self.local, check=True,
               timeout=6, stdout=sp.DEVNULL)
        restored = self.command("restore", "restore")
        assert restored["success"] and restored["changed"] and restored["actual_profile"] == "gaming"
        self.publish(BASE + "profile/set", "gaming")
        plain = json.loads(self.receive(RESULT))
        assert plain["request_id"] and plain["success"] and not plain["changed"]
        assert plain["requested_profile"] == "gaming"

    def restart(self, stack, broker, daemon, persist):
        # Keep the daemon alive and freeze its reconnect until the new
        # observer is subscribed. Never mistake stored online for live.
        daemon.send_signal(signal.SIGSTOP)
        stop(self.sub, signal.SIGTERM)
        stop(broker, signal.SIGTERM)
        assert (self.root / "fixture.db").stat().st_size > 0
        broker = self.broker(stack, persist)
        if persist:
            assert self.late(MARKER)[MARKER] == "survives"
        else:
            probe = sp.run(self.subscribe(MARKER) + ["-W", "1", "-C", "1"],
                           **self.local, stdout=sp.PIPE, timeout=3)
            # mosquitto_sub uses 27 for a subscription timeout.
            assert probe.returncode == 27 and not probe.stdout, "expected empty store"
        self.observe(stack)
        daemon.send_signal(signal.SIGCONT)
        assert self.receive(AVAIL) == "online"
        if persist:
            assert json.loads(self.receive(RESULT))["error"]["code"] == "retained_command"
        assert self.snapshot()["profile"] == "gaming"
        assert self.command("status", f"restart-{persist}")["success"]
        return broker

    def check_shutdown(self, stack, daemon):
        assert daemon.poll() is None
        daemon.kill()
        assert daemon.wait(timeout=3) == -signal.SIGKILL
        assert self.receive(AVAIL) == "offline"
        assert self.late(AVAIL)[AVAIL] == "offline"
        daemon = self.daemon(stack)
        assert self.receive(AVAIL) == "online"
        stop(daemon, signal.SIGINT)
        assert self.receive(AVAIL) == "offline"
        assert self.late(AVAIL)[AVAIL] == "offline"


def stop(proc, sig):
    assert proc.poll() is None
    proc.send_signal(sig)
    code = proc.wait(timeout=5)
    assert code == 0, f"{Path(proc.args[0]).name} exited with {code}"


if __name__ == "__main__":
    os.umask(0o077)
    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGALRM):
        signal.signal(sig, interrupt)
    with tempfile.TemporaryDirectory(prefix="mosquitto-", dir=sys.argv[2]) as folder:
        print(f"isolated test directory {folder}", flush=True)
        with ExitStack() as children:
            signal.alarm(48)
            try:
                Case(sys.argv[1], folder).run(children, "--interrupt" in sys.argv)
            finally:
                signal.alarm(0)
                # Repeated interrupts must not abort ExitStack cleanup.
                signal.signal(signal.SIGINT, signal.SIG_IGN)
                signal.signal(signal.SIGTERM, signal.SIG_IGN)
