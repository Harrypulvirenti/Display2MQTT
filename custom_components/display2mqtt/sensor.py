"""The last error code from the PC."""

from homeassistant.components.sensor import SensorEntity
from homeassistant.const import EntityCategory

from .entity import PCEntity


async def async_setup_entry(hass, entry, async_add_entities):
    async_add_entities([LastError(entry.runtime_data, "last_error")])


class LastError(PCEntity, SensorEntity):
    _attr_translation_key = "last_error"
    _attr_entity_category = EntityCategory.DIAGNOSTIC

    @property
    def native_value(self):
        if self.pc.diagnostic:
            return self.pc.diagnostic["last_error"]
        return None
