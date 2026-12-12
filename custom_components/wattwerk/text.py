"""Text entities of the Wattwerk integration: display names of the devices."""

from __future__ import annotations

from collections.abc import Iterable
from typing import Any

from homeassistant.components.text import TextEntity
from homeassistant.const import EntityCategory
from homeassistant.core import HomeAssistant
from homeassistant.helpers import device_registry as dr
from homeassistant.helpers.entity import Entity
from homeassistant.helpers.entity_platform import AddConfigEntryEntitiesCallback

from .const import SYSTEM
from .coordinator import WattwerkConfigEntry
from .entity import WattwerkConfigEntity, async_setup_device_entities, device_identifier

PARALLEL_UPDATES = 1


class WattwerkDisplayName(WattwerkConfigEntity, TextEntity):
    """Display name of a device, shared with EOSdash (``eosdash.plan.device_alias``)."""

    _attr_translation_key = "display_name"
    _attr_entity_category = EntityCategory.CONFIG
    _attr_native_max = 64

    def __init__(self, entry: WattwerkConfigEntry, kind: str, device_id: str) -> None:
        """Create the entity.

        Args:
            entry: The config entry.
            kind: Device kind.
            device_id: Device id of the server.
        """
        super().__init__(entry, kind, device_id, "display_name", "")
        self.path = f"eosdash/plan/device_alias/{device_id}"

    @property
    def available(self) -> bool:
        """Available while the configuration is known and the device exists."""
        return self.coordinator.last_update_success and self.device_present

    @property
    def native_value(self) -> str | None:
        """Display name; the device id while none is set."""
        value = self.config_value
        return value if isinstance(value, str) and value else self.device_id

    async def async_set_value(self, value: str) -> None:
        """Write the display name and rename the device in Home Assistant.

        An empty name removes the display name.

        Args:
            value: New name.
        """
        name = value.strip()
        device_id = self.device_id or ""

        def update(aliases: Any) -> dict[str, Any]:
            """Return the alias map with this device's name changed."""
            updated = dict(aliases) if isinstance(aliases, dict) else {}
            if name and name != device_id:
                updated[device_id] = name
            else:
                updated.pop(device_id, None)
            return updated

        # The server replaces the whole map, so reading and writing it is one step.
        await self.coordinator.async_update_value("eosdash/plan/device_alias", update)
        registry = dr.async_get(self.hass)
        if device := registry.async_get_device_by_identifier(
            device_identifier(self.entry, self.device_id), self.entry.entry_id
        ):
            registry.async_update_device(device.id, name=name or self.device_id)


async def async_setup_entry(
    hass: HomeAssistant,
    entry: WattwerkConfigEntry,
    async_add_entities: AddConfigEntryEntitiesCallback,
) -> None:
    """Set up the text entities.

    Args:
        hass: Home Assistant.
        entry: The config entry.
        async_add_entities: Callback of the platform.
    """

    def factory(kind: str, device_id: str | None) -> Iterable[Entity]:
        if kind == SYSTEM or device_id is None:
            return []
        return [WattwerkDisplayName(entry, kind, device_id)]

    async_setup_device_entities(hass, entry, async_add_entities, factory)
