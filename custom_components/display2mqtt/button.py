"""Stable layout buttons and an optional restore button."""

from homeassistant.components.button import ButtonEntity
from homeassistant.core import callback
from homeassistant.helpers import entity_registry as er

from .client import DOMAIN
from .entity import PCEntity


async def async_setup_entry(hass, entry, async_add_entities):
    pc = entry.runtime_data
    registry = er.async_get(hass)
    prefix = f"{pc.base}:apply:"
    for entity in er.async_entries_for_config_entry(registry, entry.entry_id):
        if entity.unique_id.startswith(prefix) and entity.unique_id[len(prefix):] not in pc.layouts:
            registry.async_remove(entity.entity_id)
    async_add_entities([Apply(pc, p, label) for p, label in pc.layouts.items()])
    restore = None

    @callback
    def update():
        nonlocal restore
        if not pc.diagnostic or pc.diagnostic["allow_restore"] == restore:
            return
        restore = pc.diagnostic["allow_restore"]
        if restore:
            async_add_entities([Restore(pc, "restore")])
        else:
            if entity_id := registry.async_get_entity_id("button", DOMAIN, f"{pc.base}:restore"):
                registry.async_remove(entity_id)

    pc.listeners.add(update)
    update()


class Apply(PCEntity, ButtonEntity):
    def __init__(self, pc, profile, label):
        super().__init__(pc, f"apply:{profile}")
        self.profile = profile
        self._attr_name = label

    @property
    def available(self):
        return super().available and self.pc.subscribed and self.profile in self.pc.approved

    async def async_press(self):
        await self.pc.command("apply", self.profile)


class Restore(PCEntity, ButtonEntity):
    _attr_translation_key = "restore"

    @property
    def available(self):
        return bool(super().available and self.pc.subscribed and self.pc.diagnostic
                    and self.pc.diagnostic["allow_restore"])

    async def async_press(self):
        await self.pc.command("restore")
