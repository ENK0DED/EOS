"""Diagnostics of the Wattwerk integration."""

from __future__ import annotations

from typing import Any

from homeassistant.components.diagnostics import async_redact_data
from homeassistant.const import CONF_URL
from homeassistant.core import HomeAssistant

from .const import CONF_WEBHOOK_ID
from .coordinator import WattwerkConfigEntry

#: Keys removed from the diagnostics. The server masks its own secrets as ``***``;
#: location and URLs are personal data on top of that.
TO_REDACT = {
    CONF_URL,
    CONF_WEBHOOK_ID,
    "notify_url",
    "latitude",
    "longitude",
    "base_url",
    "host",
    "eosdash_host",
    "eosdash_public_url",
    "data_folder_path",
    "data_output_path",
    "config_folder_path",
    "config_file_path",
    "file_path",
    "token",
    "access_token",
    "api_key",
    "home_id",
    "site_id",
}


async def async_get_config_entry_diagnostics(
    hass: HomeAssistant, entry: WattwerkConfigEntry
) -> dict[str, Any]:
    """Return the diagnostics of a config entry.

    Args:
        hass: Home Assistant.
        entry: The config entry.
    """
    runtime = entry.runtime_data
    plan = runtime.plan.data
    config = runtime.config.data
    pusher = runtime.pusher
    return async_redact_data(
        {
            "entry": {"data": dict(entry.data), "options": dict(entry.options)},
            "health": dict(plan.health) if plan else None,
            "plan_coordinator": {
                "last_update_success": runtime.plan.last_update_success,
                "fetched_at": plan.fetched_at.isoformat() if plan and plan.fetched_at else None,
                "provider_problems": plan.provider_problems if plan else None,
            },
            "plan": plan.plan if plan else None,
            "solution_summary": (
                {
                    key: value
                    for key, value in (plan.solution or {}).items()
                    if key not in ("prediction", "solution")
                }
                if plan
                else None
            ),
            "optimizer_warnings": plan.warnings() if plan else None,
            "config": config.config if config else None,
            "config_backups": sorted(config.backups) if config else None,
            "measurements": (
                {
                    "mapped_keys": sorted(pusher.mapping),
                    "last_sent": pusher.last_sent.isoformat() if pusher.last_sent else None,
                    "last_values": pusher.last_values,
                }
                if pusher
                else None
            ),
        },
        TO_REDACT,
    )
