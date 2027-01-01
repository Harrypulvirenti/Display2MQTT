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
from homeassistant.components.script.config import async_validate_config_item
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
                requested_profile=command.get("profile"), actual_profile=command.get("profile", "A-B"),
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
    ("online", {"profiles": []}, None), ("online", {}, None)])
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

    with patch.object(mqtt, "async_publish", reply), \
            patch("custom_components.display2mqtt.config_flow.SETUP_TIMEOUT", .4):
        task = asyncio.create_task(flow.async_configure(step["flow_id"], {}))
        await asyncio.sleep(.05)
        async_dispatcher_send(hass, MQTT_PROCESSED_SUBSCRIPTIONS, [(BASE + "/result", 1)])
        send(hass, "diagnostics", dict(DIAG, **updates))
        send(hass, "availability", availability)
        completed = await task
    if reason:
        assert completed["reason"] == reason
    else:
        entry = completed["result"]
        assert entry.unique_id == BASE
        initial = updates.get("profiles", DIAG["profiles"])
        if not initial:
            assert completed["description"] == "no_layouts"
            for language in ("en", "it"):
                path = Path(f"custom_components/display2mqtt/translations/{language}.json")
                assert "Display2MQTT" in json.loads(path.read_text())["config"]["create_entry"]["no_layouts"]
        assert entry.options["layouts"] == {p: p for p in initial}
        await hass.async_block_till_done()
        send(hass, "availability", "online")
        send(hass, "diagnostics", dict(DIAG, profiles=initial + ["Later"]))
        await hass.async_block_till_done()
        assert hass.states.get("select.desk_layout").attributes["options"] == initial
        assert hass.states.get("button.desk_later") is None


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


@pytest.mark.parametrize("event,reason", [
    ("silence", "nothing"), ("online", "missing_diagnostics"),
    ("diagnostics", "missing_availability"), ("disconnect", "disconnected"),
    ("offline", "offline"),
])
async def test_setup_announcement(hass, mqtt_mock, event, reason):
    flow = hass.config_entries.flow
    step = await flow.async_init(DOMAIN, context={"source": "user"},
                                 data={"device_id": "desk", "topic_prefix": DOMAIN})
    with patch("custom_components.display2mqtt.config_flow.SETUP_TIMEOUT", .15), \
            patch.object(mqtt, "async_publish") as publish:
        task = asyncio.create_task(flow.async_configure(step["flow_id"], {}))
        await asyncio.sleep(.02)
        if event == "disconnect":
            async_dispatcher_send(hass, mqtt.MQTT_CONNECTION_STATE, False)
            send(hass, "diagnostics", DIAG)
        elif event == "diagnostics":
            send(hass, "diagnostics", DIAG)
        elif event != "silence":
            send(hass, "availability", event)
        done = await task
        assert done["reason"] == reason
        assert done["description_placeholders"]["base"] == BASE
        publish.assert_not_called()
    assert not mqtt_mock.is_active_subscription(BASE + "/result")


@pytest.mark.parametrize("reply,description", [
    ("busy", "refused"), ("stale", "stale"), ("silence", "no_answer"),
    ("lost_during_publish", "disconnected"),
    ("disconnect", "disconnected"), ("offline", "offline"), ("discovery", "discovery"),
])
async def test_setup_probe(hass, mqtt_mock, reply, description):
    flow = hass.config_entries.flow
    step = await flow.async_init(DOMAIN, context={"source": "user"},
                                 data={"device_id": "desk", "topic_prefix": DOMAIN})

    async def respond(_, topic, payload, **kwargs):
        command = json.loads(payload)
        if reply == "lost_during_publish":
            connected.return_value = False
            raise HomeAssistantError("publish failed")
        if reply == "disconnect":
            async_dispatcher_send(hass, mqtt.MQTT_CONNECTION_STATE, False)
        elif reply == "offline":
            send(hass, "availability", "offline")
        elif reply == "discovery":
            send(hass, "diagnostics", dict(DIAG, discovery=True))
            send(hass, "result", result(command))
        elif reply != "silence":
            send(hass, "result", result(command, reply))

    with patch("custom_components.display2mqtt.config_flow.SETUP_TIMEOUT", .2), \
            patch("custom_components.display2mqtt.config_flow.STATUS_TIMEOUT", .1), \
            patch.object(mqtt, "is_connected", return_value=True) as connected, \
            patch.object(mqtt, "async_publish", respond):
        task = asyncio.create_task(flow.async_configure(step["flow_id"], {}))
        await asyncio.sleep(.02)
        async_dispatcher_send(hass, MQTT_PROCESSED_SUBSCRIPTIONS, [(BASE + "/result", 1)])
        send(hass, "availability", "online")
        send(hass, "diagnostics", dict(DIAG, profiles=[]))
        done = await task
    if reply in ("disconnect", "lost_during_publish", "offline", "discovery"):
        assert done["reason"] == description
    else:
        assert done["type"] == "create_entry"
        assert done["description"] == description + "_no_layouts"
        values = done["description_placeholders"]
        assert values["base"] == BASE
        if reply == "busy":
            assert values["code"] == "busy"
        for language in ("en", "it"):
            path = Path(f"custom_components/display2mqtt/translations/{language}.json")
            texts = json.loads(path.read_text())["config"]["create_entry"]
            assert texts[description] in texts[done["description"]]
            assert texts["no_layouts"] in texts[done["description"]]
            assert BASE + "/result" in texts[description].format(**values)


async def test_manual_supersedes_only_matching_discovery(hass, mqtt_mock):
    flow = hass.config_entries.flow

    async def discover(base):
        info = MqttServiceInfo(topic=base + "/diagnostics", payload=json.dumps(DIAG), qos=1,
                               retain=True, subscribed_topic=DOMAIN + "/+/diagnostics", timestamp=0)
        return await flow.async_init(DOMAIN, context={"source": "mqtt"}, data=info)

    await discover(BASE)
    other = await discover(DOMAIN + "/other")
    data = {"device_id": "desk", "topic_prefix": DOMAIN}
    manual = await flow.async_init(DOMAIN, context={"source": "user"}, data=data)
    assert manual.get("step_id") == "confirm"
    assert (await discover(BASE))["reason"] == "already_in_progress"
    duplicate = await flow.async_init(DOMAIN, context={"source": "user"}, data=data)
    assert duplicate["reason"] == "already_in_progress"
    flow.async_abort(manual["flow_id"])
    assert [f["flow_id"] for f in flow.async_progress_by_handler(DOMAIN)] == [other["flow_id"]]
    assert (await discover(BASE))["step_id"] == "confirm"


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


@pytest.mark.parametrize("actual", ["A B", None])
async def test_contradictory_success(hass, pc, actual):
    async def reply(_, topic, payload, **kwargs):
        send(hass, "result", dict(result(json.loads(payload)), actual_profile=actual))

    with patch.object(mqtt, "async_publish", reply):
        with pytest.raises(HomeAssistantError, match="requested layout"):
            await pc.runtime_data.command("apply", "A-B")


@pytest.mark.parametrize("missing", ["action", "requested_profile", "both"])
async def test_nullable_rejection(hass, pc, missing):
    async def reply(_, topic, payload, **kwargs):
        cmd = json.loads(payload)
        absent = {field: None for field in ("action", "requested_profile")
                  if missing in (field, "both")}
        send(hass, "result", result(cmd) | absent)
        send(hass, "result", dict(result(cmd, "stale"), action="restore"))
        send(hass, "result", dict(result(cmd, "busy"), requested_profile="A B"))
        send(hass, "result", result(cmd, "invalid_command") | absent)

    with (patch.object(mqtt, "async_publish", reply),
          patch("custom_components.display2mqtt.client.TIMEOUT", .2)):
        with pytest.raises(HomeAssistantError, match="invalid_command"):
            await pc.runtime_data.command("apply", "A-B")


async def test_withdrawn_current(hass, pc):
    from custom_components.display2mqtt.select import Layout

    send(hass, "diagnostics", dict(DIAG, profiles=["A B"]))
    await hass.async_block_till_done()
    layout = Layout(pc.runtime_data, "layout")
    assert layout.current_option is None
    with patch.object(pc.runtime_data, "command") as command:
        await layout.async_next(True)
        command.assert_awaited_once_with("apply", "A B")


@pytest.mark.parametrize(("topic", "old"), [
    ("state", dict(STATE, profile="A B", ts=STATE["ts"] + 1)),
    ("diagnostics", dict(DIAG, profiles=[], ts=DIAG["ts"] + 1)),
    ("availability", "offline"),
])
async def test_late_retained(hass, pc, topic, old):
    send(hass, topic, old, retain=True)
    await hass.async_block_till_done()
    assert hass.states.is_state("select.desk_layout", "Work")


async def test_display_retirement(hass, pc, entity_registry):
    sensor = "binary_sensor.desk_dp"
    async_dispatcher_send(hass, mqtt.MQTT_CONNECTION_STATE, False)
    await hass.async_block_till_done()
    assert hass.states.is_state(sensor, "unavailable")
    assert entity_registry.async_get(sensor)
    async_dispatcher_send(hass, mqtt.MQTT_CONNECTION_STATE, True)
    send(hass, "availability", "online", retain=True)
    send(hass, "diagnostics", DIAG, retain=True)
    send(hass, "state", dict(STATE, displays=[], primary_display=None, profile=None,
                             unknown_active_displays=1), retain=True)
    await hass.async_block_till_done()
    assert hass.states.is_state("select.desk_layout", "unknown")
    assert hass.states.get(sensor) is None
    assert entity_registry.async_get(sensor) is None
    send(hass, "state", STATE)
    await hass.async_block_till_done()
    assert hass.states.is_state(sensor, "on")

    extra = dict(STATE["displays"][0], id="hdmi", primary=False)
    send(hass, "state", dict(STATE, active_display_count=2, displays=STATE["displays"] + [extra]))
    send(hass, "state", STATE)
    await hass.async_block_till_done()
    assert entity_registry.async_get("binary_sensor.desk_hdmi") is None


async def test_profile_whitespace(hass, pc):
    name = "Desk\u00a0PC"
    send(hass, "diagnostics", dict(DIAG, profiles=[name]))
    send(hass, "state", dict(STATE, profile=name))
    await hass.async_block_till_done()
    assert pc.runtime_data.profile == name
    flow = hass.config_entries.options
    step = await flow.async_init(pc.entry_id)
    await flow.async_configure(step["flow_id"], {"profiles": [name]})
    await flow.async_configure(step["flow_id"], {"name": name})
    assert pc.options["layouts"][name] == name
    await hass.async_block_till_done()


async def test_kvm_example(hass):
    guide = Path("docs/home-assistant.md").read_text()
    section = guide.split("## Using MQTT discovery alone")[0]
    examples = [yaml.safe_load(block.split("```")[0]) for block in section.split("```yaml")[1:]]
    scripts = [example for example in examples if "sequence" in example]
    assert len(scripts) == 2
    away, back = [s["sequence"] for s in scripts]
    assert away[0]["action"] == "select.select_option" and away[0]["data"]["option"] == "Laptop"
    assert "Laptop" in away[1]["wait_template"] and not away[1]["continue_on_timeout"]
    assert away[2]["action"] == "button.press" and away[2]["target"]["entity_id"] == "button.desk_kvm"
    assert back[0]["action"] == "button.press" and back[0]["target"]["entity_id"] == "button.desk_direct"
    assert "Direct" in back[1]["wait_template"] and not back[1]["continue_on_timeout"]
    assert back[2]["action"] == "select.select_option" and back[2]["data"]["option"] == "Desktop"
    for script in scripts:
        assert await async_validate_config_item(hass, "switch_pc", script)


def test_mosquitto_guide():
    guide = " ".join(Path("docs/home-assistant.md").read_text().split())
    assert "long, unique password" in guide and "logins" in guide
    assert "anyone who can sign in to the broker, including Home Assistant users" in guide
    for word in ("acl_file", "customize", "access list"):
        assert word not in guide


def test_confirmation_needs_no_options():
    translations = Path("custom_components/display2mqtt/translations")
    for language, instruction in [("en", "Configure"), ("it", "Configura")]:
        config = json.loads((translations / f"{language}.json").read_text())["config"]
        assert instruction not in config["step"]["confirm"]["description"]


@pytest.mark.parametrize("changes", [
    {"displays": [], "primary_display": None},
    {"displays": [], "unknown_active_displays": 1},
    {"active_display_count": True},
    {"active_display_count": 0, "unknown_active_displays": -1},
    {"unknown_active_displays": False},
    {"unknown_active_displays": 1},
    {"primary_display": "other"},
    {"primary_display": None},
    {"displays": [dict(STATE["displays"][0], primary=False)]},
    {"displays": [dict(STATE["displays"][0], primary=1)]},
    {"displays": [dict(STATE["displays"][0], active=False)], "active_display_count": 0},
    {"displays": [dict(STATE["displays"][0], available=False)]},
])
async def test_inconsistent_state_keeps_entities(hass, pc, entity_registry, changes):
    send(hass, "state", dict(STATE, profile="A B", **changes))
    await hass.async_block_till_done()
    assert entity_registry.async_get("binary_sensor.desk_dp")
    assert hass.states.is_state("binary_sensor.desk_dp", "on")
    assert hass.states.is_state("select.desk_layout", "Work")
    # An unconfigured active output can be the primary display.
    send(hass, "state", dict(STATE, profile=None, active_display_count=2,
                             unknown_active_displays=1, primary_display=None,
                             displays=[dict(STATE["displays"][0], primary=False)]))
    await hass.async_block_till_done()
    assert hass.states.is_state("select.desk_layout", "unknown")


async def test_reserved_labels(hass, mqtt_mock):
    profiles = ["unknown", "Unavailable", "unknown (layout)", "UNKNOWN", "Desk"]
    flow = hass.config_entries.flow
    step = await flow.async_init(DOMAIN, context={"source": "user"},
                                 data={"device_id": "desk", "topic_prefix": DOMAIN})
    with patch("custom_components.display2mqtt.config_flow.check_pc", return_value=(None, profiles)):
        result_step = await flow.async_configure(step["flow_id"], {})
    entry = result_step["result"]
    labels = entry.options["layouts"]
    assert list(labels) == profiles
    assert labels["unknown (layout)"] == "unknown (layout)"
    assert labels["Desk"] == "Desk"
    folded = {name.casefold() for name in labels.values()}
    assert len(folded) == len(profiles)
    assert folded.isdisjoint({"unknown", "unavailable"})
    await hass.async_block_till_done()
    send(hass, "diagnostics", dict(DIAG, profiles=profiles))
    send(hass, "availability", "online")
    send(hass, "state", dict(STATE, profile="unknown"))
    await hass.async_block_till_done()
    assert hass.states.is_state("select.desk_layout", labels["unknown"])
    assert entry.runtime_data.choices[labels["unknown"]] == "unknown"

    options = hass.config_entries.options
    step = await options.async_init(entry.entry_id)
    await options.async_configure(step["flow_id"], {"profiles": profiles})
    for name in profiles:
        saved = await options.async_configure(step["flow_id"], {"name": labels[name]})
        assert not saved.get("errors")
    assert saved["data"]["layouts"] == labels
    await hass.async_block_till_done()


async def test_options_reject_reserved_name(hass, pc):
    send(hass, "diagnostics", dict(DIAG, profiles=["unknown"]))
    await hass.async_block_till_done()
    options = hass.config_entries.options
    step = await options.async_init(pc.entry_id)
    await options.async_configure(step["flow_id"], {"profiles": ["unknown"]})
    result_step = await options.async_configure(step["flow_id"], {"name": "unknown"})
    assert result_step["errors"]["name"] == "invalid"


def test_connection_guide():
    guide = " ".join(Path("docs/home-assistant.md").read_text().split())
    before = guide.split("[Connect the PC]")[0]
    assert "8883" in before and "1883" in before
    assert "certificate" in before and "Encryption" in before
    assert before.index("Test connection") < before.index("Try without encryption")
    assert "password and commands" in before and "automatically" in before
    assert "Keep port" in before and "Use port 1883" in before
    assert "Device ID" in before and "Topic prefix" in before and "Copy" in before


def test_connection_instructions_cover_both_windows():
    for language in ("en", "it"):
        path = Path(f"custom_components/display2mqtt/translations/{language}.json")
        messages = [line for line in path.read_text().splitlines()
                    if "Show this PC in Home Assistant" in line]
        assert len(messages) == 3
        assert all("Display2MQTT integration" in line and "(" in line for line in messages)


@pytest.mark.parametrize("event", ["restart", "during_status", "duplicate", "abort", "abort_status",
                                  "retry", "old_schema", "old_discovery"])
async def test_confirmation_lifecycle(hass, mqtt_mock, event):
    flow = hass.config_entries.flow
    step = await flow.async_init(DOMAIN, context={"source": "user"},
                                 data={"device_id": "desk", "topic_prefix": DOMAIN})
    flow_id = step["flow_id"]
    published = asyncio.Event()
    commands = []

    async def publish(_, topic, payload, **kwargs):
        command = json.loads(payload)
        commands.append(command["action"])
        published.set()
        if event == "during_status":
            send(hass, "availability", "offline")
        elif event != "abort_status":
            send(hass, "result", result(command))

    with patch.object(mqtt, "async_publish", publish):
        tasks = [asyncio.create_task(flow.async_configure(flow_id, {}))
                 for _ in range(2 if event == "duplicate" else 1)]
        await asyncio.sleep(.03)
        assert mqtt_mock.is_active_subscription(BASE + "/availability")
        if event == "retry":
            tasks[0].cancel()
            with pytest.raises(asyncio.CancelledError):
                await tasks[0]
            for topic in ("availability", "diagnostics", "result", "state"):
                assert not mqtt_mock.is_active_subscription(f"{BASE}/{topic}")
            tasks[0] = asyncio.create_task(flow.async_configure(flow_id, {}))
            await asyncio.sleep(.03)
        if event.startswith("old_"):
            old = dict(DIAG, discovery=True) if event == "old_discovery" else dict(DIAG, schema_version=2)
            send(hass, "diagnostics", old, retain=True)
        send(hass, "diagnostics", DIAG)
        await asyncio.sleep(.02)
        if event == "abort":
            flow.async_abort(flow_id)
        if event == "restart":
            send(hass, "availability", "offline", retain=True)
            await asyncio.sleep(.03)
        async_dispatcher_send(hass, MQTT_PROCESSED_SUBSCRIPTIONS, [(BASE + "/result", 1)])
        send(hass, "availability", "online")
        if event in ("during_status", "abort_status"):
            await asyncio.wait_for(published.wait(), 1)
            if event == "abort_status":
                flow.async_abort(flow_id)
            else:
                await asyncio.sleep(.03)
                send(hass, "availability", "online")
        results = await asyncio.wait_for(asyncio.gather(*tasks, return_exceptions=True), 2)
    assert commands == ([] if event == "abort" else ["status"])
    assert all(isinstance(item, dict) for item in results), results
    if event.startswith("abort"):
        assert results[0]["type"] == "abort"
        assert not hass.config_entries.async_entries(DOMAIN)
        for topic in ("availability", "diagnostics", "result", "state"):
            assert not mqtt_mock.is_active_subscription(f"{BASE}/{topic}")
    else:
        assert len(hass.config_entries.async_entries(DOMAIN)) == 1
        entry, = [item for item in results if item["type"] == "create_entry"]
        assert entry.get("description") == ("no_answer" if event == "during_status" else None)
    assert not flow.async_progress_by_handler(DOMAIN)


@pytest.mark.parametrize("language,expected", [
    ("en", ["may also be refused until the clocks agree", "may be refused too", "before relying on it"]),
    ("it", ["potrebbero essere rifiutati finché gli orologi", "potrebbero essere rifiutati", "prima di farvi affidamento"]),
])
def test_warning_certainty(language, expected):
    if language == "en":
        assert expected[0] in Path("docs/home-assistant.md").read_text()
    path = Path(f"custom_components/display2mqtt/translations/{language}.json")
    texts = json.loads(path.read_text())["config"]["create_entry"]
    for key, phrase in zip(("stale", "refused", "no_answer"), expected, strict=True):
        assert phrase in texts[key]
        assert phrase in texts[key + "_no_layouts"]
