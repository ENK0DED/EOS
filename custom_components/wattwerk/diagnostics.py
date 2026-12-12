"""Diagnostics of the Wattwerk integration.

The diagnostics are built from an allowlist: status, times, counts and settings that
do not identify a person or a place. Free-form settings, device ids and names, file
paths, entity mappings and measured values are left out.
"""

from __future__ import annotations

from collections import Counter
from typing import Any

from homeassistant.core import HomeAssistant

from .const import (
    CONF_INSTANT_UPDATES,
    CONF_MEASUREMENTS,
    CONF_SCAN_INTERVAL,
    CONF_VERIFY_SSL,
    CONF_WEBHOOK_ID,
    DEVICE_COLLECTIONS,
    FORECAST_PROVIDER_SECTIONS,
)
from .coordinator import ConfigData, WattwerkConfigEntry
from .models import PlanData

#: Settings of the server copied into the diagnostics, by ``/``-separated path.
ALLOWED_SETTINGS = (
    "ems/mode",
    "ems/interval",
    "optimization/horizon_hours",
    "prediction/hours",
    "general/config_save_mode",
    "general/version",
    "logging/file_level",
    *(f"{section}/provider" for section in FORECAST_PROVIDER_SECTIONS.values()),
)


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
    return {
        "entry": {
            "verify_ssl": entry.data.get(CONF_VERIFY_SSL, True),
            "scan_interval": entry.options.get(CONF_SCAN_INTERVAL),
            "instant_updates": entry.options.get(CONF_INSTANT_UPDATES, False),
            "has_webhook": bool(entry.options.get(CONF_WEBHOOK_ID)),
            "mapped_measurements": len(entry.options.get(CONF_MEASUREMENTS) or {}),
        },
        "plan_coordinator": {
            "last_update_success": runtime.plan.last_update_success,
            "fetched_at": plan.fetched_at.isoformat() if plan and plan.fetched_at else None,
            "provider_problems": dict(plan.provider_problems) if plan else None,
        },
        "config_coordinator": {"last_update_success": runtime.config.last_update_success},
        "server": _server(plan),
        "plan": _plan(plan),
        "config": _config(config),
        "measurements": (
            {
                "mapped": len(pusher.mapping),
                "last_sent": pusher.last_sent.isoformat() if pusher.last_sent else None,
                "values_sent": len(pusher.last_values),
            }
            if pusher
            else None
        ),
    }


def _server(plan: PlanData | None) -> dict[str, Any] | None:
    """Return status and version of the server.

    Args:
        plan: Data of the plan coordinator.
    """
    if plan is None:
        return None
    health = plan.health
    return {
        "status": health.get("status"),
        "version": health.get("version"),
        "started_at": health.get("started_at"),
        "last_run": plan.last_run.isoformat() if plan.last_run else None,
    }


def _plan(plan: PlanData | None) -> dict[str, Any] | None:
    """Return times and counts of plan, solution and optimizer details.

    Args:
        plan: Data of the plan coordinator.
    """
    if plan is None:
        return None
    document = plan.plan or {}
    instructions = document.get("instructions") or []
    solution = plan.solution or {}
    return {
        "generated_at": document.get("generated_at"),
        "valid_from": document.get("valid_from"),
        "valid_until": document.get("valid_until"),
        "instructions": len(instructions),
        "instruction_types": dict(
            Counter(str(item.get("type")) for item in instructions if isinstance(item, dict))
        ),
        "solution_valid_from": solution.get("valid_from"),
        "solution_valid_until": solution.get("valid_until"),
        "optimizer_warnings": len(plan.warnings()),
        "thermal_plans": len(plan.thermal_plans),
        "forecast_rows": len((plan.forecasts or {}).get("data") or {}),
    }


def _config(config: ConfigData | None) -> dict[str, Any] | None:
    """Return the allowed settings, device counts and backup count.

    Args:
        config: Data of the configuration coordinator.
    """
    if config is None:
        return None
    channels = config.value("measurement/channels")
    return {
        "settings": {path: config.value(path) for path in ALLOWED_SETTINGS},
        "devices": {kind: len(config.devices(kind)) for kind in DEVICE_COLLECTIONS},
        "measurement_channels": len(channels) if isinstance(channels, dict) else 0,
        "backups": len(config.backups),
    }
