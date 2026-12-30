"""Shared identity and push updates."""

from homeassistant.helpers.device_registry import DeviceInfo
from homeassistant.helpers.entity import Entity

from .client import DOMAIN


class PCEntity(Entity):
    _attr_has_entity_name = True
    _attr_should_poll = False

    def __init__(self, pc, suffix):
        self.pc = pc
        self._attr_unique_id = f"{pc.base}:{suffix}"
        self._attr_device_info = DeviceInfo(identifiers={(DOMAIN, pc.base)}, name=pc.device)

    @property
    def available(self):
        return bool(self.pc.online)

    async def async_added_to_hass(self):
        await super().async_added_to_hass()
        self.pc.listeners.add(self.async_write_ha_state)
        self.async_on_remove(lambda: self.pc.listeners.discard(self.async_write_ha_state))
