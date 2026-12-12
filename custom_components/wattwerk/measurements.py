"""Push states of Home Assistant entities to the server as measurements."""

from __future__ import annotations

from collections.abc import Callable, Mapping
from dataclasses import dataclass, field
from datetime import datetime
import logging
import math
from typing import Any

from homeassistant.const import (
    PERCENTAGE,
    STATE_OFF,
    STATE_ON,
    STATE_UNAVAILABLE,
    STATE_UNKNOWN,
    UnitOfEnergy,
    UnitOfPower,
    UnitOfTemperature,
)
from homeassistant.core import (
    CALLBACK_TYPE,
    Event,
    EventStateChangedData,
    HomeAssistant,
    State,
    callback,
)
from homeassistant.helpers import entity_registry as er
from homeassistant.helpers.event import (
    async_call_later,
    async_track_state_change_event,
    async_track_time_interval,
)
from homeassistant.util import dt as dt_util

from .api import WattwerkClient, WattwerkError
from .const import MEASUREMENT_DEBOUNCE_SECONDS, MEASUREMENT_HEARTBEAT

_LOGGER = logging.getLogger(__name__)

#: States that mean "true" for presence and similar measurements.
_TRUE_STATES = {STATE_ON, "home", "detected", "open", "true"}
_FALSE_STATES = {STATE_OFF, "not_home", "clear", "closed", "false"}

_ENERGY_TO_WH: dict[str, float] = {
    UnitOfEnergy.WATT_HOUR: 1.0,
    UnitOfEnergy.KILO_WATT_HOUR: 1000.0,
    UnitOfEnergy.MEGA_WATT_HOUR: 1_000_000.0,
}
_POWER_TO_W: dict[str, float] = {
    UnitOfPower.WATT: 1.0,
    UnitOfPower.KILO_WATT: 1000.0,
    UnitOfPower.MEGA_WATT: 1_000_000.0,
}
#: Settings of the server that list energy meter readings in kWh (legacy convention).
_ENERGY_METER_SETTINGS = (
    "load_emr_keys",
    "grid_export_emr_keys",
    "grid_import_emr_keys",
    "pv_production_emr_keys",
)


@dataclass(frozen=True, slots=True)
class MeasurementUnits:
    """What the server expects for its measurement keys (``measurement`` settings)."""

    #: Typed channels by key: ``quantity`` and ``unit`` (``measurement.channels``).
    channels: Mapping[str, Mapping[str, Any]] = field(default_factory=dict)
    #: Keys that are energy meter readings in kWh (``measurement.*_emr_keys``).
    energy_meter_keys: frozenset[str] = frozenset()

    @classmethod
    def from_settings(cls, settings: Any) -> MeasurementUnits:
        """Read the units from the ``measurement`` section of the configuration.

        Args:
            settings: The section, None if unknown.
        """
        if not isinstance(settings, Mapping):
            return cls()
        raw = settings.get("channels")
        channels = (
            {str(key): value for key, value in raw.items() if isinstance(value, Mapping)}
            if isinstance(raw, Mapping)
            else {}
        )
        keys: set[str] = set()
        for name in _ENERGY_METER_SETTINGS:
            value = settings.get(name)
            if isinstance(value, list):
                keys.update(str(key) for key in value)
        return cls(channels=channels, energy_meter_keys=frozenset(keys))

    def is_interval_energy(self, key: str) -> bool:
        """Return whether a key holds the energy of one interval.

        Such a reading is sent only when it changes: sent again, the server would
        count the same energy twice.

        Args:
            key: Measurement key.
        """
        return (self.channels.get(key) or {}).get("quantity") == "interval_energy"


def convert_state(key: str, state: State | None, units: MeasurementUnits) -> float | None:
    """Convert an entity state into the value of a measurement key.

    A typed channel of the server (``measurement.channels``) sets the unit first.
    Otherwise units follow the key: ``...soc-factor`` is a factor (0 to 1), energy
    meter keys are kWh, keys ending in ``-w`` are W, keys ending in ``degc`` are °C.
    A state without a unit is taken to be in the unit of the key.

    Args:
        key: Measurement key of the server.
        state: State of the mapped entity.
        units: What the server expects for its keys.

    Returns:
        The value, or None when the state has no usable value: unknown, not a finite
        number, a unit that does not fit the key, or a factor outside 0 to 1.
    """
    if state is None or state.state in (STATE_UNKNOWN, STATE_UNAVAILABLE, ""):
        return None
    unit = state.attributes.get("unit_of_measurement") or None
    channel = units.channels.get(key)
    if channel is not None:
        return _convert_channel(state, unit, channel)
    normalized = key.lower().replace("_", "-")
    if normalized.endswith("soc-factor"):
        value = _number(state)
        if value is None or unit not in (None, PERCENTAGE):
            return None
        if unit == PERCENTAGE:
            value /= 100.0
        return value if 0.0 <= value <= 1.0 else None
    if key in units.energy_meter_keys:
        return _scaled(state, unit, _ENERGY_TO_WH, UnitOfEnergy.KILO_WATT_HOUR)
    if normalized.endswith("-w"):
        return _scaled(state, unit, _POWER_TO_W, UnitOfPower.WATT)
    if normalized.endswith("degc"):
        return _celsius(state, unit)
    raw = state.state.lower()
    if raw in _TRUE_STATES:
        return 1.0
    if raw in _FALSE_STATES:
        return 0.0
    return _number(state)


def _number(state: State) -> float | None:
    """Return the state as a finite number, None if it is none.

    Args:
        state: State of an entity.
    """
    try:
        value = float(state.state)
    except ValueError:
        return None
    return value if math.isfinite(value) else None


def _convert_channel(state: State, unit: str | None, channel: Mapping[str, Any]) -> float | None:
    """Convert a state into the quantity and unit of a typed channel of the server.

    Args:
        state: State of an entity.
        unit: Unit of the state; None means the unit of the channel.
        channel: Channel settings with ``quantity`` and ``unit``.

    Returns:
        The value, None if the state does not fit the channel.
    """
    quantity = channel.get("quantity")
    target = str(channel.get("unit"))
    if quantity == "power":
        return _scaled(state, unit, _POWER_TO_W, target)
    if quantity in ("cumulative_energy", "interval_energy"):
        return _scaled(state, unit, _ENERGY_TO_WH, target)
    if quantity == "temperature":
        return _celsius(state, unit)
    if quantity == "presence":
        raw = state.state.lower()
        if raw in _TRUE_STATES:
            return 1.0
        if raw in _FALSE_STATES:
            return 0.0
        value = _number(state)
        return value if value in (0.0, 1.0) else None
    return None


def _scaled(state: State, unit: str | None, base: Mapping[str, float], target: str) -> float | None:
    """Return the state in a target unit.

    Args:
        state: State of an entity.
        unit: Unit of the state; None means the target unit.
        base: Factor to the base unit (W, Wh) by unit.
        target: Unit to convert to, a key of ``base``.

    Returns:
        The converted value, None for a unit that is not in ``base``.
    """
    value = _number(state)
    if value is None or unit is None:
        return value
    if unit not in base or target not in base:
        return None
    return value * base[unit] / base[target]


def _celsius(state: State, unit: str | None) -> float | None:
    """Return a temperature in °C.

    Args:
        state: State of an entity.
        unit: Unit of the state; None means °C.
    """
    value = _number(state)
    if value is None or unit in (None, UnitOfTemperature.CELSIUS):
        return value
    if unit == UnitOfTemperature.FAHRENHEIT:
        return (value - 32.0) * 5.0 / 9.0
    if unit == UnitOfTemperature.KELVIN:
        return value - 273.15
    return None


class MeasurementPusher:
    """Sends mapped entity states to the server.

    A change is sent after a short delay that collects changes of several entities into
    one request. All values are sent again every minute, so that unchanged values (a
    state of charge that does not move) stay fresh for the optimizer.
    """

    def __init__(
        self,
        hass: HomeAssistant,
        client: WattwerkClient,
        mapping: Mapping[str, str],
        units: Callable[[], MeasurementUnits],
        *,
        config_entry_id: str,
    ) -> None:
        """Create the pusher.

        Args:
            hass: Home Assistant.
            client: Client of the server.
            mapping: Entity ids by measurement key.
            units: Returns what the server expects for its measurement keys.
            config_entry_id: Entry whose own entities are never sent.
        """
        self.hass = hass
        self.client = client
        self.config_entry_id = config_entry_id
        self._own_warned: set[str] = set()
        self.mapping = {key: entity for key, entity in mapping.items() if entity}
        self._units = units
        self._pending: set[str] = set()
        self._cancel_debounce: CALLBACK_TYPE | None = None
        self._unsubscribers: list[CALLBACK_TYPE] = []
        self._failing = False
        self.last_sent: datetime | None = None
        self.last_values: dict[str, float] = {}

    @callback
    def async_start(self) -> None:
        """Start listening to the mapped entities."""
        if not self.mapping:
            return
        self._unsubscribers.append(
            async_track_state_change_event(
                self.hass, list(set(self.mapping.values())), self._async_state_changed
            )
        )
        self._unsubscribers.append(
            async_track_time_interval(self.hass, self._async_heartbeat, MEASUREMENT_HEARTBEAT)
        )
        self._queue_all()

    @callback
    def async_stop(self) -> None:
        """Stop listening."""
        for unsubscribe in self._unsubscribers:
            unsubscribe()
        self._unsubscribers.clear()
        if self._cancel_debounce:
            self._cancel_debounce()
            self._cancel_debounce = None

    @callback
    def _async_state_changed(self, event: Event[EventStateChangedData]) -> None:
        """Queue the keys of a changed entity.

        Args:
            event: State change event.
        """
        entity_id = event.data["entity_id"]
        self._pending.update(key for key, mapped in self.mapping.items() if mapped == entity_id)
        self._schedule()

    @callback
    def _async_heartbeat(self, _now: datetime) -> None:
        """Queue all keys again."""
        self._queue_all()

    @callback
    def _queue_all(self) -> None:
        """Queue all keys except interval energy, which is sent only when it changes."""
        units = self._units()
        self._pending.update(key for key in self.mapping if not units.is_interval_energy(key))
        self._schedule()

    @callback
    def _schedule(self) -> None:
        """Send the queued keys after the debounce delay."""
        if self._cancel_debounce is None:
            self._cancel_debounce = async_call_later(
                self.hass, MEASUREMENT_DEBOUNCE_SECONDS, self._async_fire
            )

    async def _async_fire(self, _now: datetime) -> None:
        """Send the queued keys."""
        self._cancel_debounce = None
        keys, self._pending = self._pending, set()
        await self.async_send(keys)

    def _is_own_entity(self, entity_id: str) -> bool:
        """Return whether an entity belongs to the config entry of this pusher.

        Args:
            entity_id: Entity id.
        """
        registered = er.async_get(self.hass).async_get(entity_id)
        return registered is not None and registered.config_entry_id == self.config_entry_id

    async def async_send(
        self, keys: set[str] | None = None, *, raise_errors: bool = False
    ) -> dict[str, float]:
        """Send the current values of the given keys now.

        Args:
            keys: Measurement keys; all mapped keys if None.
            raise_errors: Raise when the server refuses or cannot be reached, instead of
                logging it.

        Returns:
            The values that were sent, by key.

        Raises:
            WattwerkError: Sending failed and ``raise_errors`` is set.
        """
        units = self._units()
        values: dict[str, float] = {}
        for key in sorted(keys if keys is not None else self.mapping):
            entity_id = self.mapping.get(key)
            if entity_id is None:
                continue
            if self._is_own_entity(entity_id):
                if key not in self._own_warned:
                    _LOGGER.warning(
                        "%s is a planned or forecast value of this server; it is not sent "
                        "as measurement %s",
                        entity_id,
                        key,
                    )
                    self._own_warned.add(key)
                continue
            value = convert_state(key, self.hass.states.get(entity_id), units)
            if value is not None:
                values[key] = value
        if not values:
            return {}
        now = dt_util.utcnow()
        try:
            await self.client.put_measurements(now, values)
        except WattwerkError as err:
            if not self._failing:
                _LOGGER.warning("Sending measurements to the server failed: %s", err)
            self._failing = True
            if raise_errors:
                raise
            return {}
        if self._failing:
            _LOGGER.info("Sending measurements to the server works again")
        self._failing = False
        self.last_sent = now
        self.last_values.update(values)
        return values
