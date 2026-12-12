"""Push states of Home Assistant entities to the server as measurements."""

from __future__ import annotations

from collections.abc import Callable, Mapping
from datetime import datetime
import logging
import math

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

_ENERGY_TO_KWH: dict[str, float] = {
    UnitOfEnergy.WATT_HOUR: 0.001,
    UnitOfEnergy.KILO_WATT_HOUR: 1.0,
    UnitOfEnergy.MEGA_WATT_HOUR: 1000.0,
}
_POWER_TO_W: dict[str, float] = {
    UnitOfPower.WATT: 1.0,
    UnitOfPower.KILO_WATT: 1000.0,
    UnitOfPower.MEGA_WATT: 1_000_000.0,
}


def convert_state(key: str, state: State | None, energy_meter_keys: set[str]) -> float | None:
    """Convert an entity state into the value of a measurement key.

    Units follow the key: ``...soc-factor`` is a factor (0 to 1), energy meter keys are
    kWh, keys ending in ``-w`` are W, keys ending in ``degc`` are °C. A state without a
    unit is taken to be in the unit of the key.

    Args:
        key: Measurement key of the server.
        state: State of the mapped entity.
        energy_meter_keys: Keys that are energy meter readings.

    Returns:
        The value, or None when the state has no usable value: unknown, not a finite
        number, a unit that does not fit the key, or a factor outside 0 to 1.
    """
    if state is None or state.state in (STATE_UNKNOWN, STATE_UNAVAILABLE, ""):
        return None
    unit = state.attributes.get("unit_of_measurement") or None
    normalized = key.lower().replace("_", "-")
    if normalized.endswith("soc-factor"):
        value = _number(state)
        if value is None or unit not in (None, PERCENTAGE):
            return None
        if unit == PERCENTAGE:
            value /= 100.0
        return value if 0.0 <= value <= 1.0 else None
    if key in energy_meter_keys:
        return _scaled(state, unit, _ENERGY_TO_KWH)
    if normalized.endswith("-w"):
        return _scaled(state, unit, _POWER_TO_W)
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


def _scaled(state: State, unit: str | None, factors: Mapping[str, float]) -> float | None:
    """Return the state in the target unit of ``factors``.

    Args:
        state: State of an entity.
        unit: Unit of the state; None means the target unit.
        factors: Factor to the target unit by source unit.

    Returns:
        The converted value, None for a unit that is not in ``factors``.
    """
    value = _number(state)
    if value is None or unit is None:
        return value
    factor = factors.get(unit)
    return value * factor if factor is not None else None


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
        energy_meter_keys: Callable[[], set[str]],
        *,
        config_entry_id: str,
    ) -> None:
        """Create the pusher.

        Args:
            hass: Home Assistant.
            client: Client of the server.
            mapping: Entity ids by measurement key.
            energy_meter_keys: Returns the keys that are energy meter readings.
            config_entry_id: Entry whose own entities are never sent.
        """
        self.hass = hass
        self.client = client
        self.config_entry_id = config_entry_id
        self._own_warned: set[str] = set()
        self.mapping = {key: entity for key, entity in mapping.items() if entity}
        self._energy_meter_keys = energy_meter_keys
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
        self._pending.update(self.mapping)
        self._schedule()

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
        self._pending.update(self.mapping)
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

    async def async_send(self, keys: set[str] | None = None) -> dict[str, float]:
        """Send the current values of the given keys now.

        Args:
            keys: Measurement keys; all mapped keys if None.

        Returns:
            The values that were sent, by key.
        """
        energy_meter_keys = self._energy_meter_keys()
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
            value = convert_state(key, self.hass.states.get(entity_id), energy_meter_keys)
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
            return {}
        if self._failing:
            _LOGGER.info("Sending measurements to the server works again")
        self._failing = False
        self.last_sent = now
        self.last_values.update(values)
        return values
