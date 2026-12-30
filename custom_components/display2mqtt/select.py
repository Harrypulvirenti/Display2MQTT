"""A layout is known only after a Windows state report."""

from homeassistant.components.select import SelectEntity

from .client import failure
from .entity import PCEntity


async def async_setup_entry(hass, entry, async_add_entities):
    async_add_entities([Layout(entry.runtime_data, "layout")])


class Layout(PCEntity, SelectEntity):
    _attr_translation_key = "layout"

    @property
    def options(self):
        return list(self.pc.choices)

    @property
    def current_option(self):
        if self.pc.profile in self.pc.approved:
            return self.pc.layouts[self.pc.profile]
        return None

    async def async_select_option(self, option):
        if (profile := self.pc.choices.get(option)) is None:
            raise failure("unavailable")
        await self.pc.command("apply", profile)
