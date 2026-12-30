"""Report whether Windows uses each display."""

from homeassistant.components.binary_sensor import BinarySensorDeviceClass, BinarySensorEntity
from homeassistant.core import callback

from .entity import PCEntity


async def async_setup_entry(hass, entry, async_add_entities):
    pc = entry.runtime_data
    known = set()

    @callback
    def discover():
        new = pc.displays.keys() - known
        if new:
            known.update(new)
            async_add_entities([Display(pc, alias) for alias in sorted(new)])

    pc.listeners.add(discover)
    discover()


class Display(PCEntity, BinarySensorEntity):
    _attr_device_class = BinarySensorDeviceClass.CONNECTIVITY

    def __init__(self, pc, alias):
        super().__init__(pc, f"display:{alias}")
        self._attr_name = alias
        self.alias = alias

    @property
    def available(self):
        return super().available and self.alias in self.pc.displays

    @property
    def is_on(self):
        return self.pc.displays.get(self.alias)
