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
    points = data.forecast(FORECAST_KEYS[FORECAST_PV])
    hours: list[datetime] = sorted(
        {point.start.replace(minute=0, second=0, microsecond=0) for point in points}
    )
    return {
        "wh_hours": {
            hour.isoformat(): round(energy_between(points, hour, hour + timedelta(hours=1)), 1)
            for hour in hours
        }
    }
