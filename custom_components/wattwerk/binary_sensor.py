"""Binary sensors of the Wattwerk integration."""

from __future__ import annotations

from collections.abc import Callable, Iterable
from dataclasses import dataclass
from datetime import datetime
from typing import Any

from homeassistant.components.binary_sensor import (
    BinarySensorDeviceClass,
    BinarySensorEntity,
    BinarySensorEntityDescription,
)
from homeassistant.const import EntityCategory
from homeassistant.core import HomeAssistant
from homeassistant.helpers.entity import Entity
from homeassistant.helpers.entity_platform import AddConfigEntryEntitiesCallback
from homeassistant.util import dt as dt_util

from .const import (
    FORECAST_FEED_IN,
    FORECAST_LOAD,
    FORECAST_PRICE,
    FORECAST_PROVIDER_SECTIONS,
    FORECAST_PV,
    KIND_HEAT_SOURCE,
    SYSTEM,
)
from .coordinator import WattwerkConfigEntry
from .entity import WattwerkPlanEntity, async_setup_device_entities
from .models import PlanData, parse_datetime
from .sensor import current_thermal_interval

PARALLEL_UPDATES = 0


@dataclass(frozen=True, kw_only=True)
class WattwerkBinarySensorDescription(BinarySensorEntityDescription):
    """Binary sensor fed by the plan coordinator."""

    is_on_fn: Callable[[WattwerkBinarySensor, PlanData, datetime], bool | None]
    attributes_fn: Callable[[WattwerkBinarySensor, PlanData, datetime], dict[str, Any]] | None = (
        None
    )


def _provider_failing(kind: str) -> WattwerkBinarySensorDescription:
    """Return the description of the provider problem sensor of a forecast kind.

    Args:
        kind: Forecast kind.
    """

    def is_on(sensor: WattwerkBinarySensor, data: PlanData, now: datetime) -> bool:
        return kind in data.provider_problems

    def attributes(sensor: WattwerkBinarySensor, data: PlanData, now: datetime) -> dict[str, Any]:
        config = sensor.entry.runtime_data.config.data
        provider = config.value(f"{FORECAST_PROVIDER_SECTIONS[kind]}/provider") if config else None
        return {"provider": provider, "reason": data.provider_problems.get(kind)}

    return WattwerkBinarySensorDescription(
        key=f"{kind}_provider_failing",
        translation_key=f"{kind}_provider_failing",
        device_class=BinarySensorDeviceClass.PROBLEM,
        entity_category=EntityCategory.DIAGNOSTIC,
        is_on_fn=is_on,
        attributes_fn=attributes,
    )


def _plan_valid_attributes(
    sensor: WattwerkBinarySensor, data: PlanData, now: datetime
) -> dict[str, Any]:
    """Return id and validity of the plan."""
    plan = data.plan or {}
    return {
        "plan_id": plan.get("id"),
        "valid_from": plan.get("valid_from"),
        "valid_until": plan.get("valid_until"),
    }


SYSTEM_BINARY_SENSORS: tuple[WattwerkBinarySensorDescription, ...] = (
    WattwerkBinarySensorDescription(
        key="plan_valid",
        translation_key="plan_valid",
        is_on_fn=lambda sensor, data, now: data.plan_valid(now),
        attributes_fn=_plan_valid_attributes,
    ),
    _provider_failing(FORECAST_PV),
    _provider_failing(FORECAST_LOAD),
    _provider_failing(FORECAST_PRICE),
    _provider_failing(FORECAST_FEED_IN),
)


def _heating_allowed(sensor: WattwerkBinarySensor, data: PlanData, now: datetime) -> bool | None:
    """Return whether the thermal plan allows heating now."""
    interval = current_thermal_interval(sensor, data, now)
    if interval is None:
        return None
    return bool(interval.get("heating_allowed", True))


HEAT_SOURCE_BINARY_SENSORS: tuple[WattwerkBinarySensorDescription, ...] = (
    WattwerkBinarySensorDescription(
        key="heating_allowed",
        translation_key="heating_allowed",
        is_on_fn=_heating_allowed,
    ),
)


class WattwerkBinarySensor(WattwerkPlanEntity, BinarySensorEntity):
    """Binary sensor fed by the plan coordinator."""

    entity_description: WattwerkBinarySensorDescription

    def __init__(
        self,
        entry: WattwerkConfigEntry,
        kind: str,
        device_id: str | None,
        description: WattwerkBinarySensorDescription,
    ) -> None:
        """Create the binary sensor.

        Args:
            entry: The config entry.
            kind: Device kind, or ``system``.
            device_id: Device id of the server, None for the system.
            description: Description of the sensor.
        """
        super().__init__(entry, kind, device_id, description.key)
        self.entity_description = description

    @property
    def is_on(self) -> bool | None:
        """State of the sensor."""
        data = self.coordinator.data
        if data is None:
            return None
        return self.entity_description.is_on_fn(self, data, dt_util.utcnow())

    @property
    def extra_state_attributes(self) -> dict[str, Any] | None:
        """Additional attributes."""
        data = self.coordinator.data
        if data is None or self.entity_description.attributes_fn is None:
            return None
        return self.entity_description.attributes_fn(self, data, dt_util.utcnow())


class WattwerkConnectedSensor(WattwerkPlanEntity, BinarySensorEntity):
    """Whether the server answers. Stays available when the server does not."""

    _attr_translation_key = "connected"
    _attr_device_class = BinarySensorDeviceClass.CONNECTIVITY
    _attr_entity_category = EntityCategory.DIAGNOSTIC

    def __init__(self, entry: WattwerkConfigEntry) -> None:
        """Create the sensor.

        Args:
            entry: The config entry.
        """
        super().__init__(entry, SYSTEM, None, "connected")

    @property
    def available(self) -> bool:
        """Always available."""
        return True

    @property
    def is_on(self) -> bool:
        """True while the last poll succeeded."""
        return self.coordinator.last_update_success

    @property
    def extra_state_attributes(self) -> dict[str, Any]:
        """Start time of the server process."""
        data = self.coordinator.data
        started = parse_datetime(data.health.get("started_at")) if data else None
        return {"started_at": started.isoformat() if started else None}


async def async_setup_entry(
    hass: HomeAssistant,
    entry: WattwerkConfigEntry,
    async_add_entities: AddConfigEntryEntitiesCallback,
) -> None:
    """Set up the binary sensors.

    Args:
        hass: Home Assistant.
        entry: The config entry.
        async_add_entities: Callback of the platform.
    """

    def factory(kind: str, device_id: str | None) -> Iterable[Entity]:
        if kind == SYSTEM:
            return [
                WattwerkConnectedSensor(entry),
                *(
                    WattwerkBinarySensor(entry, kind, None, description)
                    for description in SYSTEM_BINARY_SENSORS
                ),
            ]
        if kind == KIND_HEAT_SOURCE:
            return [
                WattwerkBinarySensor(entry, kind, device_id, description)
                for description in HEAT_SOURCE_BINARY_SENSORS
            ]
        return []

    async_setup_device_entities(hass, entry, async_add_entities, factory)
