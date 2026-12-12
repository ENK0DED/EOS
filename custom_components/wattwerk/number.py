"""Number entities of the Wattwerk integration: limits and targets of the configuration."""

from __future__ import annotations

from collections.abc import Iterable
from dataclasses import dataclass

from homeassistant.components.number import (
    NumberDeviceClass,
    NumberEntity,
    NumberEntityDescription,
    NumberMode,
)
from homeassistant.const import PERCENTAGE, EntityCategory, UnitOfEnergy, UnitOfPower, UnitOfTime
from homeassistant.core import HomeAssistant
from homeassistant.helpers.entity import Entity
from homeassistant.helpers.entity_platform import AddConfigEntryEntitiesCallback

from .const import (
    KIND_APPLIANCE,
    KIND_BATTERY,
    KIND_HEAT_SOURCE,
    KIND_INVERTER,
    KIND_VEHICLE,
    SYSTEM,
)
from .coordinator import WattwerkConfigEntry
from .entity import WattwerkConfigEntity, async_setup_device_entities
from .models import as_float

PARALLEL_UPDATES = 1


@dataclass(frozen=True, kw_only=True)
class WattwerkNumberDescription(NumberEntityDescription):
    """Number bound to one setting."""

    setting: str
    integer: bool = False


def _power(
    key: str, setting: str, maximum: float = 50000, **kwargs: object
) -> WattwerkNumberDescription:
    """Return the description of a power limit [W].

    Args:
        key: Key and translation key.
        setting: Path of the setting.
        maximum: Highest value.
        **kwargs: Further fields of the description.
    """
    return WattwerkNumberDescription(
        key=key,
        translation_key=key,
        setting=setting,
        device_class=NumberDeviceClass.POWER,
        native_unit_of_measurement=UnitOfPower.WATT,
        native_min_value=0,
        native_max_value=maximum,
        native_step=50,
        mode=NumberMode.BOX,
        **kwargs,  # type: ignore[arg-type]
    )


def _percent(key: str, setting: str) -> WattwerkNumberDescription:
    """Return the description of a state of charge setting [%].

    Args:
        key: Key and translation key.
        setting: Path of the setting.
    """
    return WattwerkNumberDescription(
        key=key,
        translation_key=key,
        setting=setting,
        native_unit_of_measurement=PERCENTAGE,
        native_min_value=0,
        native_max_value=100,
        native_step=1,
        mode=NumberMode.SLIDER,
        integer=True,
    )


NUMBERS: dict[str, tuple[WattwerkNumberDescription, ...]] = {
    SYSTEM: (
        _power("grid_import_limit", "devices/grid_connection/import_limit_w", 200000),
        _power("grid_export_limit", "devices/grid_connection/export_limit_w", 200000),
        WattwerkNumberDescription(
            key="horizon",
            translation_key="horizon",
            setting="optimization/horizon_hours",
            native_unit_of_measurement=UnitOfTime.HOURS,
            native_min_value=1,
            native_max_value=168,
            native_step=1,
            mode=NumberMode.BOX,
            entity_category=EntityCategory.CONFIG,
            integer=True,
        ),
    ),
    KIND_BATTERY: (
        _percent("min_soc", "min_soc_percentage"),
        _percent("max_soc", "max_soc_percentage"),
        _power("max_charge_power", "profile_adjustment/max_charge_power_w"),
        _power("max_discharge_power", "profile_adjustment/max_discharge_power_w"),
        WattwerkNumberDescription(
            key="capacity",
            translation_key="capacity",
            setting="profile_adjustment/nominal_capacity_wh",
            device_class=NumberDeviceClass.ENERGY_STORAGE,
            native_unit_of_measurement=UnitOfEnergy.WATT_HOUR,
            # The server needs a capacity above 0; the smallest step is the minimum.
            native_min_value=100,
            native_max_value=500000,
            native_step=100,
            mode=NumberMode.BOX,
            entity_category=EntityCategory.CONFIG,
            integer=True,
        ),
    ),
    KIND_VEHICLE: (
        _percent("target_soc", "min_soc_percentage"),
        _percent("max_soc", "max_soc_percentage"),
        _power("max_charge_power", "profile_adjustment/max_charge_power_w"),
    ),
    KIND_INVERTER: (
        _power("max_power", "profile_adjustment/max_power_w", 100000),
        _power("max_ac_charge_power", "profile_adjustment/max_ac_charge_power_w", 100000),
    ),
    KIND_APPLIANCE: (
        WattwerkNumberDescription(
            key="consumption",
            translation_key="consumption",
            setting="consumption_wh",
            device_class=NumberDeviceClass.ENERGY,
            native_unit_of_measurement=UnitOfEnergy.WATT_HOUR,
            # The server needs an energy above 0; the smallest step is the minimum.
            native_min_value=10,
            native_max_value=100000,
            native_step=10,
            mode=NumberMode.BOX,
            integer=True,
        ),
        WattwerkNumberDescription(
            key="duration",
            translation_key="duration",
            setting="duration_h",
            device_class=NumberDeviceClass.DURATION,
            native_unit_of_measurement=UnitOfTime.HOURS,
            native_min_value=1,
            native_max_value=24,
            native_step=1,
            mode=NumberMode.BOX,
            integer=True,
        ),
        WattwerkNumberDescription(
            key="cycles",
            translation_key="cycles",
            setting="num_cycles",
            native_min_value=1,
            native_max_value=10,
            native_step=1,
            mode=NumberMode.BOX,
            integer=True,
        ),
    ),
    KIND_HEAT_SOURCE: (
        _power("max_electric_power", "max_electric_power_w"),
        _power("min_electric_power", "min_electric_power_w"),
    ),
}


class WattwerkNumber(WattwerkConfigEntity, NumberEntity):
    """Number bound to one setting of the server."""

    entity_description: WattwerkNumberDescription

    def __init__(
        self,
        entry: WattwerkConfigEntry,
        kind: str,
        device_id: str | None,
        description: WattwerkNumberDescription,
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
    def native_value(self) -> float | None:
        """Current value."""
        return as_float(self.config_value)

    async def async_set_native_value(self, value: float) -> None:
        """Write a new value.

        Args:
            value: New value.
        """
        await self.async_write(int(round(value)) if self.entity_description.integer else value)


async def async_setup_entry(
    hass: HomeAssistant,
    entry: WattwerkConfigEntry,
    async_add_entities: AddConfigEntryEntitiesCallback,
) -> None:
    """Set up the number entities.

    Args:
        hass: Home Assistant.
        entry: The config entry.
        async_add_entities: Callback of the platform.
    """

    def factory(kind: str, device_id: str | None) -> Iterable[Entity]:
        return [
            WattwerkNumber(entry, kind, device_id, description)
            for description in NUMBERS.get(kind, ())
        ]

    async_setup_device_entities(hass, entry, async_add_entities, factory)
