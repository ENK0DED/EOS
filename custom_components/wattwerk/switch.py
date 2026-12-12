"""Switch entities of the Wattwerk integration: on/off settings of the configuration."""

from __future__ import annotations

from collections.abc import Iterable
from dataclasses import dataclass
from typing import Any

from homeassistant.components.switch import SwitchEntity, SwitchEntityDescription
from homeassistant.const import EntityCategory
from homeassistant.core import HomeAssistant
from homeassistant.helpers.entity import Entity
from homeassistant.helpers.entity_platform import AddConfigEntryEntitiesCallback

from .const import KIND_BATTERY, KIND_HEAT_SOURCE
from .coordinator import WattwerkConfigEntry
from .entity import WattwerkConfigEntity, async_setup_device_entities

PARALLEL_UPDATES = 1


@dataclass(frozen=True, kw_only=True)
class WattwerkSwitchDescription(SwitchEntityDescription):
    """Switch bound to one boolean setting."""

    setting: str


SWITCHES: dict[str, tuple[WattwerkSwitchDescription, ...]] = {
    KIND_BATTERY: (
        WattwerkSwitchDescription(
            key="full_charge_allow_grid",
            translation_key="full_charge_allow_grid",
            setting="full_charge_allow_grid",
            entity_category=EntityCategory.CONFIG,
        ),
    ),
    KIND_HEAT_SOURCE: (
        WattwerkSwitchDescription(
            key="enabled",
            translation_key="heat_source_enabled",
            setting="enabled",
        ),
    ),
}


class WattwerkSwitch(WattwerkConfigEntity, SwitchEntity):
    """Switch bound to one boolean setting of the server."""

    entity_description: WattwerkSwitchDescription

    def __init__(
        self,
        entry: WattwerkConfigEntry,
        kind: str,
        device_id: str | None,
        description: WattwerkSwitchDescription,
    ) -> None:
        """Create the entity.

        Args:
            entry: The config entry.
            kind: Device kind, or ``system``.
            device_id: Device id of the server, None for the system.
            description: Description of the entity.
        """
        super().__init__(entry, kind, device_id, description.key, description.setting)
        self.entity_description = description

    @property
    def is_on(self) -> bool | None:
        """Current state."""
        value = self.config_value
        return value if isinstance(value, bool) else None

    async def async_turn_on(self, **kwargs: Any) -> None:
        """Switch the setting on."""
        await self.async_write(True)

    async def async_turn_off(self, **kwargs: Any) -> None:
        """Switch the setting off."""
        await self.async_write(False)


async def async_setup_entry(
    hass: HomeAssistant,
    entry: WattwerkConfigEntry,
    async_add_entities: AddConfigEntryEntitiesCallback,
) -> None:
    """Set up the switches.

    Args:
        hass: Home Assistant.
        entry: The config entry.
        async_add_entities: Callback of the platform.
    """

    def factory(kind: str, device_id: str | None) -> Iterable[Entity]:
        return [
            WattwerkSwitch(entry, kind, device_id, description)
            for description in SWITCHES.get(kind, ())
        ]

    async_setup_device_entities(hass, entry, async_add_entities, factory)
