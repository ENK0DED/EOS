"""PV forecast for the energy dashboard of Home Assistant."""

from __future__ import annotations

from datetime import datetime, timedelta

from homeassistant.core import HomeAssistant

from .const import DOMAIN, FORECAST_KEYS, FORECAST_PV
from .models import energy_between


async def async_get_solar_forecast(
    hass: HomeAssistant, config_entry_id: str
) -> dict[str, dict[str, float | int]] | None:
    """Return the PV forecast of a server as energy per hour [Wh].

    Args:
        hass: Home Assistant.
        config_entry_id: Id of the config entry.

    Returns:
        ``{"wh_hours": {iso start of the hour: Wh}}``, or None if the entry is not loaded.
    """
    entry = hass.config_entries.async_get_entry(config_entry_id)
    if entry is None or entry.domain != DOMAIN or not hasattr(entry, "runtime_data"):
        return None
    data = entry.runtime_data.plan.data
    if data is None:
        return None
    key = FORECAST_KEYS[FORECAST_PV]
    points = data.forecast(key)
    span = data.delivered.get(key)
    if span is None:
        return {"wh_hours": {}}
    hours: list[datetime] = sorted(
        {point.start.replace(minute=0, second=0, microsecond=0) for point in points}
    )
    wh_hours: dict[str, float | int] = {}
    for hour in hours:
        energy = energy_between(points, hour, hour + timedelta(hours=1), span)
        if energy is not None:  # an hour the provider did not deliver is left out
            wh_hours[hour.isoformat()] = round(energy, 1)
    return {"wh_hours": wh_hours}
