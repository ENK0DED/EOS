"""Tests of the entities of every platform: states, attributes and writes."""

from __future__ import annotations

import asyncio
import json
from datetime import datetime, timedelta
from typing import Any
from unittest.mock import patch

from freezegun.api import FrozenDateTimeFactory
import pytest
from pytest_homeassistant_custom_component.common import MockConfigEntry, async_fire_time_changed
from pytest_homeassistant_custom_component.test_util.aiohttp import AiohttpClientMocker

from custom_components.wattwerk.const import CONF_SCAN_INTERVAL, DOMAIN
from custom_components.wattwerk.energy import async_get_solar_forecast
from custom_components.wattwerk.models import PlanData
from custom_components.wattwerk.sensor import _forecast_attributes
from homeassistant.const import ATTR_ENTITY_ID, STATE_OFF, STATE_ON, STATE_UNKNOWN
from homeassistant.core import HomeAssistant
from homeassistant.exceptions import HomeAssistantError, ServiceValidationError
from homeassistant.helpers import device_registry as dr
from homeassistant.helpers import entity_registry as er
from homeassistant.util import dt as dt_util

from .conftest import BASE_URL, answer, body, config_with, mock_server, requests, thermal_plans

SYSTEM = "wattwerk_eos_test"


def _put_config(
    aioclient_mock: AiohttpClientMocker, path: str, config: dict[str, Any] | None = None
) -> None:
    """Answer a write of a configuration value with the whole configuration."""
    aioclient_mock.put(f"{BASE_URL}/v1/config/{path}", json=config or body("config"))


def _sent(aioclient_mock: AiohttpClientMocker, method: str, path: str) -> list[Any]:
    """Return the JSON bodies sent to a path."""
    return [json.loads(call[2]) for call in requests(aioclient_mock, method, path)]


async def _call(
    hass: HomeAssistant, domain: str, service: str, entity_id: str, **data: Any
) -> None:
    """Call an entity action and wait."""
    await hass.services.async_call(
        domain, service, {ATTR_ENTITY_ID: entity_id, **data}, blocking=True
    )
    await hass.async_block_till_done()


# Sensors


async def test_entity_counts(hass: HomeAssistant, loaded: MockConfigEntry) -> None:
    """Every platform creates its entities for the system and the devices."""
    entities = er.async_entries_for_config_entry(er.async_get(hass), loaded.entry_id)
    counts: dict[str, int] = {}
    for entity in entities:
        counts[entity.domain] = counts.get(entity.domain, 0) + 1
    assert counts == {
        "binary_sensor": 7,
        "button": 6,
        "calendar": 1,
        "datetime": 4,
        "event": 1,
        "number": 18,
        "select": 3,
        "sensor": 29,
        "switch": 2,
        "text": 5,
    }
    assert all(entity.unique_id.startswith(f"{loaded.entry_id}_") for entity in entities)


async def test_system_sensors(hass: HomeAssistant, loaded: MockConfigEntry) -> None:
    """The system sensors show run, plan, costs and server state."""
    states = {
        key: hass.states.get(f"sensor.{SYSTEM}_{key}")
        for key in (
            "last_optimization",
            "time_since_last_optimization",
            "plan_created",
            "plan_valid_until",
            "planned_costs",
            "planned_revenue",
            "planned_net_costs",
            "planned_savings",
            "planned_losses",
            "plan_warnings",
            "server_version",
            "configuration_backups",
        )
    }
    assert states["last_optimization"].state == "2026-12-12T19:10:23+00:00"
    assert float(states["time_since_last_optimization"].state) == pytest.approx(19.6, abs=0.1)
    assert states["plan_valid_until"].state == "2026-12-13T19:00:00+00:00"
    assert float(states["planned_revenue"].state) == pytest.approx(1.325)
    assert float(states["planned_net_costs"].state) == pytest.approx(-1.325)
    assert float(states["planned_savings"].state) == pytest.approx(11.4362)
    assert states["planned_savings"].attributes["unit_of_measurement"] == "EUR"
    assert states["planned_savings"].attributes["grid_only_costs"] == pytest.approx(10.1113)
    assert float(states["planned_losses"].state) == pytest.approx(1.7677)
    assert states["plan_warnings"].state == "0"
    assert states["server_version"].state == "0.4.0rc7.dev2612111285354784"
    assert states["configuration_backups"].attributes["backups"] == ["20261212184915"]


async def test_forecast_sensors(hass: HomeAssistant, loaded: MockConfigEntry) -> None:
    """Forecast sensors show the value now and the series as attribute."""
    load = hass.states.get(f"sensor.{SYSTEM}_consumption_forecast")
    assert load.state == "400.0"
    assert load.attributes["unit_of_measurement"] == "W"
    forecast = load.attributes["forecast"]
    assert len(forecast) >= 24
    assert set(forecast[0]) == {"start", "end", "value"}
    # The recording starts at 20:00 local time: today is not covered from midnight.
    assert load.attributes["energy_today_kwh"] is None
    assert load.attributes["energy_rest_of_today_kwh"] == pytest.approx(
        sum(point["value"] for point in forecast[1:4]) / 1000 + forecast[0]["value"] / 2000,
        abs=1e-3,
    )
    assert load.attributes["energy_tomorrow_kwh"] > 0

    price = hass.states.get(f"sensor.{SYSTEM}_electricity_price")
    assert price.state == "0.36"
    assert price.attributes["unit_of_measurement"] == "EUR/kWh"
    assert price.attributes["minimum"] == pytest.approx(0.22)
    assert price.attributes["maximum"] == pytest.approx(0.36)
    assert hass.states.get(f"sensor.{SYSTEM}_feed_in_tariff").state == "0.078"
    pv = hass.states.get(f"sensor.{SYSTEM}_pv_forecast")
    assert pv.state == "0.0"
    assert pv.attributes["energy_tomorrow_kwh"] > 0


async def test_device_sensors(hass: HomeAssistant, loaded: MockConfigEntry) -> None:
    """Device sensors show the mode now, the next mode and planned values."""
    assert hass.states.get("sensor.house_battery_mode_now").state == "self_consumption"
    assert hass.states.get("sensor.house_battery_next_mode").state == "non_export"
    assert hass.states.get("sensor.house_battery_next_change").state == (
        "2026-12-13T06:00:00+00:00"
    )
    assert hass.states.get("sensor.house_battery_planned_state_of_charge").state == "55.0"
    assert hass.states.get("sensor.ev1_mode_now").state == "idle"
    assert hass.states.get("sensor.ev1_next_mode").state == "grid_support_import"
    assert hass.states.get("sensor.dishwasher_mode_now").state == "off"
    assert hass.states.get("sensor.dishwasher_next_start").state == "2026-12-13T15:00:00+00:00"
    assert hass.states.get("sensor.inverter1_effective_maximum_power").state == "10000.0"
    assert hass.states.get("sensor.heater1_planned_room_temperature").state == STATE_UNKNOWN


async def test_mode_follows_time(
    hass: HomeAssistant,
    loaded: MockConfigEntry,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """At the time of the next change the mode sensor shows the next mode."""
    frozen_time.move_to("2026-12-13T06:30:00+00:00")
    async_fire_time_changed(hass)
    await hass.async_block_till_done()
    assert hass.states.get("sensor.house_battery_mode_now").state == "non_export"


async def test_plan_turns_invalid(
    hass: HomeAssistant,
    loaded: MockConfigEntry,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """A plan past its end is shown as not valid."""
    assert hass.states.get(f"binary_sensor.{SYSTEM}_plan_valid").state == STATE_ON
    frozen_time.move_to("2026-12-13T20:00:00+00:00")
    async_fire_time_changed(hass)
    await hass.async_block_till_done()
    assert hass.states.get(f"binary_sensor.{SYSTEM}_plan_valid").state == STATE_OFF


async def test_binary_sensors(hass: HomeAssistant, loaded: MockConfigEntry) -> None:
    """Providers work, the server is connected, the plan is valid."""
    assert hass.states.get(f"binary_sensor.{SYSTEM}_server_connected").state == STATE_ON
    for kind in ("pv_forecast", "consumption_forecast", "electricity_price", "feed_in_tariff"):
        assert hass.states.get(f"binary_sensor.{SYSTEM}_{kind}_failing").state == STATE_OFF
    plan_valid = hass.states.get(f"binary_sensor.{SYSTEM}_plan_valid")
    assert plan_valid.attributes["plan_id"] == body("plan")["id"]
    assert hass.states.get("binary_sensor.heater1_heating_allowed_now").state == STATE_UNKNOWN


# Numbers


async def test_number_write(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A number writes its setting; the state follows the answer of the server."""
    path = "devices/batteries/battery1/min_soc_percentage"
    answer(aioclient_mock, "put", f"/v1/config/{path}", "config_put_min_soc")
    await _call(
        hass, "number", "set_value", "number.house_battery_minimum_state_of_charge", value=20.4
    )
    assert _sent(aioclient_mock, "put", f"/v1/config/{path}") == [20]
    assert hass.states.get("number.house_battery_minimum_state_of_charge").state == "20.0"


async def test_number_write_float(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Power limits are written as they are."""
    path = "devices/grid_connection/import_limit_w"
    _put_config(aioclient_mock, path, config_with({path: 9000.0}))
    await _call(hass, "number", "set_value", f"number.{SYSTEM}_grid_import_limit", value=9000)
    assert _sent(aioclient_mock, "put", f"/v1/config/{path}") == [9000.0]
    assert hass.states.get(f"number.{SYSTEM}_grid_import_limit").state == "9000.0"


async def test_number_write_refused(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A value the server refuses gives an error with its reason; the state stays."""
    path = "devices/batteries/battery1/max_soc_percentage"
    aioclient_mock.put(f"{BASE_URL}/v1/config/{path}", status=400, json=body("config_put_invalid"))
    with pytest.raises(HomeAssistantError) as error:
        await _call(
            hass, "number", "set_value", "number.house_battery_maximum_state_of_charge", value=100
        )
    assert error.value.translation_key == "server_refused"
    assert "less than or equal to 100" in error.value.translation_placeholders["detail"]
    assert hass.states.get("number.house_battery_maximum_state_of_charge").state == "95.0"


async def test_number_write_unreachable(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A server that does not answer gives a connection error."""
    path = "devices/batteries/battery1/profile_adjustment/nominal_capacity_wh"
    aioclient_mock.put(f"{BASE_URL}/v1/config/{path}", exc=TimeoutError())
    with pytest.raises(HomeAssistantError) as error:
        await _call(hass, "number", "set_value", "number.house_battery_capacity", value=12000)
    assert error.value.translation_key == "cannot_connect"


# Selects, switches, date-times, texts


async def test_select_write(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A select writes the server value in upper case."""
    _put_config(aioclient_mock, "ems/mode", config_with({"ems/mode": "PREDICTION"}))
    await _call(
        hass, "select", "select_option", f"select.{SYSTEM}_energy_management", option="prediction"
    )
    assert _sent(aioclient_mock, "put", "/v1/config/ems/mode") == ["PREDICTION"]
    assert hass.states.get(f"select.{SYSTEM}_energy_management").state == "prediction"


async def test_appliance_selects(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """The schedule and the deadline policy of an appliance can be chosen."""
    base = "devices/home_appliances/dishwasher"
    _put_config(
        aioclient_mock, f"{base}/schedule_mode", config_with({f"{base}/schedule_mode": "DAILY"})
    )
    await _call(hass, "select", "select_option", "select.dishwasher_schedule", option="daily")
    assert _sent(aioclient_mock, "put", f"/v1/config/{base}/schedule_mode") == ["DAILY"]
    assert hass.states.get("select.dishwasher_schedule").state == "daily"
    assert hass.states.get("select.dishwasher_if_the_finish_time_cannot_be_met").state == (
        "best_effort"
    )


async def test_switch_write(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A switch writes true and false."""
    path = "devices/batteries/battery1/full_charge_allow_grid"
    entity_id = "switch.house_battery_charge_from_the_grid_for_a_due_full_charge"
    _put_config(aioclient_mock, path, config_with({path: True}))
    await _call(hass, "switch", "turn_on", entity_id)
    assert hass.states.get(entity_id).state == STATE_ON
    aioclient_mock.clear_requests()
    _put_config(aioclient_mock, path, config_with({path: False}))
    await _call(hass, "switch", "turn_off", entity_id)
    assert _sent(aioclient_mock, "put", f"/v1/config/{path}") == [False]
    assert hass.states.get(entity_id).state == STATE_OFF


async def test_heat_source_switch_refused(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A heat source without zone cannot be enabled; the reason of the server is shown."""
    answer(
        aioclient_mock,
        "put",
        "/v1/config/devices/heat_sources/heater1/enabled",
        "config_put_heat_source_enable",
    )
    with pytest.raises(HomeAssistantError) as error:
        await _call(hass, "switch", "turn_on", "switch.heater1_include_in_planning")
    assert "at least one zone" in error.value.translation_placeholders["detail"]
    assert hass.states.get("switch.heater1_include_in_planning").state == STATE_OFF


async def test_datetime_write_and_clear(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """The departure of a vehicle is set as ISO time and cleared by its button."""
    path = "devices/electric_vehicles/ev1/min_soc_deadline_datetime"
    departure = "2026-12-13T06:30:00+00:00"
    _put_config(aioclient_mock, path, config_with({path: departure}))
    await _call(hass, "datetime", "set_value", "datetime.ev1_departure", datetime=departure)
    assert _sent(aioclient_mock, "put", f"/v1/config/{path}") == [departure]
    assert hass.states.get("datetime.ev1_departure").state == departure

    aioclient_mock.clear_requests()
    _put_config(aioclient_mock, path, config_with({path: None}))
    await _call(hass, "button", "press", "button.ev1_clear_departure_time")
    assert _sent(aioclient_mock, "put", f"/v1/config/{path}") == [None]
    assert hass.states.get("datetime.ev1_departure").state == STATE_UNKNOWN


async def test_text_renames_device(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """The display name is written to the aliases and renames the device."""
    path = "eosdash/plan/device_alias"
    aliases = {"battery1": "House battery", "ev1": "Family car"}
    _put_config(aioclient_mock, path, config_with({path: aliases}))
    await _call(hass, "text", "set_value", "text.ev1_display_name", value="Family car")
    assert _sent(aioclient_mock, "put", f"/v1/config/{path}") == [aliases]
    assert hass.states.get("text.ev1_display_name").state == "Family car"
    device = dr.async_get(hass).async_get_device_by_identifier(
        (DOMAIN, f"{loaded.entry_id}_ev1"), loaded.entry_id
    )
    assert device is not None and device.name == "Family car"


async def test_text_clears_alias(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """An empty display name removes the alias."""
    path = "eosdash/plan/device_alias"
    _put_config(aioclient_mock, path, config_with({path: {}}))
    await _call(hass, "text", "set_value", "text.house_battery_display_name", value="")
    assert _sent(aioclient_mock, "put", f"/v1/config/{path}") == [{}]


# Buttons


async def test_run_button(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """The run button starts an optimization and fetches the plan again."""
    answer(aioclient_mock, "post", "/v1/energy-management/run", "run")
    plans = len(requests(aioclient_mock, "get", "/v1/energy-management/plan"))
    await _call(hass, "button", "press", f"button.{SYSTEM}_run_optimization_now")
    assert _sent(aioclient_mock, "post", "/v1/energy-management/run") == [{}]
    assert len(requests(aioclient_mock, "get", "/v1/energy-management/plan")) == plans + 1


async def test_run_button_refused(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A failed run shows the reason of the server."""
    answer(aioclient_mock, "post", "/v1/energy-management/run", "run_unknown_device")
    with pytest.raises(HomeAssistantError) as error:
        await _call(hass, "button", "press", f"button.{SYSTEM}_run_optimization_now")
    assert "Unknown devices" in error.value.translation_placeholders["detail"]


async def test_update_forecasts_button(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """The forecast button forces an update of all forecasts."""
    answer(aioclient_mock, "post", "/v1/prediction/update", "prediction_update")
    await _call(hass, "button", "press", f"button.{SYSTEM}_update_forecasts")
    calls = requests(aioclient_mock, "post", "/v1/prediction/update")
    assert len(calls) == 1
    assert calls[0][1].query["force_update"] == "true"


async def test_save_and_reset_buttons(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Save writes the configuration file; reset reloads it."""
    answer(aioclient_mock, "put", "/v1/config/file", "config_save")
    answer(aioclient_mock, "post", "/v1/config/reset", "config_reset")
    await _call(hass, "button", "press", f"button.{SYSTEM}_save_configuration")
    await _call(hass, "button", "press", f"button.{SYSTEM}_discard_unsaved_changes")
    assert len(requests(aioclient_mock, "put", "/v1/config/file")) == 1
    assert len(requests(aioclient_mock, "post", "/v1/config/reset")) == 1


# Calendar, event and energy


async def test_calendar(hass: HomeAssistant, loaded: MockConfigEntry) -> None:
    """The plan calendar has one event per device and mode."""
    state = hass.states.get(f"calendar.{SYSTEM}_energy_plan")
    assert state.state == STATE_ON
    response = await hass.services.async_call(
        "calendar",
        "get_events",
        {
            ATTR_ENTITY_ID: f"calendar.{SYSTEM}_energy_plan",
            "start_date_time": "2026-12-12T19:00:00+00:00",
            "end_date_time": "2026-12-14T00:00:00+00:00",
        },
        blocking=True,
        return_response=True,
    )
    events = response[f"calendar.{SYSTEM}_energy_plan"]["events"]
    summaries = {event["summary"] for event in events}
    assert "House battery: Self-consumption" in summaries
    assert any(summary.startswith("dishwasher: ") for summary in summaries)
    assert all(event["start"] < event["end"] for event in events)

    response = await hass.services.async_call(
        "calendar",
        "get_events",
        {
            ATTR_ENTITY_ID: f"calendar.{SYSTEM}_energy_plan",
            "start_date_time": "2027-01-01T00:00:00+00:00",
            "end_date_time": "2027-01-02T00:00:00+00:00",
        },
        blocking=True,
        return_response=True,
    )
    assert response[f"calendar.{SYSTEM}_energy_plan"]["events"] == []


async def test_calendar_in_german(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, server: AiohttpClientMocker
) -> None:
    """The modes are named in the language of Home Assistant."""
    hass.config.language = "de"
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()
    entity_id = er.async_get(hass).async_get_entity_id(
        "calendar", DOMAIN, f"{entry.entry_id}_system_plan_calendar"
    )
    state = hass.states.get(entity_id)
    assert state.attributes["message"] == "House battery: Eigenverbrauch"


async def test_solar_forecast(hass: HomeAssistant, loaded: MockConfigEntry) -> None:
    """The energy dashboard gets the PV forecast per hour in Wh."""
    forecast = await async_get_solar_forecast(hass, loaded.entry_id)
    assert forecast is not None
    hours = forecast["wh_hours"]
    assert len(hours) >= 24
    first = datetime.fromisoformat(min(hours))
    assert first.minute == 0
    assert hours["2026-12-13T04:00:00+01:00"] == pytest.approx(2603.3, abs=0.1)
    assert await async_get_solar_forecast(hass, "unknown") is None


async def test_age_sensor_moves(
    hass: HomeAssistant, loaded: MockConfigEntry, frozen_time: FrozenDateTimeFactory
) -> None:
    """The age of the last optimization grows with the polls."""
    frozen_time.tick(timedelta(minutes=10))
    async_fire_time_changed(hass)
    await hass.async_block_till_done()
    age = float(hass.states.get(f"sensor.{SYSTEM}_time_since_last_optimization").state)
    assert age == pytest.approx(29.6, abs=0.2)
    assert dt_util.utcnow().minute == 40


async def _setup_with(
    hass: HomeAssistant, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker, **bodies: Any
) -> None:
    """Set up the entry with some answers replaced."""
    mock_server(aioclient_mock, bodies=bodies)
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()


def _heater_config() -> dict[str, Any]:
    """Return the configuration with heater1 enabled in zone ``living``."""
    return config_with(
        {
            "devices/heat_sources/heater1/zone_ids": ["living"],
            "devices/heat_sources/heater1/enabled": True,
        }
    )


@pytest.mark.parametrize(
    ("issued_at", "valid_until"),
    [
        ("2026-12-12T19:00:00Z", "2026-12-12T19:20:00Z"),  # lease ended at 19:20
        ("2026-12-12T19:45:00Z", "2026-12-13T19:00:00Z"),  # issued after now
    ],
)
async def test_thermal_plan_outside_lease(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    issued_at: str,
    valid_until: str,
) -> None:
    """Heating advice outside the lease of its thermal plan is unknown."""
    plans = thermal_plans()
    plans[0]["issued_at"] = issued_at
    plans[0]["valid_until"] = valid_until
    await _setup_with(hass, entry, aioclient_mock, config=_heater_config(), thermal_plan=plans)
    assert hass.states.get("binary_sensor.heater1_heating_allowed_now").state == STATE_UNKNOWN
    assert hass.states.get("sensor.heater1_planned_room_temperature").state == STATE_UNKNOWN


async def test_thermal_plan_second_zone(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Only the thermal plan of the first zone of the heat source counts."""
    other = thermal_plans()[0]
    other["zone_id"] = "kitchen"
    other["intervals"][0]["target_temperature_c"] = 25.0
    other["intervals"][0]["heating_allowed"] = False
    await _setup_with(
        hass,
        entry,
        aioclient_mock,
        config=_heater_config(),
        thermal_plan=[other, *thermal_plans()],
    )
    assert hass.states.get("sensor.heater1_planned_room_temperature").state == "21.0"
    assert hass.states.get("binary_sensor.heater1_heating_allowed_now").state == STATE_ON


async def test_plan_entities_outside_window(
    hass: HomeAssistant,
    loaded: MockConfigEntry,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """After the end of the plan its modes are unknown and the plan is not valid."""
    frozen_time.move_to("2026-12-13T19:00:00+00:00")
    async_fire_time_changed(hass)
    await hass.async_block_till_done()
    assert hass.states.get(f"binary_sensor.{SYSTEM}_plan_valid").state == STATE_OFF
    for entity_id in (
        "sensor.house_battery_mode_now",
        "sensor.house_battery_next_mode",
        "sensor.house_battery_next_change",
        "sensor.dishwasher_mode_now",
        "sensor.dishwasher_next_start",
    ):
        assert hass.states.get(entity_id).state == STATE_UNKNOWN, entity_id


async def test_future_plan(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A plan that starts later is not valid yet and gives no mode, change or start."""
    plan = body("plan")
    plan["valid_from"] = "2026-12-12T21:30:00Z"
    await _setup_with(hass, entry, aioclient_mock, plan=plan)
    assert hass.states.get(f"binary_sensor.{SYSTEM}_plan_valid").state == STATE_OFF
    for entity_id in PLAN_ENTITIES:
        assert hass.states.get(entity_id).state == STATE_UNKNOWN, entity_id


#: Entities that follow the plan only inside its window.
PLAN_ENTITIES = (
    "sensor.house_battery_mode_now",
    "sensor.house_battery_next_mode",
    "sensor.house_battery_next_change",
    "sensor.dishwasher_mode_now",
    "sensor.dishwasher_next_start",
)


async def test_plan_ends_between_polls(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """At the end of the plan its entities change at once, without a poll."""
    hass.config_entries.async_update_entry(entry, options={CONF_SCAN_INTERVAL: 3600})
    plan = body("plan")
    plan["valid_until"] = "2026-12-12T19:30:05Z"
    await _setup_with(hass, entry, aioclient_mock, plan=plan)
    assert hass.states.get(f"binary_sensor.{SYSTEM}_plan_valid").state == STATE_ON
    assert hass.states.get("sensor.house_battery_mode_now").state != STATE_UNKNOWN
    polls = len(requests(aioclient_mock, "get", "/v1/health"))

    frozen_time.tick(timedelta(seconds=5))
    async_fire_time_changed(hass)
    await hass.async_block_till_done()
    assert len(requests(aioclient_mock, "get", "/v1/health")) == polls
    assert hass.states.get(f"binary_sensor.{SYSTEM}_plan_valid").state == STATE_OFF
    for entity_id in PLAN_ENTITIES:
        assert hass.states.get(entity_id).state == STATE_UNKNOWN, entity_id


async def test_charge_limit_changes_between_polls(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """The limit for charging from PV follows the steps of the plan within a mode."""
    hass.config_entries.async_update_entry(entry, options={CONF_SCAN_INTERVAL: 3600})
    plan = body("plan")
    step = next(item for item in plan["instructions"] if item["resource_id"] == "battery1")
    step |= {"execution_time": "2026-12-12T19:30:00Z", "pv_charge_limit_w": 1500.0}
    upcoming = step | {"execution_time": "2026-12-12T19:30:05Z", "pv_charge_limit_w": 0.0}
    plan["instructions"] = [step, upcoming]
    await _setup_with(hass, entry, aioclient_mock, plan=plan)
    mode = "sensor.house_battery_mode_now"
    assert hass.states.get(mode).attributes["pv_charge_limit_w"] == 1500.0

    frozen_time.tick(timedelta(seconds=5))
    async_fire_time_changed(hass)
    await hass.async_block_till_done()
    assert hass.states.get(mode).attributes["pv_charge_limit_w"] == 0.0


async def test_plan_starts_between_polls(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """At the start of a future plan its entities take its modes at once."""
    hass.config_entries.async_update_entry(entry, options={CONF_SCAN_INTERVAL: 3600})
    plan = body("plan")
    plan["valid_from"] = "2026-12-12T19:30:05Z"
    await _setup_with(hass, entry, aioclient_mock, plan=plan)
    assert hass.states.get(f"binary_sensor.{SYSTEM}_plan_valid").state == STATE_OFF

    frozen_time.tick(timedelta(seconds=5))
    async_fire_time_changed(hass)
    await hass.async_block_till_done()
    assert hass.states.get(f"binary_sensor.{SYSTEM}_plan_valid").state == STATE_ON
    assert hass.states.get("sensor.house_battery_mode_now").state != STATE_UNKNOWN


async def test_thermal_lease_ends_between_polls(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """At the end of a thermal lease the heating advice is unknown at once."""
    hass.config_entries.async_update_entry(entry, options={CONF_SCAN_INTERVAL: 3600})
    plans = thermal_plans()
    plans[0]["valid_until"] = "2026-12-12T19:30:05Z"
    await _setup_with(hass, entry, aioclient_mock, config=_heater_config(), thermal_plan=plans)
    allowed = "binary_sensor.heater1_heating_allowed_now"
    assert hass.states.get(allowed).state == STATE_ON

    frozen_time.tick(timedelta(seconds=5))
    async_fire_time_changed(hass)
    await hass.async_block_till_done()
    assert hass.states.get(allowed).state == STATE_UNKNOWN
    assert hass.states.get("sensor.heater1_planned_room_temperature").state == STATE_UNKNOWN


async def test_unload_cancels_the_boundary_update(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
) -> None:
    """After unloading no update at a window boundary is left waiting."""
    plan = body("plan")
    plan["valid_until"] = "2026-12-12T19:30:05Z"
    await _setup_with(hass, entry, aioclient_mock, plan=plan)
    coordinator = entry.runtime_data.plan
    assert coordinator._cancel_boundary is not None
    assert await hass.config_entries.async_unload(entry.entry_id)
    await hass.async_block_till_done()
    assert coordinator._cancel_boundary is None


async def test_refresh_that_ends_after_unload_leaves_no_timer(
    hass: HomeAssistant, loaded: MockConfigEntry
) -> None:
    """A slow answer that arrives after unloading starts no boundary update."""
    coordinator = loaded.runtime_data.plan
    health = await coordinator.client.get_health()
    asked = asyncio.Event()
    release = asyncio.Event()

    async def answer_late() -> Any:
        asked.set()
        await release.wait()
        return health

    with patch.object(coordinator.client, "get_health", side_effect=answer_late):
        refresh = asyncio.create_task(coordinator.async_refresh())
        await asked.wait()
        assert await hass.config_entries.async_unload(loaded.entry_id)
        release.set()
        await refresh
    assert coordinator._cancel_boundary is None


async def test_late_answer_does_not_undo_newer_write(
    hass: HomeAssistant, loaded: MockConfigEntry
) -> None:
    """Two writes run one after the other; the state shows the newer value."""
    coordinator = loaded.runtime_data.config
    path = "devices/batteries/battery1/min_soc_percentage"
    first_sent = asyncio.Event()
    release = asyncio.Event()
    sent: list[Any] = []

    async def put(put_path: str, value: Any) -> dict[str, Any]:
        sent.append(value)
        if value == 20:
            first_sent.set()
            await release.wait()
        return config_with({put_path: value})

    with patch.object(coordinator.client, "set_config_value", side_effect=put):
        first = asyncio.create_task(coordinator.async_set_value(path, 20))
        await first_sent.wait()
        second = asyncio.create_task(coordinator.async_set_value(path, 35))
        await asyncio.sleep(0)
        assert sent == [20]  # the second write waits for the first
        release.set()
        await first
        await second
    assert sent == [20, 35]
    assert coordinator.data.value(path) == 35


async def test_poll_waits_for_write(hass: HomeAssistant, loaded: MockConfigEntry) -> None:
    """A poll that starts during a write reads the configuration after it."""
    coordinator = loaded.runtime_data.config
    path = "devices/batteries/battery1/min_soc_percentage"
    release = asyncio.Event()
    stored: dict[str, Any] = {"value": 10}
    reads: list[Any] = []

    async def put(put_path: str, value: Any) -> dict[str, Any]:
        await release.wait()
        stored["value"] = value
        return config_with({put_path: value})

    async def get() -> dict[str, Any]:
        reads.append(stored["value"])
        return config_with({path: stored["value"]})

    with (
        patch.object(coordinator.client, "set_config_value", side_effect=put),
        patch.object(coordinator.client, "get_config", side_effect=get),
    ):
        write = asyncio.create_task(coordinator.async_set_value(path, 30))
        await asyncio.sleep(0)
        poll = asyncio.create_task(coordinator.async_refresh())
        for _ in range(5):
            await asyncio.sleep(0)
        assert reads == []  # the poll has not read during the write
        release.set()
        await write
        await poll
    assert reads == [30]
    assert coordinator.data.value(path) == 30


@pytest.mark.parametrize(
    ("action", "data"), [("get_config_value", {"path": "ems/mode"}), ("list_config_backups", {})]
)
async def test_reading_actions_wait_for_a_write(
    hass: HomeAssistant, loaded: MockConfigEntry, action: str, data: dict[str, Any]
) -> None:
    """Reading actions take the configuration lock, so they never read mid-write."""
    coordinator = loaded.runtime_data.config
    async with coordinator.lock:
        call = asyncio.create_task(
            hass.services.async_call(
                DOMAIN,
                action,
                {"config_entry_id": loaded.entry_id, **data},
                blocking=True,
                return_response=True,
            )
        )
        for _ in range(5):
            await asyncio.sleep(0)
        assert not call.done()
    with (
        patch.object(coordinator.client, "get_config_value", return_value="OPTIMIZATION"),
        patch.object(coordinator.client, "get_config_backups", return_value={}),
    ):
        await asyncio.wait_for(call, 1)


async def test_concurrent_display_names_keep_both(
    hass: HomeAssistant, loaded: MockConfigEntry
) -> None:
    """Renaming two devices at once keeps both names in the alias map."""
    coordinator = loaded.runtime_data.config
    path = "eosdash/plan/device_alias"
    stored: dict[str, Any] = {"value": {"battery1": "House battery"}}

    async def put(put_path: str, value: Any) -> dict[str, Any]:
        await asyncio.sleep(0)
        stored["value"] = value
        return config_with({put_path: value})

    component = hass.data["entity_components"]["text"]
    ev1 = component.get_entity("text.ev1_display_name")
    dishwasher = component.get_entity("text.dishwasher_display_name")
    with patch.object(coordinator.client, "set_config_value", side_effect=put):
        # Directly, not through the action, which may run one entity after the other.
        await asyncio.gather(ev1.async_set_value("Car"), dishwasher.async_set_value("Dishes"))
    assert stored["value"] == {"battery1": "House battery", "ev1": "Car", "dishwasher": "Dishes"}


@pytest.mark.parametrize(
    ("now", "today", "tomorrow"),
    [
        # 00:30 in Berlin is still the day before in UTC.
        ("2026-12-12T23:30:00+00:00", 24.0, None),
        ("2026-12-13T12:00:00+00:00", 24.0, None),
        ("2026-12-12T12:00:00+00:00", None, 24.0),
    ],
)
async def test_daily_totals_in_local_days(
    hass: HomeAssistant, berlin: None, now: str, today: float | None, tomorrow: float | None
) -> None:
    """Daily totals cover whole local days; a day without full forecast is unknown."""
    start = dt_util.parse_datetime("2026-12-13T00:00:00+01:00")
    result = _daily_totals(start, 24, start, now)
    assert result["energy_today_kwh"] == (pytest.approx(today) if today else None)
    assert result["energy_tomorrow_kwh"] == (pytest.approx(tomorrow) if tomorrow else None)


def _daily_totals(
    start: datetime, hours: int, delivered_from: datetime, now: str
) -> dict[str, Any]:
    """Return the attributes of the load forecast for hourly 1 kW from ``start``.

    The provider delivered the values from ``delivered_from`` on; the hours before
    stand for values the server filled in.
    """
    frame = {
        "data": {
            (start + timedelta(hours=hour)).isoformat(): {"loadforecast_power_w": 1000.0}
            for hour in range(hours)
        }
    }
    data = PlanData(
        health={},
        forecasts=frame,
        delivered={"loadforecast_power_w": (delivered_from, start + timedelta(hours=hours))},
    )
    attributes = _forecast_attributes("loadforecast_power_w", True)
    return attributes(None, data, dt_util.parse_datetime(now))  # type: ignore[arg-type]


@pytest.mark.parametrize(
    ("start", "hours", "today"),
    [
        ("2026-03-28T23:00:00+00:00", 23, 23.0),  # spring forward: a day of 23 hours
        ("2026-10-24T22:00:00+00:00", 25, 25.0),  # fall back: a day of 25 hours
        ("2026-10-24T22:00:00+00:00", 24, None),  # the 25th hour is missing
        ("2026-03-28T23:00:00+00:00", 22, None),
    ],
)
async def test_daily_totals_on_days_of_23_and_25_hours(
    hass: HomeAssistant, berlin: None, start: str, hours: int, today: float | None
) -> None:
    """A local day is as long as it is in UTC."""
    moment = dt_util.parse_datetime(start)
    noon = (moment + timedelta(hours=12)).isoformat()
    result = _daily_totals(moment, hours, moment, noon)
    assert result["energy_today_kwh"] == (pytest.approx(today) if today else None)


async def test_daily_totals_leave_out_filled_hours(hass: HomeAssistant, berlin: None) -> None:
    """Hours the server filled in before the first delivered value are no forecast."""
    midnight = dt_util.parse_datetime("2026-12-12T00:00:00+01:00")
    delivered = dt_util.parse_datetime("2026-12-12T20:00:00+00:00")
    result = _daily_totals(midnight, 72, delivered, "2026-12-12T20:30:00+00:00")
    assert result["energy_today_kwh"] is None
    assert result["energy_rest_of_today_kwh"] == pytest.approx(2.5)
    assert result["energy_tomorrow_kwh"] == pytest.approx(24.0)


async def test_delivered_span_from_raw_series(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """The raw series of each power forecast tells which hours the provider delivered."""
    calls = requests(aioclient_mock, "get", "/v1/prediction/series")
    assert sorted(call[1].query["key"] for call in calls) == [
        "loadforecast_power_w",
        "pvforecast_ac_power",
    ]
    assert all("processing" not in call[1].query for call in calls)
    span = loaded.runtime_data.plan.data.delivered["pvforecast_ac_power"]
    assert [moment.isoformat() for moment in span] == [
        "2026-12-12T19:00:00+00:00",
        "2026-12-14T19:00:00+00:00",
    ]
    # The recording starts at 20:00 local time, so today is unknown, tomorrow is not.
    state = hass.states.get(f"sensor.{SYSTEM}_pv_forecast")
    assert state.attributes["energy_today_kwh"] is None
    assert state.attributes["energy_tomorrow_kwh"] is not None


async def test_forecasts_fetched_from_local_midnight(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Forecasts are asked from the start of the local day until after tomorrow."""
    query = requests(aioclient_mock, "get", "/v1/prediction/dataframe")[0][1].query
    assert query["start_datetime"] == "2026-12-12T00:00:00+01:00"
    assert query["end_datetime"] == "2026-12-14T19:00:00+00:00"


async def test_planned_soc_attributes(hass: HomeAssistant, loaded: MockConfigEntry) -> None:
    """The last planned value is named for what it is: the start of the last slot."""
    state = hass.states.get("sensor.house_battery_planned_state_of_charge")
    forecast = state.attributes["forecast"]
    assert "at_end" not in state.attributes
    assert state.attributes["at_start_of_last_slot"] == round(forecast[-1]["value"], 1)
    assert state.attributes["last_slot_start"] == forecast[-1]["start"]


async def test_amounts_are_euros(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, server: AiohttpClientMocker
) -> None:
    """Costs and prices stay in euros, the currency the server computes in."""
    hass.config.currency = "USD"
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()
    for key in ("planned_costs", "planned_revenue", "planned_net_costs", "planned_savings"):
        assert hass.states.get(f"sensor.{SYSTEM}_{key}").attributes["unit_of_measurement"] == (
            "EUR"
        )
    for key in ("electricity_price", "feed_in_tariff"):
        assert hass.states.get(f"sensor.{SYSTEM}_{key}").attributes["unit_of_measurement"] == (
            "EUR/kWh"
        )


@pytest.mark.parametrize(
    ("entity_id", "minimum"),
    [("number.house_battery_capacity", 100), ("number.dishwasher_energy_per_run", 10)],
)
async def test_positive_numbers_refuse_zero(
    hass: HomeAssistant,
    loaded: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    entity_id: str,
    minimum: int,
) -> None:
    """Capacity and energy per run must be above 0, as the server requires."""
    assert hass.states.get(entity_id).attributes["min"] == minimum
    before = len(aioclient_mock.mock_calls)
    with pytest.raises(ServiceValidationError):
        await _call(hass, "number", "set_value", entity_id, value=0)
    assert len(aioclient_mock.mock_calls) == before
