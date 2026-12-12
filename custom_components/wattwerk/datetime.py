"""Date-time entities of the Wattwerk integration: departure and run windows."""

from __future__ import annotations

from collections.abc import Iterable
from dataclasses import dataclass
from datetime import datetime

from homeassistant.components.datetime import DateTimeEntity, DateTimeEntityDescription
from homeassistant.core import HomeAssistant
from homeassistant.helpers.entity import Entity
from homeassistant.helpers.entity_platform import AddConfigEntryEntitiesCallback

from .const import KIND_APPLIANCE, KIND_VEHICLE
from .coordinator import WattwerkConfigEntry
from .entity import WattwerkConfigEntity, async_setup_device_entities
from .models import parse_datetime

PARALLEL_UPDATES = 1


@dataclass(frozen=True, kw_only=True)
class WattwerkDateTimeDescription(DateTimeEntityDescription):
    """Date-time bound to one optional setting."""

    setting: str


DATETIMES: dict[str, tuple[WattwerkDateTimeDescription, ...]] = {
    KIND_VEHICLE: (
        WattwerkDateTimeDescription(
            key="departure", translation_key="departure", setting="min_soc_deadline_datetime"
        ),
        WattwerkDateTimeDescription(
            key="charge_start", translation_key="charge_start", setting="charge_start_datetime"
        ),
    ),
    KIND_APPLIANCE: (
        WattwerkDateTimeDescription(
            key="earliest_start",
            translation_key="earliest_start",
            setting="earliest_start_datetime",
        ),
        WattwerkDateTimeDescription(
            key="finish_by", translation_key="finish_by", setting="deadline_datetime"
        ),
    ),
}


class WattwerkDateTime(WattwerkConfigEntity, DateTimeEntity):
    """Date-time bound to one setting of the server. Unknown while not set."""

    entity_description: WattwerkDateTimeDescription

    def __init__(
        self,
        entry: WattwerkConfigEntry,
        kind: str,
        device_id: str | None,
        description: WattwerkDateTimeDescription,
    ) -> None:
        """Create the entity.

        Args:
            entry: The config entry.
            kind: Device kind.
            device_id: Device id of the server.
            description: Description of the entity.
        """
        super().__init__(entry, kind, device_id, description.key, description.setting)
        self.entity_description = description

    @property
    def native_value(self) -> datetime | None:
        """Current value."""
        return parse_datetime(self.config_value)

    async def async_set_value(self, value: datetime) -> None:
        """Write a new value with its offset.

        Args:
            value: New date-time (aware).
        """
        await self.async_write(value.isoformat())


async def async_setup_entry(
    hass: HomeAssistant,
    entry: WattwerkConfigEntry,
    async_add_entities: AddConfigEntryEntitiesCallback,
) -> None:
    """Set up the date-time entities.

    Args:
        hass: Home Assistant.
        entry: The config entry.
        async_add_entities: Callback of the platform.
    """

    def factory(kind: str, device_id: str | None) -> Iterable[Entity]:
        return [
            WattwerkDateTime(entry, kind, device_id, description)
            for description in DATETIMES.get(kind, ())
        ]

    async_setup_device_entities(hass, entry, async_add_entities, factory)
