"""Select entities of the Wattwerk integration: modes of the configuration."""

from __future__ import annotations

from collections.abc import Iterable
from dataclasses import dataclass

from homeassistant.components.select import SelectEntity, SelectEntityDescription
from homeassistant.core import HomeAssistant
from homeassistant.helpers.entity import Entity
from homeassistant.helpers.entity_platform import AddConfigEntryEntitiesCallback

from .const import EMS_MODES, KIND_APPLIANCE, SYSTEM
from .coordinator import WattwerkConfigEntry
from .entity import WattwerkConfigEntity, async_setup_device_entities

PARALLEL_UPDATES = 1


@dataclass(frozen=True, kw_only=True)
class WattwerkSelectDescription(SelectEntityDescription):
    """Select bound to one setting; options are the server values in lower case."""

    setting: str
    values: tuple[str, ...]


SELECTS: dict[str, tuple[WattwerkSelectDescription, ...]] = {
    SYSTEM: (
        WattwerkSelectDescription(
            key="ems_mode",
            translation_key="ems_mode",
            setting="ems/mode",
            values=EMS_MODES,
        ),
    ),
    KIND_APPLIANCE: (
        WattwerkSelectDescription(
            key="schedule_mode",
            translation_key="schedule_mode",
            setting="schedule_mode",
            values=("ONCE", "DAILY"),
        ),
        WattwerkSelectDescription(
            key="deadline_policy",
            translation_key="deadline_policy",
            setting="deadline_policy",
            values=("BEST_EFFORT", "STRICT"),
        ),
    ),
}


class WattwerkSelect(WattwerkConfigEntity, SelectEntity):
    """Select bound to one setting of the server."""

    entity_description: WattwerkSelectDescription

    def __init__(
        self,
        entry: WattwerkConfigEntry,
        kind: str,
        device_id: str | None,
        description: WattwerkSelectDescription,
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
        self._attr_options = [value.lower() for value in description.values]

    @property
    def current_option(self) -> str | None:
        """Current option."""
        value = self.config_value
        if not isinstance(value, str):
            return None
        option = value.lower()
        return option if option in self.options else None

    async def async_select_option(self, option: str) -> None:
        """Write the selected option.

        Args:
            option: Option in lower case.
        """
        await self.async_write(option.upper())


async def async_setup_entry(
    hass: HomeAssistant,
    entry: WattwerkConfigEntry,
    async_add_entities: AddConfigEntryEntitiesCallback,
) -> None:
    """Set up the select entities.

    Args:
        hass: Home Assistant.
        entry: The config entry.
        async_add_entities: Callback of the platform.
    """

    def factory(kind: str, device_id: str | None) -> Iterable[Entity]:
        return [
            WattwerkSelect(entry, kind, device_id, description)
            for description in SELECTS.get(kind, ())
        ]

    async_setup_device_entities(hass, entry, async_add_entities, factory)
