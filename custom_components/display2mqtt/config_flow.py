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
STATUS_TIMEOUT = 5
RESERVED = {"unknown", "unavailable"}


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
    """Return (reason, profiles). Only a missing profile list blocks setup."""
    if not await mqtt.async_wait_for_mqtt_client(hass):
        return "mqtt", None
    if not mqtt.is_connected(hass):
        return "disconnected", None
    pc = PC(hass, base, {})
    updated = asyncio.Event()
    error = None

    @callback
    def inspect(data):
        nonlocal error
        if error != "disconnected":
            error = problem(data)
        if error:
            updated.set()

    @callback
    def changed():
        nonlocal error
        if not pc.connected:
            error = "disconnected"
        updated.set()

    try:
        try:
            async with asyncio.timeout(SETUP_TIMEOUT):
                pc.listeners.add(changed)
                await pc.subscribe(inspect)
                while not error and not (pc.online and pc.diagnostic):
                    updated.clear()
                    await updated.wait()
        except TimeoutError:
            if pc.online is False:
                return "offline", None
            if not pc.diagnostic and pc.online is None:
                return "nothing", None
            return ("missing_availability" if pc.online is None else "missing_diagnostics"), None
        except HomeAssistantError:
            return "disconnected", None

        if error:
            return error, None

        # A reply tests delivery. Retain the announcement even if this fails.
        warning = None
        try:
            async with asyncio.timeout(STATUS_TIMEOUT):
                while not error and not (pc.online and pc.subscribed):
                    updated.clear()
                    await updated.wait()
                if error:
                    return error, None
                try:
                    await pc.command("status")
                except HomeAssistantError as exc:
                    if exc.translation_domain == DOMAIN and exc.translation_key in messages.ERRORS:
                        warning = exc.translation_key
                    else:
                        warning = "no_answer"
                # An offline message interrupts the request. Allow a restart
                # within the same deadline, without sending a second request.
                while not error and not pc.online:
                    updated.clear()
                    await updated.wait()
        except TimeoutError:
            if pc.online is False:
                return "offline", None
            warning = "no_answer"
        # A failed publish can precede the connection status callback.
        if not mqtt.is_connected(hass):
            return "disconnected", None
        if error:
            return error, None
        return warning, pc.diagnostic["profiles"]
    finally:
        pc.close()


class DisplayFlow(ConfigFlow, domain=DOMAIN):
    _check = None

    @callback
    def async_remove(self):
        if self._check is not None:
            self._check.cancel()
            self._check = None

    async def async_step_mqtt(self, discovery_info):
        base, _, suffix = discovery_info.topic.rpartition("/")
        if not valid_base(base) or suffix != "diagnostics":
            return self.async_abort(reason="invalid")
        try:
            reason = problem(messages.decode(discovery_info.payload))
        except (ValueError, TypeError, KeyError, RecursionError):
            return self.async_abort(reason="invalid")
        if reason:
            return self.async_abort(reason=reason, description_placeholders={"base": base})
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
        for other in self._async_in_progress(match_context={"unique_id": base}):
            context = other["context"]
            if self.source != "user" or context["source"] != "mqtt" or context.get("checking"):
                return self.async_abort(reason="already_in_progress")
            self.hass.config_entries.flow.async_abort(other["flow_id"])
        await self.async_set_unique_id(base)
        self._abort_if_unique_id_configured()
        self.base = base
        self.context["title_placeholders"] = {"pc": base}
        return await self.async_step_confirm()

    async def async_step_confirm(self, user_input=None):
        if user_input is None or self.context.get("checking"):
            return self.async_show_form(step_id="confirm", data_schema=probatio.Schema({}),
                                        description_placeholders={"pc": self.base})
        self.context["checking"] = True
        self._check = self.hass.async_create_task(check_pc(self.hass, self.base))
        try:
            reason, profiles = await self._check
        except asyncio.CancelledError:
            if self._check is not None:
                self._check = None
                self.context.pop("checking", None)
                raise
            return self.async_abort(reason="cancelled")
        if self._check is None:
            return self.async_abort(reason="cancelled")
        values = {"base": self.base}
        if profiles is None:
            return self.async_abort(reason=reason, description_placeholders=values)
        description = reason
        if reason and reason not in ("stale", "no_answer"):
            values["code"] = reason
            description = "refused"
        if not profiles:
            description = f"{description}_no_layouts" if description else "no_layouts"
        self._abort_if_unique_id_configured()
        return self.async_create_entry(
            title=self.base.rsplit("/", 1)[1], data={"base": self.base},
            options={"layouts": initial_labels(profiles)},
            description=description, description_placeholders=values,
        )

    @staticmethod
    @callback
    def async_get_options_flow(config_entry):
        return LayoutOptions()


def normalized(label):
    return " ".join(unicodedata.normalize("NFKC", label).casefold().split())


def initial_labels(profiles, existing=None):
    """Keep actual profile names free before assigning disambiguating labels."""
    existing = existing or {}
    used = {normalized(name) for name in (*profiles, *existing.values())}
    labels = {}
    for profile in profiles:
        label = existing.get(profile, profile)
        if normalized(label) in RESERVED:
            label = f"{profile} (layout)"
            number = 2
            while normalized(label) in used:
                label = f"{profile} (layout {number})"
                number += 1
            used.add(normalized(label))
        labels[profile] = label
    return labels


class LayoutOptions(OptionsFlowWithReload):
    async def async_step_init(self, user_input=None):
        pc = getattr(self.config_entry, "runtime_data", None)
        if not pc or not pc.diagnostic:
            return self.async_abort(reason="offline")
        approved = pc.diagnostic["profiles"]
        if user_input is None:
            return self.async_show_form(step_id="init", data_schema=probatio.Schema({
                probatio.Required("profiles", default=[p for p in approved if p in pc.layouts]):
                    SelectSelector({"options": approved, "multiple": True})}))
        self.layouts = {p: n for p, n in pc.layouts.items() if p not in approved}
        self.remaining = [p for p in approved if p in user_input["profiles"]]
        self.defaults = initial_labels(self.remaining, pc.layouts)
        return await self.async_step_name()

    async def async_step_name(self, user_input=None):
        errors = {}
        if user_input is not None:
            profile = self.remaining[0]
            fallback = self.defaults[profile] if normalized(profile) in RESERVED else profile
            label = user_input.get("name", "").strip() or fallback
            folded = normalized(label)
            if (not folded or folded in RESERVED
                    or (label != profile and (not label.isprintable() or len(label) > 128))):
                errors["name"] = "invalid"
            elif any(folded == normalized(n) for n in self.layouts.values()):
                errors["name"] = "duplicate"
            else:
                self.layouts[self.remaining.pop(0)] = label
        if not self.remaining:
            return self.async_create_entry(data={"layouts": self.layouts})
        profile = self.remaining[0]
        return self.async_show_form(
            step_id="name", errors=errors, description_placeholders={"profile": profile},
            data_schema=probatio.Schema({probatio.Optional("name", default=self.defaults[profile]): str}))
