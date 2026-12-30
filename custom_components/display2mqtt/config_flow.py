"""Confirm a live PC and select its allowed layouts."""

import asyncio
import re
import unicodedata

import probatio

from homeassistant.components import mqtt
from homeassistant.config_entries import ConfigFlow, OptionsFlowWithReload
from homeassistant.core import callback
from homeassistant.exceptions import HomeAssistantError
from homeassistant.helpers.selector import SelectSelector

from . import messages
from .client import DOMAIN, PC

SETUP_TIMEOUT = 10


def valid_base(base):
    return len(base) <= 65523 and re.fullmatch(r"(?:[a-z0-9_-]+/)+[a-z0-9_-]{1,64}", base)


def problem(data):
    if not messages.compatible(data):
        return "schema"
    if not messages.diagnostics(data):
        return "update"
    if data["discovery"]:
        return "discovery"
    return None


async def check_pc(hass, base):
    """Retained data can outlive a PC or a change of device ID. Ask for status."""
    if not await mqtt.async_wait_for_mqtt_client(hass):
        return "mqtt", []
    pc = PC(hass, base, {})
    ready = asyncio.Event()
    error = None

    @callback
    def inspect(data):
        nonlocal error
        error = problem(data)
        if error:
            ready.set()

    @callback
    def changed():
        if pc.online is False or (pc.online and pc.diagnostic and pc.subscribed):
            ready.set()

    try:
        async with asyncio.timeout(SETUP_TIMEOUT):
            pc.listeners.add(changed)
            await pc.subscribe(inspect)
            await ready.wait()
            if error or not pc.online:
                return error or "offline", []
            await pc.command("status")
            if not pc.diagnostic:
                return "offline", []
            return problem(pc.diagnostic), pc.diagnostic["profiles"]
    except (TimeoutError, HomeAssistantError):
        return "offline", []
    finally:
        pc.close()


class DisplayFlow(ConfigFlow, domain=DOMAIN):
    async def async_step_mqtt(self, discovery_info):
        base, _, suffix = discovery_info.topic.rpartition("/")
        if not valid_base(base) or suffix != "diagnostics":
            return self.async_abort(reason="invalid")
        try:
            reason = problem(messages.decode(discovery_info.payload))
        except (ValueError, TypeError, KeyError, RecursionError):
            return self.async_abort(reason="invalid")
        if reason:
            return self.async_abort(reason=reason)
        return await self.prepare(base)

    async def async_step_user(self, user_input=None):
        errors = {}
        if user_input is not None:
            prefix = user_input["topic_prefix"]
            device = user_input["device_id"]
            base = f"{prefix}/{device}"
            if "/" not in device and valid_base(base):
                return await self.prepare(base)
            errors["base"] = "invalid"
        return self.async_show_form(step_id="user", errors=errors, data_schema=probatio.Schema({
            probatio.Required("device_id"): str, probatio.Required("topic_prefix", default=DOMAIN): str}))

    async def prepare(self, base):
        await self.async_set_unique_id(base)
        self._abort_if_unique_id_configured()
        self.base = base
        self.context["title_placeholders"] = {"pc": base}
        return await self.async_step_confirm()

    async def async_step_confirm(self, user_input=None):
        if user_input is None:
            return self.async_show_form(step_id="confirm", data_schema=probatio.Schema({}),
                                        description_placeholders={"pc": self.base})
        reason, profiles = await check_pc(self.hass, self.base)
        if reason:
            return self.async_abort(reason=reason)
        self._abort_if_unique_id_configured()
        return self.async_create_entry(
            title=self.base.rsplit("/", 1)[1], data={"base": self.base},
            options={"layouts": {name: name for name in profiles}},
            description=None if profiles else "no_layouts",
        )

    @staticmethod
    @callback
    def async_get_options_flow(config_entry):
        return LayoutOptions()


def normalized(label):
    return " ".join(unicodedata.normalize("NFKC", label).casefold().split())


class LayoutOptions(OptionsFlowWithReload):
    async def async_step_init(self, user_input=None):
        pc = getattr(self.config_entry, "runtime_data", None)
        if not pc or not pc.diagnostic:
            return self.async_abort(reason="offline")
        approved = pc.diagnostic["profiles"]
        self.old = pc.layouts
        if user_input is None:
            return self.async_show_form(step_id="init", data_schema=probatio.Schema({
                probatio.Required("profiles", default=[p for p in approved if p in self.old]):
                    SelectSelector({"options": approved, "multiple": True})}))
        self.layouts = {p: n for p, n in self.old.items() if p not in approved}
        self.remaining = [p for p in approved if p in user_input["profiles"]]
        return await self.async_step_name()

    async def async_step_name(self, user_input=None):
        errors = {}
        if user_input is not None:
            profile = self.remaining[0]
            label = user_input.get("name", "").strip() or profile
            if label != profile and (not label.isprintable() or len(label) > 128
                                     or normalized(label) in {"unknown", "unavailable", ""}):
                errors["name"] = "invalid"
            elif any(normalized(label) == normalized(n) for n in self.layouts.values()):
                errors["name"] = "duplicate"
            else:
                self.layouts[self.remaining.pop(0)] = label
        if not self.remaining:
            return self.async_create_entry(data={"layouts": self.layouts})
        profile = self.remaining[0]
        return self.async_show_form(
            step_id="name", errors=errors, description_placeholders={"profile": profile},
            data_schema=probatio.Schema({probatio.Optional("name", default=self.old.get(profile, profile)): str}))
