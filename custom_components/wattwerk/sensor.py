"""Sensors of the Wattwerk integration: plan, forecasts, costs and server state."""

from __future__ import annotations

from collections.abc import Callable, Iterable
from dataclasses import dataclass
from datetime import datetime, timedelta
from typing import Any, TypeAlias, cast

from homeassistant.components.sensor import (
    SensorDeviceClass,
    SensorEntity,
    SensorEntityDescription,
    SensorStateClass,
)
from homeassistant.const import (
    PERCENTAGE,
    EntityCategory,
    UnitOfEnergy,
    UnitOfPower,
    UnitOfTemperature,
    UnitOfTime,
)
from homeassistant.core import HomeAssistant
from homeassistant.helpers.entity import Entity
from homeassistant.helpers.entity_platform import AddConfigEntryEntitiesCallback
from homeassistant.helpers.typing import StateType
from homeassistant.util import dt as dt_util

from .const import (
    APPLIANCE_MODES,
    BATTERY_MODES,
    FORECAST_FEED_IN,
    FORECAST_KEYS,
    FORECAST_LOAD,
    FORECAST_PRICE,
    FORECAST_PV,
    KIND_APPLIANCE,
    KIND_BATTERY,
    KIND_HEAT_SOURCE,
    KIND_INVERTER,
    KIND_VEHICLE,
    SYSTEM,
)
from .coordinator import WattwerkConfigEntry
from .entity import WattwerkConfigEntity, WattwerkPlanEntity, async_setup_device_entities
from .models import (
    PlanData,
    Point,
    as_float,
    energy_between,
    parse_datetime,
    plan_totals,
    series_attribute,
    value_at,
)

PARALLEL_UPDATES = 0

PlanValue: TypeAlias = Callable[["WattwerkPlanSensor", PlanData, datetime], StateType | datetime]
PlanAttributes: TypeAlias = Callable[
    ["WattwerkPlanSensor", PlanData, datetime], dict[str, Any] | None
]


@dataclass(frozen=True, kw_only=True)
class WattwerkPlanSensorDescription(SensorEntityDescription):
    """Sensor fed by the plan coordinator."""

    value_fn: PlanValue
    attributes_fn: PlanAttributes | None = None


#: Amounts are in euros: the server computes costs in EUR and its price providers
#: deliver EUR. They are shown as such, whatever the currency of Home Assistant.
CURRENCY = "EUR"
PRICE_UNIT = f"{CURRENCY}/{UnitOfEnergy.KILO_WATT_HOUR}"


def _forecast_value(key: str, scale: float = 1.0) -> PlanValue:
    """Return the value function of a forecast sensor.

    Args:
        key: Prediction key.
        scale: Factor applied to the value.
    """

    def value(sensor: WattwerkPlanSensor, data: PlanData, now: datetime) -> StateType:
        current = value_at(data.forecast(key), now)
        return round(current * scale, 6) if current is not None else None

    return value


def _forecast_attributes(key: str, energy: bool) -> PlanAttributes:
    """Return the attribute function of a forecast sensor.

    Args:
        key: Prediction key.
        energy: Add the energy of today and tomorrow (for power forecasts).
    """

    def attributes(sensor: WattwerkPlanSensor, data: PlanData, now: datetime) -> dict[str, Any]:
        points = data.forecast(key)
        result: dict[str, Any] = {"forecast": series_attribute(points)}
        if energy:
            # Days are the days of the time zone of Home Assistant. A total counts
            # only values the provider delivered (the data frame fills the hours
            # before the first one); a day they do not cover completely is unknown.
            today = dt_util.start_of_local_day(dt_util.as_local(now))
            tomorrow = dt_util.start_of_local_day(today + timedelta(days=1, hours=12))
            after = dt_util.start_of_local_day(tomorrow + timedelta(days=1, hours=12))
            span = data.delivered.get(key)
            for name, start, end in (
                ("energy_today_kwh", today, tomorrow),
                ("energy_rest_of_today_kwh", now, tomorrow),
                ("energy_tomorrow_kwh", tomorrow, after),
            ):
                result[name] = _kwh(energy_between(points, start, end, span)) if span else None
        elif points:
            values = [point.value for point in points]
            result["minimum"] = min(values)
            result["maximum"] = max(values)
            result["average"] = round(sum(values) / len(values), 6)
        return result

    return attributes


def _kwh(energy_wh: float | None) -> float | None:
    """Return an energy in kWh, rounded; None stays None.

    Args:
        energy_wh: Energy [Wh].
    """
    return round(energy_wh / 1000.0, 3) if energy_wh is not None else None


def _total(name: str, scale: float = 1.0) -> PlanValue:
    """Return the value function of a cost or energy total of the plan.

    Args:
        name: Field of ``PlanTotals``.
        scale: Factor applied to the value.
    """

    def value(sensor: WattwerkPlanSensor, data: PlanData, now: datetime) -> StateType:
        total = getattr(plan_totals(data.solution), name)
        return round(total * scale, 4) if total is not None else None

    return value


def _age_minutes(sensor: WattwerkPlanSensor, data: PlanData, now: datetime) -> StateType:
    """Return the minutes since the last run."""
    last = data.last_run
    return round((now - last).total_seconds() / 60.0, 1) if last else None


def _plan_time(field: str) -> PlanValue:
    """Return the value function of a time of the plan.

    Args:
        field: Field of the plan.
    """

    def value(sensor: WattwerkPlanSensor, data: PlanData, now: datetime) -> datetime | None:
        return parse_datetime((data.plan or {}).get(field))

    return value


SYSTEM_SENSORS: tuple[WattwerkPlanSensorDescription, ...] = (
    WattwerkPlanSensorDescription(
        key="last_optimization",
        translation_key="last_optimization",
        device_class=SensorDeviceClass.TIMESTAMP,
        value_fn=lambda sensor, data, now: data.last_run,
    ),
    WattwerkPlanSensorDescription(
        key="optimization_age",
        translation_key="optimization_age",
        device_class=SensorDeviceClass.DURATION,
        native_unit_of_measurement=UnitOfTime.MINUTES,
        state_class=SensorStateClass.MEASUREMENT,
        suggested_display_precision=0,
        value_fn=_age_minutes,
    ),
    WattwerkPlanSensorDescription(
        key="plan_created",
        translation_key="plan_created",
        device_class=SensorDeviceClass.TIMESTAMP,
        value_fn=_plan_time("generated_at"),
    ),
    WattwerkPlanSensorDescription(
        key="plan_valid_until",
        translation_key="plan_valid_until",
        device_class=SensorDeviceClass.TIMESTAMP,
        value_fn=_plan_time("valid_until"),
    ),
    WattwerkPlanSensorDescription(
        key="costs",
        translation_key="costs",
        device_class=SensorDeviceClass.MONETARY,
        native_unit_of_measurement=CURRENCY,
        suggested_display_precision=2,
        value_fn=_total("costs"),
    ),
    WattwerkPlanSensorDescription(
        key="revenue",
        translation_key="revenue",
        device_class=SensorDeviceClass.MONETARY,
        native_unit_of_measurement=CURRENCY,
        suggested_display_precision=2,
        value_fn=_total("revenue"),
    ),
    WattwerkPlanSensorDescription(
        key="net_costs",
        translation_key="net_costs",
        device_class=SensorDeviceClass.MONETARY,
        native_unit_of_measurement=CURRENCY,
        suggested_display_precision=2,
        value_fn=_total("net_costs"),
    ),
    WattwerkPlanSensorDescription(
        key="savings",
        translation_key="savings",
        device_class=SensorDeviceClass.MONETARY,
        native_unit_of_measurement=CURRENCY,
        suggested_display_precision=2,
        value_fn=_total("savings"),
        attributes_fn=lambda sensor, data, now: {
            "grid_only_costs": _total("grid_only_costs")(sensor, data, now)
        },
    ),
    WattwerkPlanSensorDescription(
        key="losses",
        translation_key="losses",
        device_class=SensorDeviceClass.ENERGY,
        native_unit_of_measurement=UnitOfEnergy.KILO_WATT_HOUR,
        suggested_display_precision=2,
        value_fn=_total("losses_wh", 0.001),
    ),
    WattwerkPlanSensorDescription(
        key="pv_forecast",
        translation_key="pv_forecast",
        device_class=SensorDeviceClass.POWER,
        native_unit_of_measurement=UnitOfPower.WATT,
        state_class=SensorStateClass.MEASUREMENT,
        suggested_display_precision=0,
        value_fn=_forecast_value(FORECAST_KEYS[FORECAST_PV]),
        attributes_fn=_forecast_attributes(FORECAST_KEYS[FORECAST_PV], energy=True),
    ),
    WattwerkPlanSensorDescription(
        key="load_forecast",
        translation_key="load_forecast",
        device_class=SensorDeviceClass.POWER,
        native_unit_of_measurement=UnitOfPower.WATT,
        state_class=SensorStateClass.MEASUREMENT,
        suggested_display_precision=0,
        value_fn=_forecast_value(FORECAST_KEYS[FORECAST_LOAD]),
        attributes_fn=_forecast_attributes(FORECAST_KEYS[FORECAST_LOAD], energy=True),
    ),
    WattwerkPlanSensorDescription(
        key="electricity_price",
        translation_key="electricity_price",
        native_unit_of_measurement=PRICE_UNIT,
        state_class=SensorStateClass.MEASUREMENT,
        suggested_display_precision=4,
        value_fn=_forecast_value(FORECAST_KEYS[FORECAST_PRICE]),
        attributes_fn=_forecast_attributes(FORECAST_KEYS[FORECAST_PRICE], energy=False),
    ),
    WattwerkPlanSensorDescription(
        key="feed_in_tariff",
        translation_key="feed_in_tariff",
        native_unit_of_measurement=PRICE_UNIT,
        state_class=SensorStateClass.MEASUREMENT,
        suggested_display_precision=4,
        value_fn=_forecast_value(FORECAST_KEYS[FORECAST_FEED_IN]),
        attributes_fn=_forecast_attributes(FORECAST_KEYS[FORECAST_FEED_IN], energy=False),
    ),
    WattwerkPlanSensorDescription(
        key="plan_warnings",
        translation_key="plan_warnings",
        state_class=SensorStateClass.MEASUREMENT,
        value_fn=lambda sensor, data, now: len(data.warnings()),
        attributes_fn=lambda sensor, data, now: {
            "warnings": [
                {
                    "code": warning.get("code"),
                    "message": warning.get("message"),
                    "devices": warning.get("devices") or [],
                }
                for warning in data.warnings()
            ]
        },
    ),
    WattwerkPlanSensorDescription(
        key="server_version",
        translation_key="server_version",
        entity_category=EntityCategory.DIAGNOSTIC,
        value_fn=lambda sensor, data, now: data.health.get("version"),
        attributes_fn=lambda sensor, data, now: {"started_at": data.health.get("started_at")},
    ),
)


def _mode_now(sensor: WattwerkPlanSensor, data: PlanData, now: datetime) -> StateType:
    """Return the mode of the device now, in lower case."""
    schedule = data.schedule(sensor.device_id, now)
    step = schedule.current(now) if schedule else None
    return _mode_option(sensor, step.mode if step else None)


def _mode_now_attributes(
    sensor: WattwerkPlanSensor, data: PlanData, now: datetime
) -> dict[str, Any]:
    """Return factor, limits, start and end of the current step."""
    schedule = data.schedule(sensor.device_id, now)
    step = schedule.current(now) if schedule else None
    if step is None:
        return {}
    attributes: dict[str, Any] = {
        "factor": step.factor,
        "since": step.start.isoformat(),
        "until": step.end.isoformat() if step.end else None,
    }
    # They can change from step to step within a mode.
    for key in ("peak_shaving_threshold_w", "pv_charge_limit_w"):
        limit = as_float(step.instruction.get(key))
        if limit is not None:
            attributes[key] = limit
    return attributes


def _mode_next(sensor: WattwerkPlanSensor, data: PlanData, now: datetime) -> StateType:
    """Return the mode of the next change."""
    schedule = data.schedule(sensor.device_id, now)
    step = schedule.next_change(now) if schedule else None
    return _mode_option(sensor, step.mode if step else None)


def _mode_next_attributes(
    sensor: WattwerkPlanSensor, data: PlanData, now: datetime
) -> dict[str, Any]:
    """Return factor and time of the next change."""
    schedule = data.schedule(sensor.device_id, now)
    step = schedule.next_change(now) if schedule else None
    if step is None:
        return {}
    return {"factor": step.factor, "at": step.start.isoformat()}


def _next_change(sensor: WattwerkPlanSensor, data: PlanData, now: datetime) -> datetime | None:
    """Return the time of the next change of the device."""
    schedule = data.schedule(sensor.device_id, now)
    step = schedule.next_change(now) if schedule else None
    return step.start if step else None


def _next_start(sensor: WattwerkPlanSensor, data: PlanData, now: datetime) -> datetime | None:
    """Return the next start of a run of an appliance."""
    schedule = data.schedule(sensor.device_id, now)
    step = schedule.next_with_mode(now, "RUN") if schedule else None
    return step.start if step else None


def _soc_points(sensor: WattwerkPlanSensor, data: PlanData) -> list[Point]:
    """Return the planned state of charge of the device as a factor."""
    return data.solution_series(f"{sensor.device_id}_soc_factor")


def _planned_soc(sensor: WattwerkPlanSensor, data: PlanData, now: datetime) -> StateType:
    """Return the planned state of charge now [%]."""
    points = _soc_points(sensor, data)
    current = value_at(points, now)
    if current is None and points and now < points[0].start:
        current = points[0].value
    return round(current * 100.0, 1) if current is not None else None


def _planned_soc_attributes(
    sensor: WattwerkPlanSensor, data: PlanData, now: datetime
) -> dict[str, Any]:
    """Return the planned state of charge as a series [%] and in the last slot.

    The server gives the state of charge at the start of each slot; the charge at the
    end of the last slot is not known.
    """
    points = _soc_points(sensor, data)
    return {
        "forecast": series_attribute(points, 100.0),
        "at_start_of_last_slot": round(points[-1].value * 100.0, 1) if points else None,
        "last_slot_start": points[-1].start.isoformat() if points else None,
    }


def _target_temperature(sensor: WattwerkPlanSensor, data: PlanData, now: datetime) -> StateType:
    """Return the planned room target temperature of the first zone of a heat source."""
    interval = current_thermal_interval(sensor, data, now)
    return as_float(interval.get("target_temperature_c")) if interval else None


def current_thermal_interval(
    entity: WattwerkPlanEntity, data: PlanData, now: datetime
) -> dict[str, Any] | None:
    """Return the interval of the thermal plan in force for the first zone of a heat source.

    Args:
        entity: Entity of the heat source.
        data: Data of the plan coordinator.
        now: Moment to look at.
    """
    config = entity.entry.runtime_data.config.data
    source = config.devices(KIND_HEAT_SOURCE).get(entity.device_id or "", {}) if config else {}
    zones = source.get("zone_ids") or []
    if not zones:
        return None
    for plan in data.thermal_plans:
        if plan.get("zone_id") != zones[0]:
            continue
        # A thermal plan is a lease: it counts only from its issue until its end.
        issued_at = parse_datetime(plan.get("issued_at"))
        valid_until = parse_datetime(plan.get("valid_until"))
        if issued_at is None or valid_until is None or not issued_at <= now < valid_until:
            continue
        for interval in plan.get("intervals") or []:
            start = parse_datetime(interval.get("start_datetime"))
            end = parse_datetime(interval.get("end_datetime"))
            if start and end and start <= now < end:
                return cast(dict[str, Any], interval)
    return None


def _mode_option(sensor: WattwerkPlanSensor, mode: str | None) -> str | None:
    """Return the mode as an option of the enum sensor, None if unknown.

    Args:
        sensor: The sensor.
        mode: Operation mode of the server.
    """
    if mode is None:
        return None
    option = mode.lower()
    return option if option in (sensor.options or []) else None


BATTERY_OPTIONS = [mode.lower() for mode in BATTERY_MODES]
APPLIANCE_OPTIONS = [mode.lower() for mode in APPLIANCE_MODES]


def _storage_sensors() -> tuple[WattwerkPlanSensorDescription, ...]:
    """Return the sensors of batteries and vehicles."""
    return (
        WattwerkPlanSensorDescription(
            key="mode_now",
            translation_key="storage_mode_now",
            device_class=SensorDeviceClass.ENUM,
            options=BATTERY_OPTIONS,
            value_fn=_mode_now,
            attributes_fn=_mode_now_attributes,
        ),
        WattwerkPlanSensorDescription(
            key="mode_next",
            translation_key="storage_mode_next",
            device_class=SensorDeviceClass.ENUM,
            options=BATTERY_OPTIONS,
            value_fn=_mode_next,
            attributes_fn=_mode_next_attributes,
        ),
        WattwerkPlanSensorDescription(
            key="next_change",
            translation_key="next_change",
            device_class=SensorDeviceClass.TIMESTAMP,
            value_fn=_next_change,
        ),
        WattwerkPlanSensorDescription(
            key="planned_soc",
            translation_key="planned_soc",
            native_unit_of_measurement=PERCENTAGE,
            device_class=SensorDeviceClass.BATTERY,
            state_class=SensorStateClass.MEASUREMENT,
            suggested_display_precision=0,
            value_fn=_planned_soc,
            attributes_fn=_planned_soc_attributes,
        ),
    )


APPLIANCE_SENSORS: tuple[WattwerkPlanSensorDescription, ...] = (
    WattwerkPlanSensorDescription(
        key="mode_now",
        translation_key="appliance_mode_now",
        device_class=SensorDeviceClass.ENUM,
        options=APPLIANCE_OPTIONS,
        value_fn=_mode_now,
        attributes_fn=_mode_now_attributes,
    ),
    WattwerkPlanSensorDescription(
        key="next_start",
        translation_key="next_start",
        device_class=SensorDeviceClass.TIMESTAMP,
        value_fn=_next_start,
    ),
    WattwerkPlanSensorDescription(
        key="next_change",
        translation_key="next_change",
        device_class=SensorDeviceClass.TIMESTAMP,
        value_fn=_next_change,
    ),
)

HEAT_SOURCE_SENSORS: tuple[WattwerkPlanSensorDescription, ...] = (
    WattwerkPlanSensorDescription(
        key="target_temperature",
        translation_key="target_temperature",
        device_class=SensorDeviceClass.TEMPERATURE,
        native_unit_of_measurement=UnitOfTemperature.CELSIUS,
        state_class=SensorStateClass.MEASUREMENT,
        suggested_display_precision=1,
        value_fn=_target_temperature,
    ),
)

PLAN_SENSORS: dict[str, tuple[WattwerkPlanSensorDescription, ...]] = {
    SYSTEM: SYSTEM_SENSORS,
    KIND_BATTERY: _storage_sensors(),
    KIND_VEHICLE: _storage_sensors(),
    KIND_APPLIANCE: APPLIANCE_SENSORS,
    KIND_HEAT_SOURCE: HEAT_SOURCE_SENSORS,
}


class WattwerkPlanSensor(WattwerkPlanEntity, SensorEntity):
    """Sensor fed by the plan coordinator."""

    entity_description: WattwerkPlanSensorDescription
    _unrecorded_attributes = frozenset({"forecast", "warnings"})

    def __init__(
        self,
        entry: WattwerkConfigEntry,
        kind: str,
        device_id: str | None,
        description: WattwerkPlanSensorDescription,
    ) -> None:
        """Create the sensor.

        Args:
            entry: The config entry.
            kind: Device kind, or ``system``.
            device_id: Device id of the server, None for the system.
            description: Description of the sensor.
        """
        super().__init__(entry, kind, device_id, description.key)
        self.entity_description = description

    @property
    def native_value(self) -> StateType | datetime:
        """Value of the sensor."""
        data = self.coordinator.data
        if data is None:
            return None
        return self.entity_description.value_fn(self, data, dt_util.utcnow())

    @property
    def extra_state_attributes(self) -> dict[str, Any] | None:
        """Additional attributes, e.g. the forecast series."""
        data = self.coordinator.data
        if data is None or self.entity_description.attributes_fn is None:
            return None
        return self.entity_description.attributes_fn(self, data, dt_util.utcnow())


class MeasurementDeliverySensor(WattwerkConfigEntity, SensorEntity):
    """Pending uploads and delivery health of the local integration."""

    _attr_translation_key = "measurement_delivery"
    _attr_entity_category = EntityCategory.DIAGNOSTIC

    def __init__(self, entry: WattwerkConfigEntry) -> None:
        """Attach to the system device with configured measurement mappings."""
        super().__init__(entry, SYSTEM, None, "measurement_delivery", "general")

    async def async_added_to_hass(self) -> None:
        """Update delivery health when the queue changes."""
        await super().async_added_to_hass()
        pusher = self.entry.runtime_data.pusher
        if pusher:
            pusher.on_delivery = self.async_write_ha_state
            self.async_on_remove(lambda: setattr(pusher, "on_delivery", lambda: None))

    @property
    def native_value(self) -> int | None:
        """Number of outstanding readings."""
        pusher = self.entry.runtime_data.pusher
        return int(pusher.delivery["pending"]) if pusher else None

    @property
    def extra_state_attributes(self) -> dict[str, Any]:
        """Counters since setup and time of the last successful upload."""
        pusher = self.entry.runtime_data.pusher
        return pusher.delivery if pusher else {}


class WattwerkBackupSensor(WattwerkConfigEntity, SensorEntity):
    """Number of configuration backups on the server."""

    _attr_translation_key = "config_backups"
    _attr_entity_category = EntityCategory.DIAGNOSTIC
    _attr_state_class = SensorStateClass.MEASUREMENT

    def __init__(self, entry: WattwerkConfigEntry) -> None:
        """Create the sensor.

        Args:
            entry: The config entry.
        """
        super().__init__(entry, SYSTEM, None, "config_backups", "general")

    @property
    def native_value(self) -> int | None:
        """Number of backups."""
        return len(self.coordinator.data.backups) if self.coordinator.data else None

    @property
    def extra_state_attributes(self) -> dict[str, Any]:
        """Ids of the backups, newest first."""
        backups = self.coordinator.data.backups if self.coordinator.data else {}
        return {"backups": sorted(backups, reverse=True)}


class WattwerkInverterPowerSensor(WattwerkConfigEntity, SensorEntity):
    """Effective maximum AC power of an inverter."""

    _attr_translation_key = "effective_max_power"
    _attr_entity_category = EntityCategory.DIAGNOSTIC
    _attr_device_class = SensorDeviceClass.POWER
    _attr_native_unit_of_measurement = UnitOfPower.WATT

    def __init__(self, entry: WattwerkConfigEntry, device_id: str) -> None:
        """Create the sensor.

        Args:
            entry: The config entry.
            device_id: Device id of the inverter.
        """
        super().__init__(
            entry, KIND_INVERTER, device_id, "effective_max_power", "effective_max_power_w"
        )

    @property
    def native_value(self) -> float | None:
        """Effective maximum power [W]."""
        return as_float(self.config_value)


async def async_setup_entry(
    hass: HomeAssistant,
    entry: WattwerkConfigEntry,
    async_add_entities: AddConfigEntryEntitiesCallback,
) -> None:
    """Set up the sensors.

    Args:
        hass: Home Assistant.
        entry: The config entry.
        async_add_entities: Callback of the platform.
    """

    def factory(kind: str, device_id: str | None) -> Iterable[Entity]:
        entities: list[Entity] = [
            WattwerkPlanSensor(entry, kind, device_id, description)
            for description in PLAN_SENSORS.get(kind, ())
        ]
        if kind == SYSTEM:
            entities.append(WattwerkBackupSensor(entry))
            if entry.runtime_data.pusher:
                entities.append(MeasurementDeliverySensor(entry))
        if kind == KIND_INVERTER and device_id is not None:
            entities.append(WattwerkInverterPowerSensor(entry, device_id))
        return entities

    async_setup_device_entities(hass, entry, async_add_entities, factory)
