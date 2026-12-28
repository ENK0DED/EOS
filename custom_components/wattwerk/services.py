"""Actions of the Wattwerk integration."""

from __future__ import annotations

from collections.abc import Callable, Coroutine
from datetime import datetime
from functools import partial
import logging
import math
from typing import TYPE_CHECKING, Any, TypeAlias, cast

import probatio as vol

from homeassistant.config_entries import ConfigEntryState
from homeassistant.core import (
    HomeAssistant,
    ServiceCall,
    ServiceResponse,
    SupportsResponse,
    callback,
)
from homeassistant.exceptions import HomeAssistantError, ServiceValidationError
from homeassistant.helpers import config_validation as cv
from homeassistant.helpers.service import async_register_admin_service
from homeassistant.util import dt as dt_util

from .api import Plan, WattwerkConnectionError, WattwerkError
from .const import DOMAIN, FORECAST_KEYS
from .coordinator import server_error
from .measurements import MeasurementUnits, valid_value
from .models import PlanData, device_schedules, is_settings_path, plan_totals

if TYPE_CHECKING:
    from .coordinator import WattwerkConfigEntry

_LOGGER = logging.getLogger(__name__)

ATTR_CONFIG_ENTRY_ID = "config_entry_id"

SERVICE_RUN_OPTIMIZATION = "run_optimization"
SERVICE_GET_PLAN = "get_plan"
SERVICE_GET_SOLUTION = "get_solution"
SERVICE_GET_FORECAST = "get_forecast"
SERVICE_UPDATE_FORECASTS = "update_forecasts"
SERVICE_SET_MEASUREMENT = "set_measurement"
SERVICE_GET_CONFIG_VALUE = "get_config_value"
SERVICE_SET_CONFIG_VALUE = "set_config_value"
SERVICE_SAVE_CONFIG = "save_config"
SERVICE_RESET_CONFIG = "reset_config"
SERVICE_LIST_CONFIG_BACKUPS = "list_config_backups"
SERVICE_REVERT_CONFIG = "revert_config"
SERVICE_REPORT_ABSENCE = "report_absence"
SERVICE_END_ABSENCE = "end_absence"

_ENTRY = {vol.Required(ATTR_CONFIG_ENTRY_ID): cv.string}


def _finite(value: float) -> float:
    """Validate a finite number.

    Args:
        value: Number.
    """
    if not math.isfinite(value):
        raise vol.Invalid("must be a finite number")
    return value


def _percent(value: Any) -> float:
    """Validate a state of charge in percent.

    Args:
        value: Value to check.
    """
    number = vol.Coerce(float)(value)
    if not 0 <= number <= 100:
        raise vol.Invalid("must be between 0 and 100")
    return number


SCHEMAS: dict[str, vol.Schema] = {
    SERVICE_RUN_OPTIMIZATION: vol.Schema(
        {
            **_ENTRY,
            vol.Optional("soc"): {cv.string: _percent},
            vol.Optional("changed_devices"): vol.All(cv.ensure_list, [cv.string]),
            vol.Optional("use_stale_measurements", default=False): cv.boolean,
        }
    ),
    SERVICE_GET_PLAN: vol.Schema(_ENTRY),
    SERVICE_GET_SOLUTION: vol.Schema(_ENTRY),
    SERVICE_GET_FORECAST: vol.Schema(
        {
            **_ENTRY,
            vol.Exclusive("kind", "forecast"): vol.In(list(FORECAST_KEYS)),
            vol.Exclusive("key", "forecast"): cv.string,
            vol.Optional("start"): cv.datetime,
            vol.Optional("end"): cv.datetime,
            vol.Optional("interval"): cv.string,
        }
    ),
    SERVICE_UPDATE_FORECASTS: vol.Schema(
        {**_ENTRY, vol.Optional("force", default=False): cv.boolean}
    ),
    SERVICE_SET_MEASUREMENT: vol.Schema(
        {
            **_ENTRY,
            vol.Required("key"): cv.string,
            vol.Required("value"): vol.All(vol.Coerce(float), _finite),
            vol.Optional("time"): cv.datetime,
        }
    ),
    SERVICE_GET_CONFIG_VALUE: vol.Schema({**_ENTRY, vol.Required("path"): cv.string}),
    SERVICE_SET_CONFIG_VALUE: vol.Schema(
        {**_ENTRY, vol.Required("path"): cv.string, vol.Required("value"): vol.Any(None, object)}
    ),
    SERVICE_SAVE_CONFIG: vol.Schema(_ENTRY),
    SERVICE_RESET_CONFIG: vol.Schema(_ENTRY),
    SERVICE_LIST_CONFIG_BACKUPS: vol.Schema(_ENTRY),
    SERVICE_REVERT_CONFIG: vol.Schema({**_ENTRY, vol.Optional("backup_id"): cv.string}),
    SERVICE_REPORT_ABSENCE: vol.Schema(
        {
            **_ENTRY,
            vol.Optional("start"): cv.datetime,
            vol.Optional("end"): cv.datetime,
            vol.Optional("label"): cv.string,
            vol.Optional("zone_ids"): vol.All(cv.ensure_list, [cv.string]),
        }
    ),
    SERVICE_END_ABSENCE: vol.Schema(_ENTRY),
}


def _get_entry(hass: HomeAssistant, call: ServiceCall) -> WattwerkConfigEntry:
    """Return the loaded config entry an action names.

    Args:
        hass: Home Assistant.
        call: The action call.

    Raises:
        ServiceValidationError: The entry does not exist or is not loaded.
    """
    entry_id = call.data[ATTR_CONFIG_ENTRY_ID]
    entry = hass.config_entries.async_get_entry(entry_id)
    if entry is None or entry.domain != DOMAIN:
        raise ServiceValidationError(
            translation_domain=DOMAIN,
            translation_key="unknown_entry",
            translation_placeholders={"entry_id": entry_id},
        )
    if entry.state is not ConfigEntryState.LOADED:
        raise ServiceValidationError(
            translation_domain=DOMAIN,
            translation_key="entry_not_loaded",
            translation_placeholders={"title": entry.title},
        )
    return entry


def _json_finite(value: Any) -> bool:
    """Return whether a value holds no infinite or NaN number.

    Args:
        value: Value from the action data.
    """
    if isinstance(value, float):
        return math.isfinite(value)
    if isinstance(value, dict):
        return all(_json_finite(item) for item in value.values())
    if isinstance(value, (list, tuple)):
        return all(_json_finite(item) for item in value)
    return True


def _aware(value: datetime) -> datetime:
    """Return a date-time with time zone; local time of Home Assistant if it has none.

    Args:
        value: Date-time from the action data.
    """
    return value if value.tzinfo else value.replace(tzinfo=dt_util.get_default_time_zone())


def _response(value: Any) -> ServiceResponse:
    """Return JSON data from the server as the response of an action.

    Args:
        value: Data decoded from JSON, so it only holds JSON types.
    """
    return cast(ServiceResponse, value)


def plan_summary(plan: Plan | None, now: datetime) -> dict[str, Any]:
    """Return mode now and next change per device of a plan.

    Outside the validity window of the plan every value is None, as in the entities.

    Args:
        plan: The plan.
        now: Moment to look at.
    """
    data = PlanData(health={}, plan=plan, schedules=device_schedules(plan))
    summary: dict[str, Any] = {}
    for resource_id in data.schedules:
        schedule = data.schedule(resource_id, now)
        current = schedule.current(now) if schedule else None
        upcoming = schedule.next_change(now) if schedule else None
        summary[resource_id] = {
            "mode": current.mode if current else None,
            "factor": current.factor if current else None,
            "next_mode": upcoming.mode if upcoming else None,
            "next_factor": upcoming.factor if upcoming else None,
            "next_change": upcoming.start.isoformat() if upcoming else None,
        }
    return summary


async def async_run_optimization(
    hass: HomeAssistant,
    entry: WattwerkConfigEntry,
    request: dict[str, Any],
    *,
    use_stale_measurements: bool = False,
) -> Plan:
    """Send the mapped measurements, run the optimization and refresh the entities.

    Args:
        hass: Home Assistant.
        entry: The config entry.
        request: Body of the run request.
        use_stale_measurements: Run even if the measurements cannot be sent.

    Returns:
        The new plan.

    Raises:
        HomeAssistantError: The measurements could not be sent (and stale ones are not
            allowed), or the server refused or cannot be reached.
    """
    runtime = entry.runtime_data
    if runtime.pusher is not None:
        try:
            await runtime.pusher.async_send(raise_errors=True)
        except WattwerkError as err:
            if not use_stale_measurements:
                raise HomeAssistantError(
                    translation_domain=DOMAIN,
                    translation_key="measurements_not_sent",
                    translation_placeholders={"error": str(err)},
                ) from err
            _LOGGER.warning("Optimizing with the measurements the server got last: %s", err)
    try:
        plan = await runtime.client.run_optimization(request)
    except WattwerkError as err:
        raise server_error(err) from err
    runtime.plan.request_full_refresh()
    await runtime.plan.async_request_refresh()
    return plan


async def async_update_forecasts(
    hass: HomeAssistant, entry: WattwerkConfigEntry, *, force: bool
) -> None:
    """Update the forecasts on the server and refresh the entities.

    Args:
        hass: Home Assistant.
        entry: The config entry.
        force: Update even if the cached data is still valid.

    Raises:
        HomeAssistantError: The server refused or cannot be reached.
    """
    runtime = entry.runtime_data
    failure: WattwerkConnectionError | None = None
    try:
        await runtime.client.update_predictions(force=force)
    except WattwerkConnectionError as err:
        if err.status is None:
            raise server_error(err) from err
        # A provider failed. The server has updated the others.
        failure = err
    except WattwerkError as err:
        raise server_error(err) from err
    runtime.plan.request_full_refresh()
    await runtime.plan.async_request_refresh()
    if failure is not None:
        raise server_error(failure) from failure


async def _run_optimization(hass: HomeAssistant, call: ServiceCall) -> ServiceResponse:
    entry = _get_entry(hass, call)
    request: dict[str, Any] = {}
    if "soc" in call.data:
        request["soc"] = dict(call.data["soc"])
    if "changed_devices" in call.data:
        request["changed_devices"] = list(call.data["changed_devices"])
    plan = await async_run_optimization(
        hass, entry, request, use_stale_measurements=call.data["use_stale_measurements"]
    )
    return _response({"plan": plan, "devices": plan_summary(plan, dt_util.utcnow())})


async def _get_plan(hass: HomeAssistant, call: ServiceCall) -> ServiceResponse:
    entry = _get_entry(hass, call)
    try:
        plan = await entry.runtime_data.client.get_plan()
    except WattwerkError as err:
        raise server_error(err) from err
    return _response({"plan": plan, "devices": plan_summary(plan, dt_util.utcnow())})


async def _get_solution(hass: HomeAssistant, call: ServiceCall) -> ServiceResponse:
    entry = _get_entry(hass, call)
    try:
        solution = await entry.runtime_data.client.get_solution()
    except WattwerkError as err:
        raise server_error(err) from err
    totals = plan_totals(solution)
    return _response(
        {
            "totals": {
                "costs": totals.costs,
                "revenue": totals.revenue,
                "net_costs": totals.net_costs,
                "grid_only_costs": totals.grid_only_costs,
                "savings": totals.savings,
                "losses_wh": totals.losses_wh,
            },
            "solution": solution,
        }
    )


async def _get_forecast(hass: HomeAssistant, call: ServiceCall) -> ServiceResponse:
    entry = _get_entry(hass, call)
    key = call.data.get("key") or FORECAST_KEYS[call.data.get("kind", "pv")]
    start = _aware(call.data["start"]) if "start" in call.data else None
    end = _aware(call.data["end"]) if "end" in call.data else None
    try:
        series = await entry.runtime_data.client.get_prediction_series(
            key, start=start, end=end, interval=call.data.get("interval")
        )
    except WattwerkError as err:
        raise server_error(err) from err
    forecast = [
        {"start": moment, "value": value}
        for moment, value in sorted((series.get("data") or {}).items())
    ]
    return _response({"key": key, "forecast": forecast})


async def _update_forecasts(hass: HomeAssistant, call: ServiceCall) -> None:
    await async_update_forecasts(hass, _get_entry(hass, call), force=call.data["force"])


async def _set_measurement(hass: HomeAssistant, call: ServiceCall) -> ServiceResponse:
    entry = _get_entry(hass, call)
    client = entry.runtime_data.client
    key: str = call.data["key"]
    try:
        keys = await client.get_measurement_keys()
    except WattwerkError as err:
        raise server_error(err) from err
    if key not in keys:
        raise ServiceValidationError(
            translation_domain=DOMAIN,
            translation_key="unknown_measurement_key",
            translation_placeholders={"key": key},
        )
    value: float = call.data["value"]
    config = entry.runtime_data.config.data
    units = MeasurementUnits.from_settings(config.value("measurement") if config else None)
    if not valid_value(key, value, units):
        raise ServiceValidationError(
            translation_domain=DOMAIN,
            translation_key="invalid_measurement_value",
            translation_placeholders={"key": key, "value": str(value)},
        )
    when = _aware(call.data["time"]) if "time" in call.data else dt_util.utcnow()
    try:
        await client.put_measurements(when, {key: value})
    except WattwerkError as err:
        raise server_error(err) from err
    return {"key": key, "value": call.data["value"], "time": when.isoformat()}


async def _get_config_value(hass: HomeAssistant, call: ServiceCall) -> ServiceResponse:
    entry = _get_entry(hass, call)
    path: str = call.data["path"]
    try:
        async with entry.runtime_data.config.lock:
            value = await entry.runtime_data.client.get_config_value(path)
    except ValueError as err:
        if not path.strip("/ "):
            raise ServiceValidationError(
                translation_domain=DOMAIN, translation_key="empty_path"
            ) from err
        raise ServiceValidationError(
            translation_domain=DOMAIN,
            translation_key="invalid_path",
            translation_placeholders={"path": path},
        ) from err
    except WattwerkError as err:
        raise server_error(err) from err
    return {"path": path, "value": value}


async def _set_config_value(hass: HomeAssistant, call: ServiceCall) -> ServiceResponse:
    entry = _get_entry(hass, call)
    path: str = call.data["path"]
    if not path.strip("/ "):
        raise ServiceValidationError(translation_domain=DOMAIN, translation_key="empty_path")
    config = entry.runtime_data.config.data
    if not is_settings_path(config.config if config else None, path):
        raise ServiceValidationError(
            translation_domain=DOMAIN,
            translation_key="invalid_path",
            translation_placeholders={"path": path},
        )
    if not _json_finite(call.data["value"]):
        raise ServiceValidationError(translation_domain=DOMAIN, translation_key="not_finite")
    await entry.runtime_data.config.async_set_value(path, call.data["value"])
    config = entry.runtime_data.config.data
    return {"path": path, "value": config.value(path.strip("/")) if config else None}


async def _save_config(hass: HomeAssistant, call: ServiceCall) -> None:
    await _get_entry(hass, call).runtime_data.config.async_save()


async def _reset_config(hass: HomeAssistant, call: ServiceCall) -> None:
    await _get_entry(hass, call).runtime_data.config.async_reset()


async def _list_config_backups(hass: HomeAssistant, call: ServiceCall) -> ServiceResponse:
    entry = _get_entry(hass, call)
    try:
        async with entry.runtime_data.config.lock:
            backups = await entry.runtime_data.client.get_config_backups()
    except WattwerkError as err:
        raise server_error(err) from err
    return _response({"backups": backups})


async def _revert_config(hass: HomeAssistant, call: ServiceCall) -> ServiceResponse:
    entry = _get_entry(hass, call)
    backup_id = await entry.runtime_data.config.async_revert(call.data.get("backup_id"))
    return {"backup_id": backup_id}


async def _report_absence(hass: HomeAssistant, call: ServiceCall) -> ServiceResponse:
    entry = _get_entry(hass, call)
    body: dict[str, Any] = {}
    for field in ("start", "end"):
        if field in call.data:
            body[field] = _aware(call.data[field]).isoformat()
    if "label" in call.data:
        body["label"] = call.data["label"]
    if "zone_ids" in call.data:
        body["zone_ids"] = list(call.data["zone_ids"])
    try:
        absence = await entry.runtime_data.client.report_absence(body)
    except WattwerkError as err:
        raise server_error(err) from err
    return {"absence": absence}


async def _end_absence(hass: HomeAssistant, call: ServiceCall) -> ServiceResponse:
    entry = _get_entry(hass, call)
    try:
        result = await entry.runtime_data.client.end_absence()
    except WattwerkError as err:
        raise server_error(err) from err
    return {"ended": result.get("ended", [])}


Handler: TypeAlias = Callable[[HomeAssistant, ServiceCall], Coroutine[Any, Any, ServiceResponse]]

HANDLERS: dict[str, tuple[Handler, SupportsResponse]] = {
    SERVICE_RUN_OPTIMIZATION: (_run_optimization, SupportsResponse.OPTIONAL),
    SERVICE_GET_PLAN: (_get_plan, SupportsResponse.ONLY),
    SERVICE_GET_SOLUTION: (_get_solution, SupportsResponse.ONLY),
    SERVICE_GET_FORECAST: (_get_forecast, SupportsResponse.ONLY),
    SERVICE_UPDATE_FORECASTS: (_update_forecasts, SupportsResponse.NONE),
    SERVICE_SET_MEASUREMENT: (_set_measurement, SupportsResponse.OPTIONAL),
    SERVICE_GET_CONFIG_VALUE: (_get_config_value, SupportsResponse.ONLY),
    SERVICE_SET_CONFIG_VALUE: (_set_config_value, SupportsResponse.OPTIONAL),
    SERVICE_SAVE_CONFIG: (_save_config, SupportsResponse.NONE),
    SERVICE_RESET_CONFIG: (_reset_config, SupportsResponse.NONE),
    SERVICE_LIST_CONFIG_BACKUPS: (_list_config_backups, SupportsResponse.ONLY),
    SERVICE_REVERT_CONFIG: (_revert_config, SupportsResponse.OPTIONAL),
    SERVICE_REPORT_ABSENCE: (_report_absence, SupportsResponse.OPTIONAL),
    SERVICE_END_ABSENCE: (_end_absence, SupportsResponse.OPTIONAL),
}


#: Actions that change or discard settings or measurements of the server. A user who
#: calls them must be an administrator; automations and scripts without a user may.
ADMIN_SERVICES = {
    SERVICE_SET_CONFIG_VALUE,
    SERVICE_SAVE_CONFIG,
    SERVICE_RESET_CONFIG,
    SERVICE_REVERT_CONFIG,
    SERVICE_SET_MEASUREMENT,
}


@callback
def async_setup_services(hass: HomeAssistant) -> None:
    """Register the actions.

    Args:
        hass: Home Assistant.
    """
    for name, (handler, supports_response) in HANDLERS.items():
        if name in ADMIN_SERVICES:
            async_register_admin_service(
                hass,
                DOMAIN,
                name,
                partial(handler, hass),
                schema=SCHEMAS[name],
                supports_response=supports_response,
            )
            continue
        hass.services.async_register(
            DOMAIN,
            name,
            partial(handler, hass),
            schema=SCHEMAS[name],
            supports_response=supports_response,
        )
