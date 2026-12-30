"""Report whether Windows uses each display."""

from homeassistant.components.binary_sensor import BinarySensorDeviceClass, BinarySensorEntity
from homeassistant.core import callback
from homeassistant.helpers import entity_registry as er

from .client import DOMAIN
from .entity import PCEntity


async def async_setup_entry(hass, entry, async_add_entities):
    pc = entry.runtime_data
    registry = er.async_get(hass)
    prefix = f"{pc.base}:display:"
    known = set()
    registered = {entity.unique_id[len(prefix):] for entity in
                  er.async_entries_for_config_entry(registry, entry.entry_id)
                  if entity.unique_id.startswith(prefix)}

    @callback
    def discover():
        if "state" not in pc.received:
            return
        for alias in (known | registered) - pc.displays.keys():
            if entity_id := registry.async_get_entity_id("binary_sensor", DOMAIN, prefix + alias):
                registry.async_remove(entity_id)
            known.discard(alias)
        registered.clear()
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
