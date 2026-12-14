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
#: States that hold no value at all; leaving them out needs no warning.
_NO_VALUE_STATES = {STATE_UNKNOWN, STATE_UNAVAILABLE, ""}
#: Interval energy readings kept per key while the server cannot be reached.
MAX_QUEUED_READINGS = 96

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
        number, a unit that does not fit the key, or a value ``valid_value`` refuses.
    """
    value = _convert(key, state, units)
    return value if value is not None and valid_value(key, value, units) else None


def valid_value(key: str, value: float, units: MeasurementUnits) -> bool:
    """Return whether a value in the unit of the key may be sent for it.

    The one check for mapped states and for the ``set_measurement`` action. The
    declared channel of the key comes first: presence is 0 or 1, other channels take
    any finite number. Only a key without a channel follows its name: a
    ``...soc-factor`` lies between 0 and 1.

    Args:
        key: Measurement key of the server.
        value: Value in the unit the server expects for the key.
        units: What the server expects for its keys.
    """
    if not math.isfinite(value):
        return False
    channel = units.channels.get(key)
    if channel is not None:
        return channel.get("quantity") != "presence" or value in (0.0, 1.0)
    if key.lower().replace("_", "-").endswith("soc-factor"):
        return 0.0 <= value <= 1.0
    return True


def _convert(key: str, state: State | None, units: MeasurementUnits) -> float | None:
    """Convert a state into the unit of a key, without ``valid_value``.

    Args:
        key: Measurement key of the server.
        state: State of the mapped entity.
        units: What the server expects for its keys.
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
        return value / 100.0 if unit == PERCENTAGE else value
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
        if unit not in (None, "1"):
            return None
        raw = state.state.lower()
        if raw in _TRUE_STATES:
            return 1.0
        if raw in _FALSE_STATES:
            return 0.0
        return _number(state)
    return None


def _scaled(state: State, unit: str | None, base: Mapping[str, float], target: str) -> float | None:
    """Return the state in a target unit.

    Args:
        state: State of an entity.
        unit: Unit of the state; None means the target unit.
        base: Factor to the base unit (W, Wh) by unit.
        target: Unit to convert to, a key of ``base``.

    Returns:
        The converted value, None for a unit that is not in ``base`` or a value that
        is no longer finite after scaling.
    """
    value = _number(state)
    if value is None or unit is None:
        return value
    if unit not in base or target not in base:
        return None
    scaled = value * base[unit] / base[target]
    return scaled if math.isfinite(scaled) else None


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

    A key of interval energy is different: each reading is the energy of one
    interval and is sent once, at the time the entity reported it. A reading starts
    with a change of the state (also one to the same value with ``force_update``);
    a change of the attributes alone is no new reading. Readings wait in a queue
    until the server took them, so a failed upload is tried again with the next
    send (at the latest with the heartbeat), still with its own time.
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
        #: Interval energy readings not yet taken by the server: values by time by key.
        self._readings: dict[str, dict[datetime, float]] = {}
        self._unusable_warned: set[str] = set()
        self._cancel_debounce: CALLBACK_TYPE | None = None
        self._unsubscribers: list[CALLBACK_TYPE] = []
        self.dropped: int = 0
        self.sender_conflicts: int = 0
        self.on_delivery: CALLBACK_TYPE = lambda: None
        self._failing = False
        self.last_sent: datetime | None = None
        self.last_values: dict[str, float] = {}

    @property
    def delivery(self) -> dict[str, Any]:
        """Return upload status without entity names or readings."""
        return {
            "pending": len(self._pending) + sum(map(len, self._readings.values())),
            "dropped": self.dropped,
            "sender_conflicts": self.sender_conflicts,
            "failing": self._failing,
            "unusable": len(self._unusable_warned),
            "last_sent": self.last_sent.isoformat() if self.last_sent else None,
        }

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
        keys = {key for key, mapped in self.mapping.items() if mapped == entity_id}
        units = self._units()
        new, old = event.data["new_state"], event.data["old_state"]
        for key in keys:
            if not units.is_interval_energy(key):
                self._pending.add(key)
            elif new is not None and (
                old is None or new.state != old.state or new.last_changed != old.last_changed
            ):
                self._queue_reading(key, new, units)
        self._schedule()

    def _queue_reading(self, key: str, state: State, units: MeasurementUnits) -> None:
        """Queue one interval energy reading at the time the entity reported it.

        Args:
            key: Measurement key.
            state: The new state.
            units: What the server expects for its keys.
        """
        if self._is_own_entity(state.entity_id):
            return
        value = self._value(key, state, units)
        if value is None:
            return
        readings = self._readings.setdefault(key, {})
        readings[state.last_changed] = value
        while len(readings) > MAX_QUEUED_READINGS:
            del readings[min(readings)]
            self.dropped += 1
        self.on_delivery()

    @callback
    def _async_heartbeat(self, _now: datetime) -> None:
        """Queue all keys again."""
        self._queue_all()

    @callback
    def _queue_all(self) -> None:
        """Queue all keys except interval energy, whose readings are queued on change."""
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
        """Send the queued keys and readings."""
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

    def _value(self, key: str, state: State | None, units: MeasurementUnits) -> float | None:
        """Convert a state; warn once while a key has a state that cannot be sent.

        Args:
            key: Measurement key.
            state: State of the mapped entity.
            units: What the server expects for its keys.
        """
        value = convert_state(key, state, units)
        usable = value is not None or state is None or state.state in _NO_VALUE_STATES
        if usable:
            self._unusable_warned.discard(key)
        elif key not in self._unusable_warned:
            self._unusable_warned.add(key)
            _LOGGER.warning(
                "The state %s of %s cannot be sent as measurement %s; it is left out",
                state.state if state else None,
                state.entity_id if state else None,
                key,
            )
        return value

    async def async_send(
        self, keys: set[str] | None = None, *, raise_errors: bool = False
    ) -> dict[str, float]:
        """Send the current values of the given keys and the queued readings now.

        A key of interval energy is never sent from its current state here: only its
        queued readings are sent, each once.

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
            if entity_id is None or units.is_interval_energy(key):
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
            value = self._value(key, self.hass.states.get(entity_id), units)
            if value is not None:
                values[key] = value
        now = dt_util.utcnow()
        batches: dict[datetime, dict[str, float]] = {now: values} if values else {}
        for key, readings in self._readings.items():
            for moment, value in readings.items():
                batches.setdefault(moment, {})[key] = value
        sent: dict[str, float] = {}
        if keys is None:
            self._pending.difference_update(values)
        for moment in sorted(batches):
            batch = batches[moment]
            try:
                await self.client.put_measurements(moment, batch)
            except WattwerkError as err:
                if not self._failing:
                    _LOGGER.warning("Sending measurements to the server failed: %s", err)
                self._failing = True
                self._pending.update(values)
                self.on_delivery()
                if raise_errors:
                    raise
                return sent
            for key in batch:
                if key in self._readings:
                    self._readings[key].pop(moment, None)
            sent.update(batch)
            self.last_sent = now
            self.last_values.update(batch)
        if sent and self._failing:
            _LOGGER.info("Sending measurements to the server works again")
            self._failing = False
        self.on_delivery()
        return sent
