"""Display2MQTT config entry lifecycle."""

from homeassistant.components import mqtt
from homeassistant.const import Platform
from homeassistant.core import callback
from homeassistant.exceptions import ConfigEntryNotReady
from homeassistant.helpers import issue_registry as ir

from .client import DOMAIN, PC

PLATFORMS = (Platform.SELECT, Platform.BUTTON, Platform.BINARY_SENSOR, Platform.SENSOR)


async def async_setup_entry(hass, entry):
    if not await mqtt.async_wait_for_mqtt_client(hass):
        raise ConfigEntryNotReady("Waiting for MQTT")
    pc = entry.runtime_data = PC(hass, entry.data["base"], entry.options.get("layouts", {}))
    entry.async_on_unload(pc.close)

    @callback
    def check_discovery():
        if pc.diagnostic and pc.diagnostic["discovery"]:
            ir.async_create_issue(
                hass, DOMAIN, entry.entry_id, config_entry_id=entry.entry_id,
                is_fixable=False, severity=ir.IssueSeverity.WARNING,
                translation_key="discovery", translation_placeholders={"pc": pc.device})
        elif pc.diagnostic:
            ir.async_delete_issue(hass, DOMAIN, entry.entry_id)

    pc.listeners.add(check_discovery)
    await pc.subscribe()
    await hass.config_entries.async_forward_entry_setups(entry, PLATFORMS)


async def async_unload_entry(hass, entry):
    await hass.config_entries.async_unload_platforms_or_raise(entry, PLATFORMS)
    ir.async_delete_issue(hass, DOMAIN, entry.entry_id)
