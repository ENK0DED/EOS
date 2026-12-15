"""Tests of setup, unloading, the coordinators, instant updates and the devices."""

from __future__ import annotations

import asyncio
from datetime import timedelta
from typing import Any
from unittest.mock import patch

from freezegun.api import FrozenDateTimeFactory
import pytest
from pytest_homeassistant_custom_component.common import (
    MockConfigEntry,
    async_capture_events,
    async_fire_time_changed,
)
from pytest_homeassistant_custom_component.test_util.aiohttp import AiohttpClientMocker
from pytest_homeassistant_custom_component.typing import ClientSessionGenerator

from custom_components.wattwerk.const import (
    CONF_INSTANT_UPDATES,
    CONF_VERIFY_SSL,
    CONF_WEBHOOK_ID,
    DOMAIN,
    EVENT_PLAN_UPDATED,
)
from homeassistant.config_entries import ConfigEntryState
from homeassistant.const import CONF_URL, STATE_OFF, STATE_ON, STATE_UNAVAILABLE
from homeassistant.core import HomeAssistant
from homeassistant.helpers import device_registry as dr
from homeassistant.helpers import issue_registry as ir
from homeassistant.loader import async_get_integration
from homeassistant.setup import async_setup_component

from .conftest import ROUTES, BASE_URL, body, config_with, mock_server, requests, thermal_plans

PLAN_VALID = "binary_sensor.wattwerk_eos_test_plan_valid"
CONNECTED = "binary_sensor.wattwerk_eos_test_server_connected"
PRICE_FAILING = "binary_sensor.wattwerk_eos_test_electricity_price_failing"
BATTERY_MODE = "sensor.house_battery_mode_now"
WEBHOOK_ID = "wattwerk_test_webhook"


async def _setup(hass: HomeAssistant, entry: MockConfigEntry) -> None:
    """Set up the entry and wait until it is done."""
    await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()


async def _tick(hass: HomeAssistant, freezer: FrozenDateTimeFactory, seconds: int) -> None:
    """Move the time and let the coordinators poll."""
    freezer.tick(timedelta(seconds=seconds))
    async_fire_time_changed(hass)
    await hass.async_block_till_done()


class TestSystemDeviceRegistration:
    """Registration across supported Home Assistant device metadata formats."""

    async def test_setup_and_unload(self, hass: HomeAssistant, loaded: MockConfigEntry) -> None:
        """The entry loads, creates its devices and unloads cleanly."""
        assert loaded.state is ConfigEntryState.LOADED
        devices = dr.async_entries_for_config_entry(dr.async_get(hass), loaded.entry_id)
        names = sorted(device.name for device in devices)
        assert names == [
            "House battery",
            "Wattwerk (eos.test)",
            "dishwasher",
            "ev1",
            "heater1",
            "inverter1",
        ]
        system = next(device for device in devices if device.name == "Wattwerk (eos.test)")
        assert system.sw_version == "0.4.0rc7.dev2612111285354784"
        assert all(device.via_device_id == system.id for device in devices if device is not system)
        assert hass.states.get(PLAN_VALID).state == STATE_ON

        assert await hass.config_entries.async_unload(loaded.entry_id)
        await hass.async_block_till_done()
        assert loaded.state is ConfigEntryState.NOT_LOADED

    @pytest.mark.usefixtures("server")
    async def test_register_system_device_without_mapping_access(
        self, hass: HomeAssistant, entry: MockConfigEntry
    ) -> None:
        """New Core versions expose the registry fields through DeviceInfo.as_dict()."""
        with patch("custom_components.wattwerk.device_info") as info:
            info.return_value.as_dict.return_value = {
                "identifiers": {(DOMAIN, entry.entry_id)},
                "name": entry.title,
            }
            await _setup(hass, entry)
            info.return_value.as_dict.assert_called_once_with()
        assert entry.state is ConfigEntryState.LOADED
        system = dr.async_get(hass).async_get(entry.runtime_data.system_device_id)
        assert system is not None
        assert (DOMAIN, entry.entry_id) in system.identifiers


async def test_setup_retry_when_unreachable(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A server that cannot be reached makes the setup retry later."""
    aioclient_mock.get(f"{BASE_URL}/v1/config", exc=TimeoutError())
    await _setup(hass, entry)
    assert entry.state is ConfigEntryState.SETUP_RETRY


async def test_setup_retry_when_health_fails(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A failing health check makes the setup retry later."""
    mock_server(aioclient_mock, health="config_revert_unknown")
    await _setup(hass, entry)
    assert entry.state is ConfigEntryState.SETUP_RETRY


async def test_missing_documents_are_no_error(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A server without plan, solution or forecasts still loads."""
    mock_server(
        aioclient_mock,
        plan="prediction_series_unknown",
        solution="prediction_series_unknown",
        details="prediction_series_unknown",
        dataframe="prediction_series_unknown",
        log="prediction_series_unknown",
        config_backups="config_revert_unknown",
    )
    await _setup(hass, entry)
    assert entry.state is ConfigEntryState.LOADED
    assert hass.states.get(PLAN_VALID).state == STATE_OFF
    assert hass.states.get(BATTERY_MODE).state == "unknown"
    assert hass.states.get("sensor.wattwerk_eos_test_pv_forecast").state == "unknown"
    assert hass.states.get("sensor.wattwerk_eos_test_configuration_backups").state == "0"


async def test_polls_health_and_fetches_on_new_run(
    hass: HomeAssistant,
    loaded: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """Only the health is polled until a new optimization finished."""
    assert len(requests(aioclient_mock, "get", "/v1/energy-management/plan")) == 1
    await _tick(hass, frozen_time, 31)
    assert len(requests(aioclient_mock, "get", "/v1/health")) == 2
    assert len(requests(aioclient_mock, "get", "/v1/energy-management/plan")) == 1

    health = body("health")
    health["energy-management"]["last_run_datetime"] = "2026-12-12T19:30:10Z"
    plan = body("plan")
    plan["generated_at"] = "2026-12-12T19:30:09Z"
    aioclient_mock.clear_requests()
    mock_server(aioclient_mock, bodies={"health": health, "plan": plan})
    await _tick(hass, frozen_time, 31)
    assert len(requests(aioclient_mock, "get", "/v1/energy-management/plan")) == 1
    assert hass.states.get("sensor.wattwerk_eos_test_last_optimization").state == (
        "2026-12-12T19:30:09+00:00"
    )


async def test_server_that_never_optimized(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """Its moving run time is no run: no age, no refetch; the first plan is fetched."""
    mock_server(
        aioclient_mock, health="health_never_run", plan="plan_none", solution="solution_none"
    )
    await _setup(hass, entry)
    assert hass.states.get("sensor.wattwerk_eos_test_last_optimization").state == "unknown"
    assert hass.states.get("sensor.wattwerk_eos_test_time_since_last_optimization").state == (
        "unknown"
    )
    for second in (1, 2, 3):
        health = body("health_never_run")
        health["energy-management"]["last_run_datetime"] = f"2026-12-12T19:3{second}:00Z"
        aioclient_mock.clear_requests()
        mock_server(
            aioclient_mock,
            bodies={"health": health},
            plan="plan_none",
            solution="solution_none",
        )
        await _tick(hass, frozen_time, 31)
        assert requests(aioclient_mock, "get", "/v1/prediction/dataframe") == []
        assert requests(aioclient_mock, "get", "/v1/energy-management/optimization/solution") == []

    aioclient_mock.clear_requests()
    mock_server(aioclient_mock)
    await _tick(hass, frozen_time, 31)
    assert len(requests(aioclient_mock, "get", "/v1/prediction/dataframe")) == 1
    assert hass.states.get("sensor.wattwerk_eos_test_last_optimization").state == (
        "2026-12-12T19:10:23+00:00"
    )


async def test_refetches_stale_data(
    hass: HomeAssistant,
    loaded: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """Plan and forecasts are fetched again after 15 minutes without a new run."""
    for _ in range(30):
        await _tick(hass, frozen_time, 31)
    assert len(requests(aioclient_mock, "get", "/v1/energy-management/plan")) >= 2
    assert len(requests(aioclient_mock, "get", "/v1/prediction/dataframe")) >= 2


async def test_unavailable_and_recovery(
    hass: HomeAssistant,
    loaded: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """Entities become unavailable when the server is gone and recover after."""
    aioclient_mock.clear_requests()
    aioclient_mock.get(f"{BASE_URL}/v1/health", exc=TimeoutError())
    await _tick(hass, frozen_time, 31)
    assert hass.states.get(BATTERY_MODE).state == STATE_UNAVAILABLE
    assert hass.states.get(CONNECTED).state == STATE_OFF

    aioclient_mock.clear_requests()
    mock_server(aioclient_mock)
    await _tick(hass, frozen_time, 31)
    assert hass.states.get(BATTERY_MODE).state == "self_consumption"
    assert hass.states.get(CONNECTED).state == STATE_ON


async def test_unavailable_when_details_fail(
    hass: HomeAssistant,
    loaded: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """A server that answers the health but not the plan fails the update."""
    health = body("health")
    health["energy-management"]["last_run_datetime"] = "2026-12-12T19:30:10Z"
    aioclient_mock.clear_requests()
    aioclient_mock.get(f"{BASE_URL}/v1/health", json=health)
    aioclient_mock.get(f"{BASE_URL}/v1/energy-management/plan", exc=TimeoutError())
    await _tick(hass, frozen_time, 31)
    assert hass.states.get(BATTERY_MODE).state == STATE_UNAVAILABLE


async def test_config_coordinator_failure(
    hass: HomeAssistant,
    loaded: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """Configuration entities become unavailable when the configuration cannot be read."""
    aioclient_mock.clear_requests()
    mock_server(aioclient_mock, config="config_revert_unknown")
    await _tick(hass, frozen_time, 301)
    assert hass.states.get("number.house_battery_minimum_state_of_charge").state == (
        STATE_UNAVAILABLE
    )
    aioclient_mock.clear_requests()
    mock_server(aioclient_mock)
    await _tick(hass, frozen_time, 301)
    assert hass.states.get("number.house_battery_minimum_state_of_charge").state == "10.0"


async def test_plan_event(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """A new plan fires the bus event and the event entity."""
    events = async_capture_events(hass, EVENT_PLAN_UPDATED)
    mock_server(aioclient_mock)
    await _setup(hass, entry)
    assert len(events) == 1
    assert events[0].data["first"] is True
    assert events[0].data["plan_id"] == body("plan")["id"]
    assert events[0].data["config_entry_id"] == entry.entry_id

    plan = body("plan")
    plan["id"] = "plan-new"
    health = body("health")
    health["energy-management"]["last_run_datetime"] = "2026-12-12T19:30:10Z"
    aioclient_mock.clear_requests()
    mock_server(aioclient_mock, bodies={"plan": plan, "health": health})
    await _tick(hass, frozen_time, 31)
    assert len(events) == 2
    assert events[1].data == {
        "config_entry_id": entry.entry_id,
        "plan_id": "plan-new",
        "generated_at": plan["generated_at"],
        "valid_from": plan["valid_from"],
        "valid_until": plan["valid_until"],
        "first": False,
    }
    state = hass.states.get("event.wattwerk_eos_test_plan_updates")
    assert state.attributes["event_type"] == "plan_updated"
    assert state.attributes["plan_id"] == "plan-new"


async def test_provider_failing_from_log(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A provider the log reports as failing is shown as a problem."""
    config = config_with({"elecprice/provider": "ElecPriceImport"})
    mock_server(aioclient_mock, bodies={"config": config})
    await _setup(hass, entry)
    state = hass.states.get(PRICE_FAILING)
    assert state.state == STATE_ON
    assert state.attributes["reason"] == "update_failed"
    assert state.attributes["provider"] == "ElecPriceImport"
    assert hass.states.get("binary_sensor.wattwerk_eos_test_pv_forecast_failing").state == (
        STATE_OFF
    )


async def test_provider_failing_without_current_value(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A forecast without value for now is shown as a problem; a missing log is no error."""
    mock_server(
        aioclient_mock,
        dataframe="prediction_dataframe_price_failing",
        log="prediction_series_unknown",
    )
    await _setup(hass, entry)
    state = hass.states.get(PRICE_FAILING)
    assert state.state == STATE_ON
    assert state.attributes["reason"] == "no_current_value"


async def test_log_is_not_read_again_when_unavailable(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """A server without log file is asked for its log only once."""
    mock_server(aioclient_mock, log="prediction_series_unknown")
    await _setup(hass, entry)
    for _ in range(30):
        await _tick(hass, frozen_time, 31)
    assert len(requests(aioclient_mock, "get", "/v1/logging/log")) == 1


async def test_log_internal_error_is_not_read_again(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """A server started without file logging answers with an internal error once."""
    # The server's answer to a missing log file: its generic internal-error document.
    mock_server(aioclient_mock, log="config_revert_unknown")
    await _setup(hass, entry)
    for _ in range(30):
        await _tick(hass, frozen_time, 31)
    assert len(requests(aioclient_mock, "get", "/v1/energy-management/plan")) >= 2
    assert len(requests(aioclient_mock, "get", "/v1/logging/log")) == 1


async def test_log_network_error_is_tried_again(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """A log request that times out is tried again on the next full refresh."""
    aioclient_mock.get(f"{BASE_URL}/v1/logging/log", exc=TimeoutError())
    mock_server(aioclient_mock)
    await _setup(hass, entry)
    for _ in range(30):
        await _tick(hass, frozen_time, 31)
    assert len(requests(aioclient_mock, "get", "/v1/logging/log")) >= 2


@pytest.mark.parametrize("status", [502, 503, 504])
async def test_log_unavailable_for_a_while_is_read_again(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    status: int,
) -> None:
    """A passing gateway or unavailable answer is tried again on the next full refresh."""
    config = config_with({"elecprice/provider": "ElecPriceImport"})
    aioclient_mock.get(f"{BASE_URL}/v1/logging/log", status=status, json={"title": "Busy"})
    mock_server(aioclient_mock, bodies={"config": config})
    await _setup(hass, entry)
    assert hass.states.get(PRICE_FAILING).state == STATE_OFF

    aioclient_mock.clear_requests()
    mock_server(aioclient_mock, bodies={"config": config})
    entry.runtime_data.plan.request_full_refresh()
    await entry.runtime_data.plan.async_refresh()
    await hass.async_block_till_done()
    assert len(requests(aioclient_mock, "get", "/v1/logging/log")) == 1
    assert hass.states.get(PRICE_FAILING).state == STATE_ON


async def test_thermal_plan_entities(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Heat sources with a zone show the target temperature of the thermal plan."""
    config = config_with({"devices/heat_sources/heater1/zone_ids": ["living"]})
    config["devices"]["heat_sources"]["heater1"]["enabled"] = True
    mock_server(aioclient_mock, bodies={"config": config, "thermal_plan": thermal_plans()})
    await _setup(hass, entry)
    assert hass.states.get("sensor.heater1_planned_room_temperature").state == "21.0"
    assert hass.states.get("binary_sensor.heater1_heating_allowed_now").state == STATE_ON
    assert hass.states.get("switch.heater1_include_in_planning").state == STATE_ON


async def _setup_instant(
    hass: HomeAssistant,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    instant: bool,
    notify_url: str | None,
) -> list[tuple[Any, ...]]:
    """Set up an entry with a webhook id and return the writes of ``ems/notify_url``."""
    await async_setup_component(hass, "webhook", {})
    await hass.config.async_update(internal_url="http://ha.test:8123")
    hass.config_entries.async_update_entry(
        entry, options={CONF_INSTANT_UPDATES: instant, CONF_WEBHOOK_ID: WEBHOOK_ID}
    )
    mock_server(aioclient_mock, bodies={"config": config_with({"ems/notify_url": notify_url})})
    aioclient_mock.put(f"{BASE_URL}/v1/config/ems/notify_url", json=body("config"))
    aioclient_mock.get(f"{BASE_URL}/v1/config/ems/notify_url", json=notify_url)
    await _setup(hass, entry)
    return requests(aioclient_mock, "put", "/v1/config/ems/notify_url")


async def test_instant_updates_set_notify_url(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    hass_client_no_auth: ClientSessionGenerator,
) -> None:
    """With instant updates the server is told the webhook; a call fetches the new plan."""
    writes = await _setup_instant(hass, entry, aioclient_mock, True, None)
    assert len(writes) == 1
    assert writes[0][2] == f'"http://ha.test:8123/api/webhook/{WEBHOOK_ID}"'

    plans_before = len(requests(aioclient_mock, "get", "/v1/energy-management/plan"))
    client = await hass_client_no_auth()
    response = await client.post(f"/api/webhook/{WEBHOOK_ID}", json={})
    assert response.status == 200
    await hass.async_block_till_done()
    assert len(requests(aioclient_mock, "get", "/v1/energy-management/plan")) == plans_before + 1


async def test_instant_updates_keep_matching_notify_url(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A notify URL that already points to the webhook is not written again."""
    url = f"http://ha.test:8123/api/webhook/{WEBHOOK_ID}"
    assert await _setup_instant(hass, entry, aioclient_mock, True, url) == []


async def test_instant_updates_off_clears_notify_url(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Turning instant updates off clears a notify URL that points to the webhook."""
    url = f"http://ha.test:8123/api/webhook/{WEBHOOK_ID}"
    writes = await _setup_instant(hass, entry, aioclient_mock, False, url)
    assert [write[2] for write in writes] == ["null"]


async def test_instant_updates_off_keeps_foreign_notify_url(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A notify URL of somebody else is left alone."""
    writes = await _setup_instant(hass, entry, aioclient_mock, False, "http://other.test/hook")
    assert writes == []


async def test_unload_retires_notify_url(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Unloading the entry clears the notify URL that points to its webhook."""
    url = f"http://ha.test:8123/api/webhook/{WEBHOOK_ID}"
    assert await _setup_instant(hass, entry, aioclient_mock, True, url) == []
    assert await hass.config_entries.async_unload(entry.entry_id)
    await hass.async_block_till_done()
    writes = requests(aioclient_mock, "put", "/v1/config/ems/notify_url")
    assert [write[2] for write in writes] == ["null"]


async def test_unload_keeps_notify_url_changed_meanwhile(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A destination set by someone else after the setup is not cleared on unload."""
    await _setup_instant(hass, entry, aioclient_mock, True, None)
    aioclient_mock.clear_requests()
    aioclient_mock.get(f"{BASE_URL}/v1/config/ems/notify_url", json="http://other.test/hook")
    mock_server(aioclient_mock)
    assert await hass.config_entries.async_unload(entry.entry_id)
    await hass.async_block_till_done()
    assert requests(aioclient_mock, "put", "/v1/config/ems/notify_url") == []


async def test_remove_entry_clears_notify_url(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Removing an entry that is not loaded clears the notify URL of its webhook."""
    url = f"http://ha.test:8123/api/webhook/{WEBHOOK_ID}"
    await hass.config.async_update(internal_url="http://ha.test:8123")
    hass.config_entries.async_update_entry(
        entry, options={CONF_INSTANT_UPDATES: True, CONF_WEBHOOK_ID: WEBHOOK_ID}
    )
    aioclient_mock.get(f"{BASE_URL}/v1/config/ems/notify_url", json=url)
    aioclient_mock.put(f"{BASE_URL}/v1/config/ems/notify_url", json=body("config"))
    assert await hass.config_entries.async_remove(entry.entry_id)
    await hass.async_block_till_done()
    writes = requests(aioclient_mock, "put", "/v1/config/ems/notify_url")
    assert [write[2] for write in writes] == ["null"]


async def test_instant_updates_never_replace_foreign_notify_url(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    hass_client_no_auth: ClientSessionGenerator,
) -> None:
    """Another destination is kept; instant updates stay off and a repair says why."""
    writes = await _setup_instant(hass, entry, aioclient_mock, True, "http://other.test/hook")
    assert writes == []
    issue = ir.async_get(hass).async_get_issue(DOMAIN, f"notify_url_in_use_{entry.entry_id}")
    assert issue is not None
    assert issue.translation_key == "notify_url_in_use"
    assert WEBHOOK_ID not in hass.data.get("webhook", {})
    client = await hass_client_no_auth()
    response = await client.post(f"/api/webhook/{WEBHOOK_ID}", json={})
    plans = len(requests(aioclient_mock, "get", "/v1/energy-management/plan"))
    await hass.async_block_till_done()
    assert len(requests(aioclient_mock, "get", "/v1/energy-management/plan")) == plans
    assert response.status == 200  # webhook answers 200 for unknown ids as well

    assert await hass.config_entries.async_unload(entry.entry_id)
    await hass.async_block_till_done()
    assert requests(aioclient_mock, "put", "/v1/config/ems/notify_url") == []


@pytest.mark.parametrize(
    "foreign",
    [
        f"https://other.test/relay/api/webhook/{WEBHOOK_ID}/extra",
        f"http://ha.test:8123/api/webhook/{WEBHOOK_ID}/",
        f"https://ha.example/api/webhook/{WEBHOOK_ID}",
    ],
)
async def test_notify_url_with_our_path_is_not_ours(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    foreign: str,
) -> None:
    """Only exactly the generated URL is ours; another one keeps a repair issue."""
    assert await _setup_instant(hass, entry, aioclient_mock, True, foreign) == []
    issue = ir.async_get(hass).async_get_issue(DOMAIN, f"notify_url_in_use_{entry.entry_id}")
    assert issue is not None
    assert await hass.config_entries.async_unload(entry.entry_id)
    await hass.async_block_till_done()
    assert requests(aioclient_mock, "put", "/v1/config/ems/notify_url") == []


async def test_instant_updates_off_keeps_url_with_our_path(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Turning instant updates off leaves a longer URL that contains our path."""
    foreign = f"https://other.test/relay/api/webhook/{WEBHOOK_ID}/extra"
    assert await _setup_instant(hass, entry, aioclient_mock, False, foreign) == []


async def test_retire_waits_for_a_running_write(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A destination written while the entry unloads is read before the clear."""
    url = f"http://ha.test:8123/api/webhook/{WEBHOOK_ID}"
    await _setup_instant(hass, entry, aioclient_mock, True, url)
    config = entry.runtime_data.config
    server = {"value": url}
    started, release = asyncio.Event(), asyncio.Event()
    writes: list[Any] = []

    async def put(path: str, value: Any) -> dict[str, Any]:
        if value:
            started.set()
            await release.wait()
        writes.append(value)
        server["value"] = value
        return config_with({path: value})

    async def get(path: str) -> Any:
        return server["value"]

    with (
        patch.object(config.client, "set_config_value", side_effect=put),
        patch.object(config.client, "get_config_value", side_effect=get),
    ):
        change = asyncio.create_task(
            config.async_set_value("ems/notify_url", "http://other.test/n")
        )
        await started.wait()
        retire = asyncio.create_task(hass.config_entries.async_unload(entry.entry_id))
        await asyncio.sleep(0)
        release.set()
        await asyncio.gather(change, retire)
    assert writes == ["http://other.test/n"]


async def test_reconfigure_retires_notify_url_on_old_server(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """After a change of the server address the old server no longer calls the hook."""
    url = f"http://ha.test:8123/api/webhook/{WEBHOOK_ID}"
    await _setup_instant(hass, entry, aioclient_mock, True, url)
    new = "http://new.test:8503"
    aioclient_mock.get(f"{new}/v1/health", json=body("health"))
    for method, path, name in ROUTES.values():
        aioclient_mock.request(method, new + path, json=body(name))
    aioclient_mock.get(f"{new}/v1/config/ems/notify_url", json=None)
    aioclient_mock.put(f"{new}/v1/config/ems/notify_url", json=body("config"))
    result = await entry.start_reconfigure_flow(hass)
    result = await hass.config_entries.flow.async_configure(
        result["flow_id"], {CONF_URL: new, CONF_VERIFY_SSL: True}
    )
    await hass.async_block_till_done()
    assert result["reason"] == "reconfigure_successful"
    writes = [
        (call[1].host, call[2])
        for call in aioclient_mock.mock_calls
        if call[0].lower() == "put" and call[1].path == "/v1/config/ems/notify_url"
    ]
    assert writes == [("eos.test", "null"), ("new.test", f'"{url}"')]


async def test_remove_entry_without_webhook(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Without a webhook nothing is written on removal."""
    assert await hass.config_entries.async_remove(loaded.entry_id)
    await hass.async_block_till_done()
    assert requests(aioclient_mock, "put", "/v1/config/ems/notify_url") == []


async def test_options_change_reloads(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Changed options reload the entry."""
    before = len(requests(aioclient_mock, "get", "/v1/config"))
    hass.config_entries.async_update_entry(loaded, options={"scan_interval": 60})
    await hass.async_block_till_done()
    assert loaded.state is ConfigEntryState.LOADED
    assert len(requests(aioclient_mock, "get", "/v1/config")) == before + 1


async def test_new_and_removed_devices(
    hass: HomeAssistant,
    loaded: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
    hass_ws_client: Any,
) -> None:
    """A device added on the server appears; a removed one may be deleted."""
    config = config_with({})
    battery = config["devices"]["batteries"]["battery1"]
    config["devices"]["batteries"]["battery2"] = {**battery, "device_id": "battery2"}
    del config["devices"]["home_appliances"]["dishwasher"]
    aioclient_mock.clear_requests()
    mock_server(aioclient_mock, bodies={"config": config})
    await _tick(hass, frozen_time, 301)
    assert hass.states.get("sensor.battery2_mode_now") is not None

    registry = dr.async_get(hass)
    dishwasher, battery1, system = (
        registry.async_get_device_by_identifier((DOMAIN, identifier), loaded.entry_id)
        for identifier in (
            f"{loaded.entry_id}_dishwasher",
            f"{loaded.entry_id}_battery1",
            loaded.entry_id,
        )
    )
    assert dishwasher and battery1 and system

    await async_setup_component(hass, "config", {})
    client = await hass_ws_client(hass)
    for device, allowed in ((dishwasher, True), (battery1, False), (system, False)):
        await client.send_json_auto_id(
            {
                "type": "config/device_registry/remove_config_entry",
                "config_entry_id": loaded.entry_id,
                "device_id": device.id,
            }
        )
        response = await client.receive_json()
        assert response["success"] is allowed


async def test_reconfigure_loaded_entry_reloads_once(
    hass: HomeAssistant,
    loaded: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    caplog: pytest.LogCaptureFixture,
) -> None:
    """A new address reloads the loaded entry once and updates a generated title."""
    new = "http://new.test:8503"
    for method, path, name in ROUTES.values():
        aioclient_mock.request(method, new + path, json=body(name))
    result = await loaded.start_reconfigure_flow(hass)
    result = await hass.config_entries.flow.async_configure(
        result["flow_id"], {CONF_URL: new, CONF_VERIFY_SSL: True}
    )
    await hass.async_block_till_done()
    assert result["reason"] == "reconfigure_successful"
    assert loaded.state is ConfigEntryState.LOADED
    assert loaded.data[CONF_URL] == new
    assert loaded.title == "Wattwerk (new.test)"
    new_reads = [
        call
        for call in aioclient_mock.mock_calls
        if call[0].lower() == "get" and call[1].host == "new.test" and call[1].path == "/v1/config"
    ]
    assert len(new_reads) == 1
    assert "update listener" not in caplog.text


async def test_reconfigure_keeps_custom_title(
    hass: HomeAssistant, loaded: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A title the user chose is kept."""
    hass.config_entries.async_update_entry(loaded, title="Basement server")
    await hass.async_block_till_done()
    new = "http://new.test:8503"
    for method, path, name in ROUTES.values():
        aioclient_mock.request(method, new + path, json=body(name))
    result = await loaded.start_reconfigure_flow(hass)
    await hass.config_entries.flow.async_configure(
        result["flow_id"], {CONF_URL: new, CONF_VERIFY_SSL: True}
    )
    await hass.async_block_till_done()
    assert loaded.title == "Basement server"


async def test_manifest_points_to_the_repository_that_holds_it(hass: HomeAssistant) -> None:
    """Documentation and issue tracker are those of the repository with the integration."""
    integration = await async_get_integration(hass, DOMAIN)

    repository = "https://github.com/ENK0DED/EOS"
    assert integration.documentation == (
        f"{repository}/blob/main/custom_components/wattwerk/README.md"
    )
    assert integration.issue_tracker == f"{repository}/issues"
