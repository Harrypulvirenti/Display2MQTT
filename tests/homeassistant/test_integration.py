"""Exercise the integration with Home Assistant and simulated MQTT traffic."""

import asyncio
import json
from pathlib import Path
import time
import tomllib
from unittest.mock import patch

import pytest
import yaml
from homeassistant.components import mqtt
from homeassistant.components.automation.config import async_validate_config_item
from homeassistant.components.mqtt.const import MQTT_PROCESSED_SUBSCRIPTIONS
from homeassistant.exceptions import HomeAssistantError
from homeassistant.helpers import issue_registry as ir
from homeassistant.helpers.dispatcher import async_dispatcher_send
from homeassistant.helpers.service_info.mqtt import MqttServiceInfo
from pytest_homeassistant.common import MockConfigEntry, async_fire_mqtt_message

DOMAIN = "display2mqtt"
BASE = "display2mqtt/desk"
DIAG = dict(schema_version=1, version="0.1.0", session="console", last_transition_ms=223,
            last_error=None, last_error_ts=None, ts=1767225600223, discovery=False,
            profiles=["A-B", "A B", "Extra"], allow_restore=True)
STATE = dict(schema_version=1, device_id="desk", profile="A-B", transitioning=False,
             active_display_count=1, primary_display="dp", unknown_active_displays=0,
             last_request_id=None, ts=1767225600223,
             displays=[dict(id="dp", technology="displayport", available=True, active=True,
                            primary=True, width=1920, height=1080, refresh_hz=60.0,
                            refresh="60/1", hdr_enabled=False)])


def test_version():
    manifest = json.loads(Path("custom_components/display2mqtt/manifest.json").read_text())
    workspace = tomllib.loads(Path("Cargo.toml").read_text())["workspace"]
    assert manifest["version"] == workspace["package"]["version"]


def send(hass, topic, data, retain=False):
    payload = data if isinstance(data, (bytes, str)) else json.dumps(data)
    async_fire_mqtt_message(hass, f"{BASE}/{topic}", payload, 1, retain)


def result(command, error=None):
    return dict(schema_version=1, request_id=command["request_id"], action=command["action"],
                requested_profile=command.get("profile"), actual_profile="A-B",
                success=error is None, changed=False, duration_ms=10, ts=1767225600223,
                error={"code": error, "message": "synthetic"} if error else None)


@pytest.fixture
async def pc(hass, mqtt_mock):
    entry = MockConfigEntry(domain=DOMAIN, title="desk", data={"base": BASE}, unique_id=BASE,
                            options={"layouts": {"A-B": "Work", "A B": "Play"}})
    entry.add_to_hass(hass)
    assert await hass.config_entries.async_setup(entry.entry_id)
    async_dispatcher_send(hass, MQTT_PROCESSED_SUBSCRIPTIONS, [(BASE + "/result", 1)])
    send(hass, "state", STATE)
    send(hass, "availability", "online")
    send(hass, "diagnostics", DIAG)
    await hass.async_block_till_done()
    return entry


async def test_entities(hass, pc, device_registry):
    layout = "select.desk_layout"
    assert hass.states.get(layout).state == "Work"
    assert hass.states.get(layout).attributes["options"] == ["Work", "Play"]
    assert hass.states.is_state("binary_sensor.desk_dp", "on")
    assert len(device_registry.devices) == 1
    send(hass, "diagnostics", dict(DIAG, profiles=["A B"], allow_restore=False, last_error="busy"))
    await hass.async_block_till_done()
    assert hass.states.is_state("button.desk_work", "unavailable")
    assert hass.states.is_state(layout, "unknown")
    assert hass.states.is_state("sensor.desk_last_error", "busy")
    assert hass.states.get("button.desk_restore") is None
    send(hass, "diagnostics", DIAG)
    send(hass, "state", dict(STATE, profile="Extra"))
    await hass.async_block_till_done()
    assert hass.states.is_state(layout, "unknown")
    assert not hass.states.is_state("button.desk_work", "unavailable")
    assert hass.states.get("button.desk_restore")
    send(hass, "diagnostics", dict(DIAG, discovery=True))
    await hass.async_block_till_done()
    assert ir.async_get(hass).async_get_issue(DOMAIN, pc.entry_id)
    send(hass, "diagnostics", DIAG)
    await hass.async_block_till_done()
    assert not ir.async_get(hass).async_get_issue(DOMAIN, pc.entry_id)


async def test_bad_messages(hass, pc, caplog):
    for bad in [b"\xff", "{", "[]", "[" * 2000, b" " * 1048576 + json.dumps(STATE).encode(),
                dict(STATE, ts=float("nan")), dict(STATE, device_id="changed", profile="A B"), dict(STATE, displays=[{}]),
                dict(STATE, schema_version=True, profile=None), dict(STATE, profile="\ud800")]:
        send(hass, "state", bad)
    await hass.async_block_till_done()
    assert hass.states.is_state("select.desk_layout", "Work")
    assert caplog.text.count("Ignoring invalid state") == 1
    send(hass, "state", STATE)
    send(hass, "state", "{}")
    await hass.async_block_till_done()
    assert caplog.text.count("Ignoring invalid state") == 2


async def test_commands(hass, pc):
    commands = []

    async def publish(_, topic, payload, qos, retain):
        assert topic == BASE + "/command" and qos == 1 and retain is False
        commands.append(json.loads(payload))

    with patch.object(mqtt, "async_publish", publish):
        first = asyncio.create_task(hass.services.async_call(
            "select", "select_option", {"entity_id": "select.desk_layout", "option": "Play"}, blocking=True))
        second = asyncio.create_task(hass.services.async_call(
            "button", "press", {"entity_id": "button.desk_restore"}, blocking=True))
        async with asyncio.timeout(2):
            while len(commands) < 2:
                await asyncio.sleep(.01)
        apply, restore = sorted(commands, key=lambda cmd: cmd["action"])
        assert apply["profile"] == "A B" and restore["action"] == "restore"
        assert apply["request_id"] != restore["request_id"]
        assert abs(apply["issued_at"] - time.time() * 1000) < 3000
        send(hass, "result", dict(result(apply), request_id="other"))
        send(hass, "result", dict(result(apply), requested_profile="A-B"))
        send(hass, "result", dict(result(apply), success=1))
        send(hass, "result", result(apply), retain=True)
        send(hass, "result", result(restore, "rolled_back"))
        with pytest.raises(HomeAssistantError, match="rolled_back"):
            await second
        assert not first.done()
        send(hass, "result", result(apply))
        await first
        assert hass.states.is_state("select.desk_layout", "Work")
        assert len(commands) == 2


async def test_disconnect_reload_timeout(hass, pc):
    old = pc.runtime_data
    with patch.object(mqtt, "async_publish") as publish:
        with patch("custom_components.display2mqtt.client.TIMEOUT", .01):
            with pytest.raises(HomeAssistantError):
                await old.command("apply", "A-B")
        send(hass, "result", result(json.loads(publish.call_args.args[2])))
        waiting = asyncio.create_task(old.command("apply", "A B"))
        await asyncio.sleep(0)
        async_dispatcher_send(hass, mqtt.MQTT_CONNECTION_STATE, False)
        with pytest.raises(HomeAssistantError):
            await waiting
        assert hass.states.is_state("select.desk_layout", "unavailable")
        async_dispatcher_send(hass, mqtt.MQTT_CONNECTION_STATE, True)
        async_dispatcher_send(hass, MQTT_PROCESSED_SUBSCRIPTIONS, [(BASE + "/result", 1)])
        send(hass, "availability", "online")
        send(hass, "diagnostics", DIAG)
        send(hass, "state", STATE)
        await hass.async_block_till_done()
        waiting = asyncio.create_task(old.command("apply", "A-B"))
        await asyncio.sleep(0)
        await hass.config_entries.async_reload(pc.entry_id)
        with pytest.raises(HomeAssistantError):
            await waiting
        assert publish.call_count == 3
        assert not old.pending
        send(hass, "diagnostics", DIAG)
        send(hass, "state", dict(STATE, profile="A B"))
        send(hass, "availability", "online")
        await hass.async_block_till_done()
        assert hass.states.is_state("select.desk_layout", "Play")
        assert not old.online
        assert await hass.config_entries.async_unload(pc.entry_id)


async def test_options(hass, pc):
    flow = hass.config_entries.options
    step = await flow.async_init(pc.entry_id)

    async def submit(data):
        return await flow.async_configure(step["flow_id"], data)

    step = await submit({"profiles": ["A-B", "A B"]})
    step = await submit({"name": "Office"})
    step = await submit({"name": "offICE"})
    assert step["errors"]
    step = await submit({"name": "Games"})
    await hass.async_block_till_done()
    assert pc.options["layouts"] == {"A-B": "Office", "A B": "Games"}
    assert hass.states.get("button.desk_work").name.endswith("Office")


@pytest.mark.parametrize(("availability", "updates", "reason"), [
    ("offline", {}, "offline"), ("online", {"schema_version": 2}, "schema"),
    ("online", {"profiles": None}, "update"), ("online", {"discovery": True}, "discovery"),
    ("online", {}, None)])
async def test_setup(hass, mqtt_mock, availability, updates, reason):
    flow = hass.config_entries.flow
    if reason:
        step = await flow.async_init(DOMAIN, context={"source": "user"},
                                     data={"device_id": "desk", "topic_prefix": DOMAIN})
    else:
        info = MqttServiceInfo(topic=BASE + "/diagnostics", payload=json.dumps(DIAG), qos=1,
                               retain=True, subscribed_topic=DOMAIN + "/+/diagnostics", timestamp=0)
        step = await flow.async_init(DOMAIN, context={"source": "mqtt"}, data=info)
    assert step["step_id"] == "confirm"

    async def reply(_, topic, payload, **kwargs):
        command = json.loads(payload)
        assert command["action"] == "status"
        send(hass, "result", result(command))

    with patch.object(mqtt, "async_publish", reply):
        task = asyncio.create_task(flow.async_configure(step["flow_id"], {}))
        await asyncio.sleep(.05)
        async_dispatcher_send(hass, MQTT_PROCESSED_SUBSCRIPTIONS, [(BASE + "/result", 1)])
        send(hass, "diagnostics", dict(DIAG, **updates))
        send(hass, "availability", availability)
        completed = await task
    if reason:
        assert completed["reason"] == reason
    else:
        assert completed["result"].unique_id == BASE


@pytest.fixture(autouse=True)
def simulated_transport():
    # The mocked Paho socket has no network keepalive loop.
    with patch.object(mqtt.MQTT, "_async_start_misc_periodic"):
        yield


async def test_unload_during_publish(hass, pc, mqtt_mock):
    client = pc.runtime_data
    started = asyncio.Event()

    async def stalled(*args, **kwargs):
        started.set()
        await asyncio.Event().wait()

    with patch.object(mqtt, "async_publish", stalled):
        task = asyncio.create_task(client.command("apply", "A-B"))
        await started.wait()
        assert await hass.config_entries.async_unload(pc.entry_id)
        with pytest.raises(HomeAssistantError):
            await asyncio.wait_for(task, .2)
    assert not client.pending
    for topic in ("result", "diagnostics", "availability", "state"):
        assert not mqtt_mock.is_active_subscription(f"{BASE}/{topic}")


async def test_options_remove(hass, pc):
    flow = hass.config_entries.options
    step = await flow.async_init(pc.entry_id)
    await flow.async_configure(step["flow_id"], {"profiles": []})
    await hass.async_block_till_done()
    assert hass.states.get("button.desk_work") is None


async def test_invalid_diagnostics(hass, pc):
    for changes in ({"profiles": ["A B", "A B"]}, {"allow_restore": 1},
                    {"last_error": []}, {"profiles": ["日" * 22]}, {"discovery": []}):
        send(hass, "diagnostics", dict(DIAG, **changes))
    send(hass, "availability", "OFFLINE")
    await hass.async_block_till_done()
    assert hass.states.is_state("select.desk_layout", "Work")
    assert pc.runtime_data.diagnostic == DIAG
    send(hass, "availability", "offline")
    await hass.async_block_till_done()
    assert hass.states.is_state("select.desk_layout", "unavailable")


async def test_no_answer(hass, mqtt_mock):
    flow = hass.config_entries.flow
    step = await flow.async_init(DOMAIN, context={"source": "user"},
                                 data={"device_id": "desk", "topic_prefix": DOMAIN})
    with patch("custom_components.display2mqtt.config_flow.SETUP_TIMEOUT", .1):
        task = asyncio.create_task(flow.async_configure(step["flow_id"], {}))
        await asyncio.sleep(.02)
        async_dispatcher_send(hass, MQTT_PROCESSED_SUBSCRIPTIONS, [(BASE + "/result", 1)])
        send(hass, "availability", "online")
        send(hass, "diagnostics", DIAG)
        assert (await task)["reason"] == "offline"
    assert not mqtt_mock.is_active_subscription(BASE + "/result")


async def test_manual_identity(hass, pc):
    flow = hass.config_entries.flow

    async def manual(prefix, device):
        return await flow.async_init(DOMAIN, context={"source": "user"},
                                     data={"topic_prefix": prefix, "device_id": device})

    assert (await manual(DOMAIN, "desk"))["reason"] == "already_configured"
    assert (await manual("office/+", "desk"))["errors"]
    assert (await manual("office", "desk/other"))["errors"]
    assert (await manual("office/floor", "desk"))["step_id"] == "confirm"
    assert (await manual(DOMAIN, "new-desk"))["step_id"] == "confirm"


async def test_refusal(hass, pc):
    async def refuse(_, topic, payload, **kwargs):
        command = json.loads(payload)
        assert command["profile"] == "A-B"
        send(hass, "result", result(command, "display_missing"))

    with patch.object(mqtt, "async_publish", refuse):
        with pytest.raises(HomeAssistantError, match="missing display"):
            await hass.services.async_call("button", "press", {"entity_id": "button.desk_work"},
                                           blocking=True)


async def test_invalid_result(hass, pc):
    async def reply(_, topic, payload, **kwargs):
        command = json.loads(payload)
        send(hass, "result", dict(result(command), duration_ms=-1))
        send(hass, "result", result(command, "busy"))

    with patch.object(mqtt, "async_publish", reply):
        with pytest.raises(HomeAssistantError, match="busy"):
            await pc.runtime_data.command("apply", "A-B")


async def test_kvm_example(hass):
    guide = Path("docs/home-assistant.md").read_text()
    example = guide.split("## Follow a KVM switch")[1].split("```yaml")[1].split("```")[0]
    assert await async_validate_config_item(hass, "automation", yaml.safe_load(example))
