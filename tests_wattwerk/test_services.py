"""Tests of the actions of the integration."""

from __future__ import annotations

from datetime import timedelta
import json
from typing import Any

import pytest
from pytest_homeassistant_custom_component.common import MockConfigEntry, async_fire_time_changed
from pytest_homeassistant_custom_component.test_util.aiohttp import AiohttpClientMocker

from custom_components.wattwerk.const import DOMAIN
from homeassistant.core import Context, HomeAssistant
from homeassistant.exceptions import HomeAssistantError, ServiceValidationError, Unauthorized
from homeassistant.setup import async_setup_component
from homeassistant.util import dt as dt_util

from .conftest import BASE_URL, answer, body, config_with, mock_server, requests

try:
    from probatio import Invalid as SchemaError
except ImportError:  # pragma: no cover - older Home Assistant
    from voluptuous import Invalid as SchemaError


async def _action(
    hass: HomeAssistant, service: str, entry: MockConfigEntry, response: bool = True, **data: Any
) -> Any:
    """Call an action of the integration."""
    return await hass.services.async_call(
        DOMAIN,
        service,
        {"config_entry_id": entry.entry_id, **data},
        blocking=True,
        return_response=response,
    )


def _sent(aioclient_mock: AiohttpClientMocker, method: str, path: str) -> list[Any]:
    """Return the JSON bodies sent to a path."""
    return [json.loads(call[2]) for call in requests(aioclient_mock, method, path)]


async def test_actions_registered(hass: HomeAssistant, loaded: MockConfigEntry) -> None:
    """All actions are registered."""
    assert set(hass.services.async_services_for_domain(DOMAIN)) == {
        "run_optimization",
        "get_plan",
        "get_solution",
        "get_forecast",
        "update_forecasts",
        "set_measurement",
        "get_config_value",
        "set_config_value",
        "save_config",
        "reset_config",
        "list_config_backups",
        "revert_config",
        "report_absence",
        "end_absence",
    }


async def test_unknown_entry(hass: HomeAssistant, loaded: MockConfigEntry) -> None:
    """An unknown entry id is a validation error."""
    with pytest.raises(ServiceValidationError) as error:
        await hass.services.async_call(
            DOMAIN, "get_plan", {"config_entry_id": "nope"}, blocking=True, return_response=True
        )
    assert error.value.translation_key == "unknown_entry"


async def test_entry_not_loaded(hass: HomeAssistant, loaded: MockConfigEntry) -> None:
    """An unloaded entry is a validation error."""
    await hass.config_entries.async_unload(loaded.entry_id)
    with pytest.raises(ServiceValidationError) as error:
        await _action(hass, "get_plan", loaded)
    assert error.value.translation_key == "entry_not_loaded"


async def test_run_optimization(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A run sends the states of charge and answers with the plan and a summary."""
    answer(aioclient_mock, "post", "/v1/energy-management/run", "run")
    result = await _action(
        hass, "run_optimization", loaded, soc={"battery1": 40}, changed_devices="battery1"
    )
    assert _sent(aioclient_mock, "post", "/v1/energy-management/run") == [
        {"soc": {"battery1": 40.0}, "changed_devices": ["battery1"]}
    ]
    assert result["plan"]["id"] == body("run")["id"]
    assert result["devices"]["battery1"]["mode"] == "SELF_CONSUMPTION"
    assert "next_change" in result["devices"]["battery1"]


async def test_run_optimization_invalid_soc(hass: HomeAssistant, loaded: MockConfigEntry) -> None:
    """A state of charge above 100 % is refused before any request."""
    with pytest.raises(SchemaError):
        await _action(hass, "run_optimization", loaded, soc={"battery1": 140})


async def test_run_optimization_refused(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A refused run gives the reason of the server."""
    answer(aioclient_mock, "post", "/v1/energy-management/run", "run_unknown_device")
    with pytest.raises(HomeAssistantError) as error:
        await _action(hass, "run_optimization", loaded, changed_devices=["nope"])
    assert error.value.translation_key == "server_refused"


async def test_get_plan(hass: HomeAssistant, loaded: MockConfigEntry) -> None:
    """The plan is answered with a summary per device."""
    result = await _action(hass, "get_plan", loaded)
    assert result["plan"]["id"] == body("plan")["id"]
    assert set(result["devices"]) == {"battery1", "ev1", "dishwasher"}
    assert result["devices"]["ev1"]["next_mode"] == "GRID_SUPPORT_IMPORT"


async def test_get_plan_summary_outside_window(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """The summary of a plan that is not yet in force has no modes, like the entities."""
    plan = body("plan")
    plan["valid_from"] = "2026-12-12T21:30:00Z"
    aioclient_mock.clear_requests()
    aioclient_mock.get(f"{BASE_URL}/v1/energy-management/plan", json=plan)
    result = await _action(hass, "get_plan", loaded)
    assert result["devices"]["battery1"] == {
        "mode": None,
        "factor": None,
        "next_mode": None,
        "next_factor": None,
        "next_change": None,
    }


async def test_get_plan_unreachable(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A server that does not answer gives a connection error."""
    aioclient_mock.clear_requests()
    aioclient_mock.get(f"{BASE_URL}/v1/energy-management/plan", exc=TimeoutError())
    with pytest.raises(HomeAssistantError) as error:
        await _action(hass, "get_plan", loaded)
    assert error.value.translation_key == "cannot_connect"


async def test_get_solution(hass: HomeAssistant, loaded: MockConfigEntry) -> None:
    """The solution is answered with its totals."""
    result = await _action(hass, "get_solution", loaded)
    assert result["totals"]["savings"] == pytest.approx(11.4362, abs=1e-3)
    assert result["totals"]["revenue"] == pytest.approx(1.325, abs=1e-4)
    assert result["solution"]["id"] == body("solution")["id"]


async def test_get_forecast(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A forecast is answered as a sorted list; kind names the key."""
    aioclient_mock.clear_requests()
    answer(aioclient_mock, "get", "/v1/prediction/series", "prediction_series_pv")
    result = await _action(
        hass,
        "get_forecast",
        loaded,
        kind="pv",
        start="2026-12-12T20:00:00",
        end="2026-12-14T20:00:00",
        interval="1 hour",
    )
    assert result["key"] == "pvforecast_ac_power"
    assert result["forecast"][0] == {"start": "2026-12-12T19:00:00Z", "value": 0.0}
    query = requests(aioclient_mock, "get", "/v1/prediction/series")[0][1].query
    assert query["key"] == "pvforecast_ac_power"
    assert query["interval"] == "1 hour"
    assert query["processing"] == "resampled"
    # A naive time is local time (Europe/Berlin).
    assert query["start_datetime"] == "2026-12-12T20:00:00+01:00"


async def test_get_forecast_unknown_key(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """An unknown key gives the reason of the server."""
    aioclient_mock.clear_requests()
    answer(aioclient_mock, "get", "/v1/prediction/series", "prediction_series_unknown")
    with pytest.raises(HomeAssistantError) as error:
        await _action(hass, "get_forecast", loaded, key="nope")
    assert error.value.translation_key == "server_refused"


async def test_get_forecast_kind_and_key_exclusive(
    hass: HomeAssistant, loaded: MockConfigEntry
) -> None:
    """Kind and key cannot both be given."""
    with pytest.raises(SchemaError):
        await _action(hass, "get_forecast", loaded, kind="pv", key="pvforecast_ac_power")


async def test_update_forecasts(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Forecasts are updated, by default without force."""
    answer(aioclient_mock, "post", "/v1/prediction/update", "prediction_update")
    await _action(hass, "update_forecasts", loaded, response=False)
    calls = requests(aioclient_mock, "post", "/v1/prediction/update")
    assert calls[0][1].query["force_update"] == "false"

    # A failing provider: the server says so and has updated the others, so they are read.
    aioclient_mock.clear_requests()
    mock_server(aioclient_mock)
    answer(aioclient_mock, "post", "/v1/prediction/update", "prediction_update_failing")
    with pytest.raises(HomeAssistantError, match="At least one enabled") as error:
        await _action(hass, "update_forecasts", loaded, response=False)
    assert error.value.translation_key == "server_failed"
    # Home Assistant joins refreshes that follow each other within 10 seconds.
    async_fire_time_changed(hass, dt_util.utcnow() + timedelta(seconds=11))
    await hass.async_block_till_done()
    assert requests(aioclient_mock, "get", "/v1/prediction/dataframe")


async def test_set_measurement(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A measurement is sent as one row of a data frame."""
    answer(aioclient_mock, "put", "/v1/measurement/dataframe", "measurement_put")
    result = await _action(
        hass,
        "set_measurement",
        loaded,
        key="battery1-soc-factor",
        value=0.56,
        time="2026-12-12T20:15:00+01:00",
    )
    assert result == {
        "key": "battery1-soc-factor",
        "value": 0.56,
        "time": "2026-12-12T20:15:00+01:00",
    }
    sent = _sent(aioclient_mock, "put", "/v1/measurement/dataframe")
    assert sent == [
        {
            "data": {"2026-12-12T19:15:00+00:00": {"battery1-soc-factor": 0.56}},
            "dtypes": {},
            "tz": "UTC",
            "datetime_columns": [],
        }
    ]


async def test_set_measurement_unknown_key(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A key the server does not know is a validation error."""
    with pytest.raises(ServiceValidationError) as error:
        await _action(hass, "set_measurement", loaded, key="nope", value=1)
    assert error.value.translation_key == "unknown_measurement_key"
    assert requests(aioclient_mock, "put", "/v1/measurement/dataframe") == []


async def test_get_config_value(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A configuration value is read by path."""
    path = "devices/batteries/battery1/min_soc_percentage"
    answer(aioclient_mock, "get", f"/v1/config/{path}", "config_value_min_soc")
    result = await _action(hass, "get_config_value", loaded, path=f"/{path}/")
    assert result == {"path": f"/{path}/", "value": 10}


async def test_get_config_value_unknown(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """An unknown path gives the reason of the server; an empty one is invalid."""
    answer(aioclient_mock, "get", "/v1/config/devices/batteries/nope", "config_value_unknown")
    with pytest.raises(HomeAssistantError) as error:
        await _action(hass, "get_config_value", loaded, path="devices/batteries/nope")
    assert error.value.translation_key == "server_refused"
    with pytest.raises(ServiceValidationError) as error:
        await _action(hass, "get_config_value", loaded, path="/")
    assert error.value.translation_key == "empty_path"


async def test_set_config_value(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A value is written; the entities follow the new configuration."""
    path = "devices/batteries/battery1/min_soc_percentage"
    answer(aioclient_mock, "put", f"/v1/config/{path}", "config_put_min_soc")
    result = await _action(hass, "set_config_value", loaded, path=path, value=20)
    assert result == {"path": path, "value": 20}
    assert _sent(aioclient_mock, "put", f"/v1/config/{path}") == [20]
    await hass.async_block_till_done()
    assert hass.states.get("number.house_battery_minimum_state_of_charge").state == "20.0"


async def test_set_config_value_null_and_invalid(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """None is sent as null; a refused value and an empty path give errors."""
    path = "ems/notify_url"
    aioclient_mock.put(f"{BASE_URL}/v1/config/{path}", json=config_with({path: None}))
    result = await _action(hass, "set_config_value", loaded, path=path, value=None)
    assert result == {"path": path, "value": None}
    assert requests(aioclient_mock, "put", f"/v1/config/{path}")[0][2] == "null"

    answer(
        aioclient_mock,
        "put",
        "/v1/config/devices/batteries/battery1/max_soc_percentage",
        "config_put_invalid",
    )
    with pytest.raises(HomeAssistantError):
        await _action(
            hass,
            "set_config_value",
            loaded,
            path="devices/batteries/battery1/max_soc_percentage",
            value=150,
        )
    with pytest.raises(ServiceValidationError):
        await _action(hass, "set_config_value", loaded, path=" / ", value=1)


async def test_save_reset_and_backups(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Save, reset and the list of backups."""
    answer(aioclient_mock, "put", "/v1/config/file", "config_save")
    answer(aioclient_mock, "post", "/v1/config/reset", "config_reset")
    await _action(hass, "save_config", loaded, response=False)
    await _action(hass, "reset_config", loaded, response=False)
    assert len(requests(aioclient_mock, "put", "/v1/config/file")) == 1
    assert len(requests(aioclient_mock, "post", "/v1/config/reset")) == 1
    result = await _action(hass, "list_config_backups", loaded)
    assert list(result["backups"]) == ["20261212184915"]


async def test_save_unreachable(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Saving on a server that does not answer gives a connection error."""
    aioclient_mock.put(f"{BASE_URL}/v1/config/file", exc=TimeoutError())
    with pytest.raises(HomeAssistantError) as error:
        await _action(hass, "save_config", loaded, response=False)
    assert error.value.translation_key == "cannot_connect"


async def test_revert_config(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Without an id the newest backup is restored."""
    answer(aioclient_mock, "put", "/v1/config/revert", "config_revert")
    result = await _action(hass, "revert_config", loaded)
    assert result == {"backup_id": "20261212184915"}
    calls = requests(aioclient_mock, "put", "/v1/config/revert")
    assert calls[0][1].query["backup_id"] == "20261212184915"


async def test_revert_config_unknown_backup(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """An unknown backup is refused without asking the server to revert."""
    with pytest.raises(HomeAssistantError) as error:
        await _action(hass, "revert_config", loaded, backup_id="nope")
    assert error.value.translation_key == "unknown_backup"
    assert requests(aioclient_mock, "put", "/v1/config/revert") == []


async def test_revert_config_without_backups(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Without any backup there is nothing to restore."""
    aioclient_mock.clear_requests()
    aioclient_mock.get(f"{BASE_URL}/v1/config/backup", json={})
    with pytest.raises(HomeAssistantError) as error:
        await _action(hass, "revert_config", loaded)
    assert error.value.translation_key == "no_backup"


async def test_absences(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """An absence is reported and ended."""
    answer(aioclient_mock, "post", "/v1/thermal/absences/back", "absence_end")
    answer(aioclient_mock, "post", "/v1/thermal/absences", "absence_post")
    result = await _action(
        hass,
        "report_absence",
        loaded,
        label="Holiday",
        start="2026-12-20T08:00:00",
        end="2026-12-27T18:00:00+01:00",
        zone_ids="living",
    )
    assert result["absence"]["label"] == "Holiday"
    assert _sent(aioclient_mock, "post", "/v1/thermal/absences") == [
        {
            "start": "2026-12-20T08:00:00+01:00",
            "end": "2026-12-27T18:00:00+01:00",
            "label": "Holiday",
            "zone_ids": ["living"],
        }
    ]
    result = await _action(hass, "end_absence", loaded)
    assert [absence["label"] for absence in result["ended"]] == ["Holiday"]


async def test_absence_unreachable(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Absences on a server that does not answer give a connection error."""
    aioclient_mock.post(f"{BASE_URL}/v1/thermal/absences/back", exc=TimeoutError())
    aioclient_mock.post(f"{BASE_URL}/v1/thermal/absences", exc=TimeoutError())
    with pytest.raises(HomeAssistantError):
        await _action(hass, "end_absence", loaded)
    with pytest.raises(HomeAssistantError):
        await _action(hass, "report_absence", loaded)


async def test_actions_in_scripts(hass: HomeAssistant, loaded: MockConfigEntry) -> None:
    """The response of an action can be used in a script."""
    assert await async_setup_component(
        hass,
        "script",
        {
            "script": {
                "plan": {
                    "sequence": [
                        {
                            "action": "wattwerk.get_plan",
                            "data": {"config_entry_id": loaded.entry_id},
                            "response_variable": "result",
                        },
                        {"stop": "done", "response_variable": "result"},
                    ]
                }
            }
        },
    )
    result = await hass.services.async_call("script", "plan", blocking=True, return_response=True)
    assert result["plan"]["id"] == body("plan")["id"]


ADMIN_ACTIONS = {
    "set_config_value": {"path": "ems/mode", "value": "PREDICTION"},
    "save_config": {},
    "reset_config": {},
    "revert_config": {},
    "set_measurement": {"key": "battery1-soc-factor", "value": 0.5},
}


@pytest.mark.parametrize("service", sorted(ADMIN_ACTIONS))
async def test_admin_actions_refuse_users_without_admin(
    hass: HomeAssistant,
    loaded: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    hass_read_only_user: Any,
    service: str,
) -> None:
    """Changing or discarding settings and measurements needs an administrator."""
    before = len(aioclient_mock.mock_calls)
    with pytest.raises(Unauthorized):
        await hass.services.async_call(
            DOMAIN,
            service,
            {"config_entry_id": loaded.entry_id, **ADMIN_ACTIONS[service]},
            blocking=True,
            context=Context(user_id=hass_read_only_user.id),
        )
    assert len(aioclient_mock.mock_calls) == before


async def test_admin_actions_allow_administrators(
    hass: HomeAssistant,
    loaded: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    hass_admin_user: Any,
) -> None:
    """An administrator may discard unsaved changes."""
    answer(aioclient_mock, "post", "/v1/config/reset", "config_reset")
    await hass.services.async_call(
        DOMAIN,
        "reset_config",
        {"config_entry_id": loaded.entry_id},
        blocking=True,
        context=Context(user_id=hass_admin_user.id),
    )
    assert len(requests(aioclient_mock, "post", "/v1/config/reset")) == 1


async def test_script_runs_with_the_rights_of_its_user(
    hass: HomeAssistant,
    loaded: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    hass_read_only_user: Any,
) -> None:
    """A script that resets the configuration is refused for a user who is no admin."""
    answer(aioclient_mock, "post", "/v1/config/reset", "config_reset")
    sequence = [{"action": "wattwerk.reset_config", "data": {"config_entry_id": loaded.entry_id}}]
    assert await async_setup_component(
        hass, "script", {"script": {"reset_eos": {"sequence": sequence}}}
    )
    with pytest.raises(Unauthorized):
        await hass.services.async_call(
            "script",
            "reset_eos",
            blocking=True,
            context=Context(user_id=hass_read_only_user.id),
        )
    assert requests(aioclient_mock, "post", "/v1/config/reset") == []
    await hass.services.async_call("script", "reset_eos", blocking=True)
    assert len(requests(aioclient_mock, "post", "/v1/config/reset")) == 1


async def test_reading_actions_allow_other_users(
    hass: HomeAssistant, loaded: MockConfigEntry, hass_read_only_user: Any
) -> None:
    """Reading the plan needs no administrator."""
    result = await hass.services.async_call(
        DOMAIN,
        "get_plan",
        {"config_entry_id": loaded.entry_id},
        blocking=True,
        return_response=True,
        context=Context(user_id=hass_read_only_user.id),
    )
    assert result["plan"]["id"] == body("plan")["id"]


async def test_set_measurement_refuses_bad_values(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Values that are not finite, or a state of charge outside 0 to 1, are not sent."""
    with pytest.raises(SchemaError):
        await _action(
            hass, "set_measurement", loaded, key="battery1-soc-factor", value=float("nan")
        )
    with pytest.raises(ServiceValidationError) as error:
        await _action(hass, "set_measurement", loaded, key="battery1-soc-factor", value=55)
    assert error.value.translation_key == "invalid_measurement_value"
    assert requests(aioclient_mock, "put", "/v1/measurement/dataframe") == []


async def test_set_config_value_refuses_non_finite(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A setting with NaN or infinity is not written."""
    with pytest.raises(ServiceValidationError) as error:
        await _action(
            hass,
            "set_config_value",
            loaded,
            path="devices/grid_connection",
            value={"import_limit_w": float("inf")},
        )
    assert error.value.translation_key == "not_finite"
    assert requests(aioclient_mock, "put", "/v1/config/devices/grid_connection") == []


@pytest.mark.parametrize(
    "path",
    [
        "file",
        "reset",
        "revert",
        "backup",
        "/file/",
        "devices/../file",
        "devices/./batteries",
        "devices/batteries/battery1/no_such_setting",
        "nope",
        "devices/electric_vehicles/ev1/charge_rates/²",
        "devices/electric_vehicles/ev1/charge_rates/٣",
        "devices/electric_vehicles/ev1/charge_rates/-1",
        "devices/electric_vehicles/ev1/charge_rates/4",
        pytest.param(
            "devices/electric_vehicles/ev1/charge_rates/" + "9" * 5000, id="index-5000-digits"
        ),
    ],
)
async def test_set_config_value_refuses_other_paths(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker, path: str
) -> None:
    """Only existing settings can be written; endpoints and dot segments are refused."""
    before = len(aioclient_mock.mock_calls)
    with pytest.raises(ServiceValidationError) as error:
        await _action(hass, "set_config_value", loaded, path=path, value=False)
    assert error.value.translation_key == "invalid_path"
    assert len(aioclient_mock.mock_calls) == before


@pytest.mark.parametrize("path", ["file", "reset", "revert", "backup"])
async def test_set_config_value_refuses_endpoints_even_as_settings(
    hass: HomeAssistant, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker, path: str
) -> None:
    """An endpoint of its own is refused even when the configuration has such a key."""
    reserved = {name: {"x": 1} for name in ("file", "reset", "revert", "backup")}
    mock_server(aioclient_mock, bodies={"config": config_with(reserved)})
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()
    before = len(aioclient_mock.mock_calls)
    with pytest.raises(ServiceValidationError) as error:
        await _action(hass, "set_config_value", entry, path=f"{path}/x", value=2)
    assert error.value.translation_key == "invalid_path"
    assert len(aioclient_mock.mock_calls) == before


async def test_set_config_value_takes_a_list_index(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A plain index inside the list names a setting."""
    path = "devices/electric_vehicles/ev1/charge_rates/3"
    aioclient_mock.put(f"{BASE_URL}/v1/config/{path}", json=body("config"))
    await _action(hass, "set_config_value", loaded, path=path, value=1.0)
    assert len(requests(aioclient_mock, "put", f"/v1/config/{path}")) == 1


async def test_get_config_value_refuses_dot_segments(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A dot segment would reach another endpoint, so it is not sent."""
    before = len(aioclient_mock.mock_calls)
    with pytest.raises(ServiceValidationError) as error:
        await _action(hass, "get_config_value", loaded, path="devices/../backup")
    assert error.value.translation_key == "invalid_path"
    assert len(aioclient_mock.mock_calls) == before


async def test_get_forecast_resampled(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """An interval asks the server to resample; the answer has that spacing."""
    aioclient_mock.clear_requests()
    aioclient_mock.get(
        f"{BASE_URL}/v1/prediction/series?processing=resampled",
        json=body("prediction_series_load_2h"),
    )
    aioclient_mock.get(f"{BASE_URL}/v1/prediction/series", json=body("prediction_series_pv"))
    result = await _action(hass, "get_forecast", loaded, kind="load", interval="2 hours")
    starts = [dt_util.parse_datetime(point["start"]) for point in result["forecast"]]
    assert {later - earlier for earlier, later in zip(starts, starts[1:])} == {timedelta(hours=2)}
    assert [point["value"] for point in result["forecast"][:2]] == [419.6, 496.2]
    query = requests(aioclient_mock, "get", "/v1/prediction/series")[0][1].query
    assert (query["key"], query["interval"]) == ("loadforecast_power_w", "2 hours")
