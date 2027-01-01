"""One PC, with independent waits for each MQTT request."""

import asyncio
from contextlib import ExitStack
import json
import logging
import time
from uuid import uuid4

from homeassistant.components import mqtt
from homeassistant.core import callback
from homeassistant.exceptions import HomeAssistantError

from . import messages

DOMAIN = "display2mqtt"
TIMEOUT = 30
_LOGGER = logging.getLogger(__name__)


def failure(reason, **values):
    return HomeAssistantError(translation_domain=DOMAIN, translation_key=reason,
                              translation_placeholders=values)


class PC:
    def __init__(self, hass, base, layouts):
        self.hass = hass
        self.base = base
        self.device = base.rsplit("/", 1)[1]
        self.layouts = layouts
        self.connected = True
        self.online = None
        self.diagnostic = None
        self.on_diagnostics = None
        self.profile = None
        self.displays = {}
        self.pending = {}
        self.listeners = set()
        self.invalid = set()
        self.received = set()
        self.cleanup = ExitStack()
        self.closed = False
        self.subscribed = False
        self.choices = {}
        self.approved = set()

    @callback
    def results_ready(self):
        if self.connected and not self.closed and not self.subscribed:
            self.subscribed = True
            self.notify()

    async def subscribe(self, on_diagnostics=None):
        self.on_diagnostics = on_diagnostics
        self.cleanup.callback(mqtt.async_subscribe_connection_status(self.hass, self.connection))
        for topic in ("result", "diagnostics", "availability", "state"):
            self.cleanup.callback(await mqtt.async_subscribe(
                self.hass, f"{self.base}/{topic}", self.receive, qos=1, encoding=None))

        # HA combines pending subscriptions at the highest requested QoS and
        # reports completion for that exact (topic, QoS) pair.
        for qos in (1, 2):
            self.cleanup.callback(mqtt.async_on_subscribe_done(
                self.hass, f"{self.base}/result", qos, self.results_ready))

    @callback
    def close(self):
        self.closed = True
        self.cleanup.close()
        self.listeners.clear()
        self.connection(False)

    @callback
    def connection(self, connected):
        self.connected = connected
        if not connected:
            self.received.clear()
            self.online = self.subscribed = False
            self.choices = {}
            self.approved = set()
            self.diagnostic = self.profile = None
            self.displays = {}
            self.notify()

    def notify(self):
        if self.online is False:
            # Interrupt both the MQTT publish acknowledgement and the result wait.
            for _, _, _, deadline in self.pending.values():
                if not deadline.expired():
                    deadline.reschedule(0)
            self.pending.clear()
        for listener in tuple(self.listeners):
            listener()

    @callback
    def receive(self, message):
        if self.closed:
            return
        topic = message.topic.rsplit("/", 1)[1]
        # A retained replay can seed a subscription but never replace a newer value.
        if message.retain and (topic == "result" or topic in self.received):
            return
        try:
            if topic == "availability":
                self.online = {b"online": True, b"offline": False}[message.payload]
            else:
                data = messages.decode(message.payload)
                if topic == "diagnostics" and self.on_diagnostics:
                    self.on_diagnostics(data)
                if not messages.compatible(data):
                    raise ValueError
                if topic == "diagnostics":
                    if not messages.diagnostics(data):
                        raise ValueError
                    self.diagnostic = data
                    self.choices = {self.layouts[p]: p for p in data["profiles"] if p in self.layouts}
                    self.approved = set(self.choices.values())
                elif topic == "state":
                    self.displays = messages.displays(data, self.device)
                    self.profile = data["profile"]
                elif topic == "result":
                    error = messages.result_error(data)
                    pending = self.pending.get(data["request_id"])
                    if not pending:
                        return
                    action, profile, reply, _ = pending
                    if reply.done():
                        return
                    # Rejections can omit either identity by reporting null.
                    if data["action"] != action and (data["success"] or data["action"] is not None):
                        return
                    if data["requested_profile"] != profile and (
                            data["success"] or data["requested_profile"] is not None):
                        return
                    reply.set_result(error)
        except (KeyError, ValueError, TypeError, RecursionError):
            if topic not in self.invalid:
                _LOGGER.warning("Ignoring invalid %s message from %s", topic, self.base)
                self.invalid.add(topic)
            return
        self.invalid.discard(topic)
        if topic != "result":
            self.received.add(topic)
            self.notify()

    async def command(self, action, profile=None):
        if (not self.online or not self.diagnostic or not self.subscribed or self.closed
                or (action == "apply" and profile not in self.approved)
                or (action == "restore" and not self.diagnostic["allow_restore"])):
            raise failure("unavailable")
        request = uuid4().hex
        payload = dict(action=action, request_id=request, issued_at=time.time_ns() // 1_000_000)
        if profile is not None:
            payload["profile"] = profile
        reply = asyncio.get_running_loop().create_future()
        try:
            async with asyncio.timeout(TIMEOUT) as deadline:
                self.pending[request] = action, profile, reply, deadline
                await mqtt.async_publish(self.hass, f"{self.base}/command", json.dumps(payload),
                                         qos=1, retain=False)
                error = await reply
        except TimeoutError as exc:
            reason = "timeout" if request in self.pending else "disconnected"
            raise failure(reason) from exc
        finally:
            self.pending.pop(request, None)
        if error == "layout_mismatch":
            raise failure(error)
        if error:
            raise failure(error, code=error)
