"""Run setup over loopback with HA's MQTT client and simulated Windows displays."""

import asyncio
from contextlib import ExitStack
import json
import os
from pathlib import Path
import socket
import subprocess
import time
from types import SimpleNamespace

import pytest
from homeassistant.components import mqtt
from homeassistant.exceptions import HomeAssistantError
from pytest_homeassistant.common import MockConfigEntry

ROOT = Path(__file__).resolve().parents[2]
HOST = "127.0.0.1"
BASE = "display2mqtt/desk"


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def start(stack, folder, *args):
    env = dict(PATH=os.environ["PATH"], HOME=str(folder), APPDATA=str(folder),
               LOCALAPPDATA=str(folder), TMPDIR=str(folder), XDG_CONFIG_HOME=str(folder))
    process = subprocess.Popen(args, cwd=folder, env=env, stdin=subprocess.DEVNULL,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    stack.callback(stop, process)
    print(f"{Path(args[0]).name} pid={process.pid} in {folder}")
    return process


async def wait_for(predicate):
    async with asyncio.timeout(8):
        while not predicate():
            await asyncio.sleep(.025)


@pytest.mark.parametrize("scenario", [
    "nothing", "no_answer", "ahead", "behind", "success", "discovery", "discovered", "qos2",
])
async def test_real_setup(hass, socket_enabled, enable_custom_integrations, tmp_path,
                          monkeypatch, scenario):
    from custom_components.display2mqtt import client

    hass.config.config_dir = str(tmp_path)
    (tmp_path / "configuration.yaml").write_text("{}")
    with ExitStack() as stack:
        with socket.socket() as reservation:
            reservation.bind((HOST, 0))
            port = reservation.getsockname()[1]
        config = f"listener {port} {HOST}\nallow_anonymous true\n"
        if scenario == "no_answer":
            # Keep the announcement and command path, drop only the reply.
            (tmp_path / "acl").write_text(f"topic deny {BASE}/result\ntopic readwrite #\n")
            config += "acl_file acl\n"
        (tmp_path / "broker.conf").write_text(config)
        broker = start(stack, tmp_path, "mosquitto", "-c", "broker.conf")

        def listening():
            assert broker.poll() is None
            with socket.socket() as probe:
                return probe.connect_ex((HOST, port)) == 0

        await wait_for(listening)
        profiles = (ROOT / "config/example.toml").read_text().split("[mqtt]")[0]

        def launch(discovery):
            (tmp_path / "config.toml").write_text(profiles + f"""
[mqtt]
host = "{HOST}"
port = {port}
device_id = "desk"
[mqtt.discovery]
enabled = {str(discovery).lower()}
""")
            return start(stack, tmp_path, ROOT / "target/debug/display2mqtt", "--config",
                         "config.toml", "daemon")

        daemon = launch(scenario == "discovery")
        entry = MockConfigEntry(domain="mqtt", version=2, minor_version=1, data={
            "broker": HOST, "port": port, "protocol": "5", "discovery": True,
            "discovery_prefix": "homeassistant"})
        entry.add_to_hass(hass)
        try:
            assert await hass.config_entries.async_setup(entry.entry_id)
            seen = []
            unsubscribe = await mqtt.async_subscribe(hass, "display2mqtt/#", seen.append, 1)
            try:
                await wait_for(lambda: any(m.topic == BASE + "/availability" and
                                           m.payload == "online" for m in seen))
                assert daemon.poll() is None
                await exercise(hass, scenario, seen, monkeypatch, client)
                if scenario == "ahead":
                    # The simulator persists every change, including rollbacks.
                    assert not (tmp_path / "Display2MQTT/sim/layout.json").exists()
                if scenario == "discovery":
                    await hass.async_add_executor_job(stop, daemon)
                    await wait_for(lambda: any(m.topic == BASE + "/availability" and
                                               m.payload == "offline" for m in seen))
                    seen.clear()
                    daemon = launch(False)
                    await wait_for(lambda: any(m.topic == BASE + "/availability" and
                                               m.payload == "online" for m in seen))
                    await exercise(hass, "success", seen, monkeypatch, client)
            finally:
                unsubscribe()
        finally:
            for domain in ("display2mqtt", "mqtt"):
                for item in hass.config_entries.async_entries(domain):
                    await hass.config_entries.async_unload(item.entry_id)


async def exercise(hass, scenario, seen, monkeypatch, client):
    flow = hass.config_entries.flow

    def cards():
        return flow.async_progress_by_handler("display2mqtt")

    if scenario == "discovered":
        await wait_for(cards)
        assert cards()[0]["context"]["source"] == "mqtt"
    elif scenario != "discovery":
        await wait_for(cards)
        for card in cards():
            flow.async_abort(card["flow_id"])

    if scenario in ("ahead", "behind"):
        # Shift only HA's issued_at. The daemon still checks its real clock.
        delta = -60 if scenario == "ahead" else 60
        monkeypatch.setattr(client, "time", SimpleNamespace(
            time_ns=lambda: time.time_ns() + delta * 10**9))

    device = "missing" if scenario == "nothing" else "desk"
    step = await flow.async_init("display2mqtt", context={"source": "user"},
                                 data={"device_id": device, "topic_prefix": "display2mqtt"})
    assert step.get("step_id") == "confirm", step.get("reason")
    remove = None
    if scenario == "qos2":
        remove = await mqtt.async_subscribe(hass, BASE + "/result", lambda msg: None, 2)
    try:
        done = await flow.async_configure(step["flow_id"], {})
        entries = hass.config_entries.async_entries("display2mqtt")
        commands = [json.loads(m.payload) for m in seen if m.topic.endswith("/command")]
        if scenario in ("nothing", "discovery"):
            assert done["reason"] == scenario
            assert not entries and not commands
            return
        assert done["type"] == "create_entry", done.get("reason")
        assert len(entries) == 1 and entries[0].unique_id == BASE and not cards()
        assert entries[0].options["layouts"] == {"gaming": "gaming", "kvm": "kvm"}
        assert [c["action"] for c in commands] == ["status"]
        assert done.get("description") == {"ahead": "stale", "no_answer": "no_answer"}.get(scenario)
        if scenario in ("ahead", "no_answer"):
            assert done["description_placeholders"]["base"] == BASE
        if scenario == "ahead":
            pc = entries[0].runtime_data
            await wait_for(lambda: pc.online and pc.subscribed and pc.displays and pc.approved)
            before = pc.displays.copy()
            assert before == {"direct_dp": True, "kvm_hdmi": True}
            with pytest.raises(HomeAssistantError) as error:
                await hass.services.async_call("button", "press",
                    {"entity_id": "button.desk_gaming"}, blocking=True)
            assert error.value.translation_key == "stale"
            results = [json.loads(m.payload) for m in seen if m.topic == BASE + "/result"]
            assert [(r["action"], r["error"]["code"], r["changed"]) for r in results] == [
                ("status", "stale", False), ("apply", "stale", False)]
            assert pc.displays == before
    finally:
        if remove:
            remove()
