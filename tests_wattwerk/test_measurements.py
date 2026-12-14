"""Tests of pushing entity states to the server as measurements."""

from __future__ import annotations

import json
from datetime import timedelta
from typing import Any

from freezegun.api import FrozenDateTimeFactory
import pytest
from pytest_homeassistant_custom_component.common import MockConfigEntry, async_fire_time_changed
from pytest_homeassistant_custom_component.test_util.aiohttp import AiohttpClientMocker

from custom_components.wattwerk.const import CONF_MEASUREMENTS
from custom_components.wattwerk.coordinator import ConfigData
from custom_components.wattwerk.measurements import MeasurementUnits, convert_state
from homeassistant.core import HomeAssistant, State
from homeassistant.exceptions import HomeAssistantError, ServiceValidationError

from .conftest import BASE_URL, answer, body, config_with, mock_server, requests

MAPPING = {
    "battery1-soc-factor": "sensor.battery_soc",
    "ev1-soc-factor": "sensor.car_soc",
    "grid_import": "sensor.grid_meter",
}


@pytest.mark.parametrize(
    ("key", "state", "attributes", "expected"),
    [
        ("battery1-soc-factor", "55", {"unit_of_measurement": "%"}, 0.55),
        ("battery1-soc-factor", "0.55", {}, 0.55),
        ("battery1-charge-power-w", "2.5", {"unit_of_measurement": "kW"}, 2500.0),
        ("battery1-charge-power-w", "2500", {"unit_of_measurement": "W"}, 2500.0),
        ("battery1-temperature-degc", "77", {"unit_of_measurement": "°F"}, 25.0),
        ("battery1-temperature-degc", "298.15", {"unit_of_measurement": "K"}, 25.0),
        ("grid_import", "1500", {"unit_of_measurement": "Wh"}, 1.5),
        ("grid_import", "2", {"unit_of_measurement": "MWh"}, 2000.0),
        ("ev1-plugged", "on", {}, 1.0),
        ("person-home", "not_home", {}, 0.0),
        ("anything", "unavailable", {}, None),
        ("anything", "unknown", {}, None),
        ("anything", "heating", {}, None),
        ("anything", "nan", {}, None),
        ("battery1-charge-power-w", "inf", {"unit_of_measurement": "W"}, None),
        ("battery1-soc-factor", "55", {}, None),  # a percentage without its unit
        ("battery1-soc-factor", "120", {"unit_of_measurement": "%"}, None),
        ("battery1-soc-factor", "0.5", {"unit_of_measurement": "kWh"}, None),
        ("battery1-charge-power-w", "2.5", {"unit_of_measurement": "kWh"}, None),
        ("grid_import", "1500", {"unit_of_measurement": "W"}, None),
        ("battery1-temperature-degc", "25", {"unit_of_measurement": "%"}, None),
    ],
)
def test_convert_state(
    key: str, state: str, attributes: dict[str, Any], expected: float | None
) -> None:
    """States are converted to the unit of the key."""
    units = MeasurementUnits(energy_meter_keys=frozenset({"grid_import"}))
    value = convert_state(key, State("sensor.x", state, attributes), units)
    if expected is None:
        assert value is None
    else:
        assert value == pytest.approx(expected)


def test_convert_missing_state() -> None:
    """A missing entity has no value."""
    assert convert_state("x", None, MeasurementUnits()) is None


async def _setup(
    hass: HomeAssistant, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Set up an entry with a measurement mapping."""
    hass.states.async_set("sensor.battery_soc", "55", {"unit_of_measurement": "%"})
    hass.states.async_set("sensor.car_soc", "unavailable")
    hass.states.async_set("sensor.grid_meter", "1234", {"unit_of_measurement": "Wh"})
    hass.config_entries.async_update_entry(entry, options={CONF_MEASUREMENTS: MAPPING})
    config = config_with({"measurement/grid_import_emr_keys": ["grid_import"]})
    mock_server(aioclient_mock, bodies={"config": config})
    answer(aioclient_mock, "put", "/v1/measurement/dataframe", "measurement_put")
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()


def _rows(aioclient_mock: AiohttpClientMocker) -> list[dict[str, Any]]:
    """Return the rows sent to the server."""
    rows = []
    for call in requests(aioclient_mock, "put", "/v1/measurement/dataframe"):
        rows.extend(json.loads(call[2])["data"].values())
    return rows


async def _wait(hass: HomeAssistant, freezer: FrozenDateTimeFactory, seconds: float) -> None:
    """Move the time and run what is due."""
    freezer.tick(timedelta(seconds=seconds))
    async_fire_time_changed(hass)
    await hass.async_block_till_done()


async def test_push_on_start_change_and_heartbeat(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """All values are sent after the start, changes after a short delay, all every minute."""
    await _setup(hass, entry, aioclient_mock)
    await _wait(hass, frozen_time, 3)
    assert _rows(aioclient_mock) == [{"battery1-soc-factor": 0.55, "grid_import": 1.234}]

    aioclient_mock.clear_requests()
    answer(aioclient_mock, "put", "/v1/measurement/dataframe", "measurement_put")
    mock_server(aioclient_mock)
    hass.states.async_set("sensor.car_soc", "30", {"unit_of_measurement": "%"})
    hass.states.async_set("sensor.battery_soc", "56", {"unit_of_measurement": "%"})
    await hass.async_block_till_done()
    assert _rows(aioclient_mock) == []
    await _wait(hass, frozen_time, 3)
    assert _rows(aioclient_mock) == [{"battery1-soc-factor": 0.56, "ev1-soc-factor": 0.3}]

    aioclient_mock.clear_requests()
    answer(aioclient_mock, "put", "/v1/measurement/dataframe", "measurement_put")
    mock_server(aioclient_mock)
    await _wait(hass, frozen_time, 60)
    await _wait(hass, frozen_time, 3)
    assert _rows(aioclient_mock) == [
        {"battery1-soc-factor": 0.56, "ev1-soc-factor": 0.3, "grid_import": 1.234}
    ]


async def test_push_before_run(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
) -> None:
    """A run sends the current values first."""
    await _setup(hass, entry, aioclient_mock)
    answer(aioclient_mock, "post", "/v1/energy-management/run", "run")
    await hass.services.async_call(
        "wattwerk", "run_optimization", {"config_entry_id": entry.entry_id}, blocking=True
    )
    order = [
        call[1].path
        for call in aioclient_mock.mock_calls
        if call[1].path in ("/v1/measurement/dataframe", "/v1/energy-management/run")
    ]
    assert order[:2] == ["/v1/measurement/dataframe", "/v1/energy-management/run"]


async def test_push_failure_and_recovery(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
    caplog: pytest.LogCaptureFixture,
) -> None:
    """A failing push is logged once; the next success is logged too."""
    await _setup(hass, entry, aioclient_mock)
    aioclient_mock.clear_requests()
    aioclient_mock.put(f"{BASE_URL}/v1/measurement/dataframe", exc=TimeoutError())
    mock_server(aioclient_mock)
    await _wait(hass, frozen_time, 3)
    await _wait(hass, frozen_time, 61)
    await _wait(hass, frozen_time, 3)
    assert caplog.text.count("Sending measurements to the server failed") == 1
    runtime = entry.runtime_data
    assert runtime.pusher is not None and runtime.pusher.last_sent is None

    aioclient_mock.clear_requests()
    answer(aioclient_mock, "put", "/v1/measurement/dataframe", "measurement_put")
    mock_server(aioclient_mock)
    await _wait(hass, frozen_time, 61)
    await _wait(hass, frozen_time, 3)
    assert "Sending measurements to the server works again" in caplog.text
    assert runtime.pusher.last_values["battery1-soc-factor"] == pytest.approx(0.55)


async def test_push_stops_on_unload(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """Nothing is sent after the entry was unloaded."""
    await _setup(hass, entry, aioclient_mock)
    await hass.config_entries.async_unload(entry.entry_id)
    await hass.async_block_till_done()
    aioclient_mock.clear_requests()
    hass.states.async_set("sensor.battery_soc", "60", {"unit_of_measurement": "%"})
    await _wait(hass, frozen_time, 65)
    assert _rows(aioclient_mock) == []
    assert body("measurement_put") is None


async def test_own_entities_are_not_sent(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    caplog: pytest.LogCaptureFixture,
) -> None:
    """A mapping to a planned value of the same server (set before the check) is skipped."""
    planned = "sensor.house_battery_planned_state_of_charge"
    hass.config_entries.async_update_entry(
        entry, options={CONF_MEASUREMENTS: {"battery1-soc-factor": planned}}
    )
    mock_server(aioclient_mock)
    answer(aioclient_mock, "put", "/v1/measurement/dataframe", "measurement_put")
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()
    assert hass.states.get(planned).state == "55.0"
    pusher = entry.runtime_data.pusher
    assert pusher is not None
    assert await pusher.async_send() == {}
    assert _rows(aioclient_mock) == []
    assert "planned or forecast value" in caplog.text


CHANNELS = MeasurementUnits(
    channels={
        "house": {"quantity": "power", "unit": "W"},
        "heat-pump-w": {"quantity": "power", "unit": "kW"},
        "meter": {"quantity": "cumulative_energy", "unit": "Wh"},
        "slot": {"quantity": "interval_energy", "unit": "kWh"},
        "room": {"quantity": "temperature", "unit": "degC"},
        "someone": {"quantity": "presence", "unit": "1"},
        "typed-soc-factor": {"quantity": "power", "unit": "W"},
    }
)


@pytest.mark.parametrize(
    ("key", "state", "unit", "expected"),
    [
        ("house", "2.5", "kW", 2500.0),
        ("house", "2500", None, 2500.0),
        ("heat-pump-w", "2500", "W", 2.5),  # the channel wins over the key suffix
        ("meter", "1.5", "kWh", 1500.0),
        ("slot", "500", "Wh", 0.5),
        ("room", "77", "°F", 25.0),
        ("someone", "home", None, 1.0),
        ("someone", "0", None, 0.0),
        ("someone", "3", None, None),
        ("someone", "1", "kWh", None),  # presence has no unit
        ("someone", "on", "W", None),
        ("typed-soc-factor", "2.5", "kW", 2500.0),  # a channel wins over the suffix
        ("house", "1e308", "kW", None),  # finite, but not after scaling
        ("grid_import", "1e308", "MWh", None),
        ("house", "2.5", "kWh", None),
        ("meter", "2", "W", None),
    ],
)
def test_convert_with_channels(
    key: str, state: str, unit: str | None, expected: float | None
) -> None:
    """Typed channels of the server set the unit of a key."""
    attributes = {"unit_of_measurement": unit} if unit else {}
    units = MeasurementUnits(
        channels=CHANNELS.channels, energy_meter_keys=frozenset({"grid_import"})
    )
    value = convert_state(key, State("sensor.x", state, attributes), units)
    if expected is None:
        assert value is None
    else:
        assert value == pytest.approx(expected)


def test_units_from_settings() -> None:
    """Channels and meter keys are read from the measurement settings."""
    units = MeasurementUnits.from_settings(
        {
            "channels": {"slot": {"quantity": "interval_energy", "unit": "Wh"}},
            "load_emr_keys": ["m"],
        }
    )
    assert units.is_interval_energy("slot")
    assert not units.is_interval_energy("m")
    assert units.energy_meter_keys == {"m"}
    assert MeasurementUnits.from_settings(None) == MeasurementUnits()


async def test_interval_energy_is_sent_only_on_change(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """The energy of one interval is not sent again by the heartbeat."""
    hass.states.async_set("sensor.house_power", "2.5", {"unit_of_measurement": "kW"})
    hass.states.async_set("sensor.slot_energy", "0.4", {"unit_of_measurement": "kWh"})
    hass.config_entries.async_update_entry(
        entry,
        options={CONF_MEASUREMENTS: {"house": "sensor.house_power", "slot": "sensor.slot_energy"}},
    )
    config = config_with(
        {
            "measurement/channels": {
                "house": {"quantity": "power", "unit": "W"},
                "slot": {"quantity": "interval_energy", "unit": "Wh"},
            }
        }
    )
    mock_server(aioclient_mock, bodies={"config": config})
    answer(aioclient_mock, "put", "/v1/measurement/dataframe", "measurement_put")
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()
    await _wait(hass, frozen_time, 3)
    assert _rows(aioclient_mock) == [{"house": 2500.0}]

    aioclient_mock.clear_requests()
    answer(aioclient_mock, "put", "/v1/measurement/dataframe", "measurement_put")
    mock_server(aioclient_mock, bodies={"config": config})
    hass.states.async_set("sensor.slot_energy", "0.6", {"unit_of_measurement": "kWh"})
    await _wait(hass, frozen_time, 3)
    assert _rows(aioclient_mock) == [{"slot": 600.0}]

    aioclient_mock.clear_requests()
    answer(aioclient_mock, "put", "/v1/measurement/dataframe", "measurement_put")
    mock_server(aioclient_mock, bodies={"config": config})
    await _wait(hass, frozen_time, 60)
    await _wait(hass, frozen_time, 3)
    assert _rows(aioclient_mock) == [{"house": 2500.0}]


async def test_run_stops_when_measurements_fail(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
) -> None:
    """A manual run does not start on old values unless the caller allows it."""
    await _setup(hass, entry, aioclient_mock)
    aioclient_mock.clear_requests()
    mock_server(aioclient_mock)
    aioclient_mock.put(
        f"{BASE_URL}/v1/measurement/dataframe", status=422, json={"title": "Unprocessable"}
    )
    answer(aioclient_mock, "post", "/v1/energy-management/run", "run")
    with pytest.raises(HomeAssistantError) as error:
        await hass.services.async_call(
            "wattwerk", "run_optimization", {"config_entry_id": entry.entry_id}, blocking=True
        )
    assert error.value.translation_key == "measurements_not_sent"
    with pytest.raises(HomeAssistantError):
        await hass.services.async_call(
            "button",
            "press",
            {"entity_id": "button.wattwerk_eos_test_run_optimization_now"},
            blocking=True,
        )
    assert requests(aioclient_mock, "post", "/v1/energy-management/run") == []

    result = await hass.services.async_call(
        "wattwerk",
        "run_optimization",
        {"config_entry_id": entry.entry_id, "use_stale_measurements": True},
        blocking=True,
        return_response=True,
    )
    assert result["plan"]["id"] == body("run")["id"]
    assert _sent_runs(aioclient_mock) == [{}]


def _sent_runs(aioclient_mock: AiohttpClientMocker) -> list[Any]:
    """Return the bodies of the run requests."""
    return [
        json.loads(call[2])
        for call in requests(aioclient_mock, "post", "/v1/energy-management/run")
    ]


SLOT_CONFIG = {
    "measurement/channels": {
        "slot": {"quantity": "interval_energy", "unit": "Wh", "interval_seconds": 900},
        "someone": {"quantity": "presence", "unit": "1"},
        "typed-soc-factor": {"quantity": "power", "unit": "W"},
    }
}


async def _setup_slot(
    hass: HomeAssistant,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    mapping: dict[str, str],
    *,
    put_status: int = 200,
) -> None:
    """Set up an entry with typed channels and the given mapping."""
    hass.config_entries.async_update_entry(entry, options={CONF_MEASUREMENTS: mapping})
    if put_status == 200:
        answer(aioclient_mock, "put", "/v1/measurement/dataframe", "measurement_put")
    else:
        aioclient_mock.put(
            f"{BASE_URL}/v1/measurement/dataframe", status=put_status, json={"title": "Busy"}
        )
    answer(aioclient_mock, "post", "/v1/energy-management/run", "run")
    mock_server(aioclient_mock, bodies={"config": config_with(SLOT_CONFIG)})
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()


async def test_delivery_sensor_tracks_adapter_conflicts(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    caplog: pytest.LogCaptureFixture,
) -> None:
    """Conflicting senders become visible and clear without reloading the integration."""
    await _setup_slot(hass, entry, aioclient_mock, {"slot": "sensor.slot"})
    (sensor,) = [
        state.entity_id
        for state in hass.states.async_all("sensor")
        if "sender_conflicts" in state.attributes
    ]
    assert hass.states.get(sensor).attributes["sender_conflicts"] == 0
    config = entry.runtime_data.config
    original = config.data
    conflict = ConfigData(
        config_with(
            {
                **SLOT_CONFIG,
                "adapter/provider": ["HomeAssistant"],
                "adapter/homeassistant/device_measurement_entity_ids": {"slot": "sensor.other"},
            }
        )
    )
    config.async_set_updated_data(conflict)
    config.async_set_updated_data(conflict)
    assert hass.states.get(sensor).attributes["sender_conflicts"] == 1
    assert caplog.text.count("two senders") == 1
    config.async_set_updated_data(original)
    assert hass.states.get(sensor).attributes["sender_conflicts"] == 0


def _timed_rows(aioclient_mock: AiohttpClientMocker) -> list[tuple[str, dict[str, Any]]]:
    """Return the rows sent to the server with their times."""
    rows = []
    for call in requests(aioclient_mock, "put", "/v1/measurement/dataframe"):
        rows.extend(json.loads(call[2])["data"].items())
    return rows


async def test_interval_reading_is_sent_once(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """A manual run, a heartbeat or a change of attributes does not send a reading again."""
    hass.states.async_set("sensor.slot", "0.4", {"unit_of_measurement": "kWh"})
    await _setup_slot(hass, entry, aioclient_mock, {"slot": "sensor.slot"})
    hass.states.async_set("sensor.slot", "0.6", {"unit_of_measurement": "kWh"})
    changed = hass.states.get("sensor.slot").last_changed
    await _wait(hass, frozen_time, 3)
    await _wait(hass, frozen_time, 10)
    await hass.services.async_call(
        "wattwerk", "run_optimization", {"config_entry_id": entry.entry_id}, blocking=True
    )
    hass.states.async_set(
        "sensor.slot", "0.6", {"unit_of_measurement": "kWh", "friendly_name": "Slot"}
    )
    await _wait(hass, frozen_time, 3)
    await _wait(hass, frozen_time, 60)
    await _wait(hass, frozen_time, 3)
    assert _timed_rows(aioclient_mock) == [(changed.isoformat(), {"slot": 600.0})]

    # The same energy in the next interval is a new reading.
    hass.states.async_set("sensor.slot", "0.6", {"unit_of_measurement": "kWh"}, force_update=True)
    await _wait(hass, frozen_time, 3)
    assert [row for _, row in _timed_rows(aioclient_mock)] == [{"slot": 600.0}] * 2


async def test_failed_interval_reading_is_sent_later_with_its_time(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    frozen_time: FrozenDateTimeFactory,
) -> None:
    """A reading the server did not take is tried again, still with the time it had."""
    hass.states.async_set("sensor.slot", "0.4", {"unit_of_measurement": "kWh"})
    await _setup_slot(hass, entry, aioclient_mock, {"slot": "sensor.slot"}, put_status=503)
    hass.states.async_set("sensor.slot", "0.6", {"unit_of_measurement": "kWh"})
    changed = hass.states.get("sensor.slot").last_changed
    await _wait(hass, frozen_time, 3)
    assert len(_timed_rows(aioclient_mock)) == 1
    assert entry.runtime_data.pusher.delivery["pending"] == 1
    assert entry.runtime_data.pusher.delivery["failing"]

    aioclient_mock.clear_requests()
    answer(aioclient_mock, "put", "/v1/measurement/dataframe", "measurement_put")
    mock_server(aioclient_mock, bodies={"config": config_with(SLOT_CONFIG)})
    await _wait(hass, frozen_time, 60)
    await _wait(hass, frozen_time, 3)
    assert _timed_rows(aioclient_mock) == [(changed.isoformat(), {"slot": 600.0})]
    assert entry.runtime_data.pusher.delivery["pending"] == 0
    assert not entry.runtime_data.pusher.delivery["failing"]
    await _wait(hass, frozen_time, 60)
    await _wait(hass, frozen_time, 3)
    assert len(_timed_rows(aioclient_mock)) == 1


async def test_unusable_value_leaves_the_rest_of_the_batch(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    caplog: pytest.LogCaptureFixture,
) -> None:
    """A value that cannot be converted is left out with a warning naming its key."""
    hass.states.async_set("sensor.power", "1e308", {"unit_of_measurement": "kW"})
    hass.states.async_set("sensor.soc", "61", {"unit_of_measurement": "%"})
    await _setup_slot(
        hass,
        entry,
        aioclient_mock,
        {"typed-soc-factor": "sensor.power", "battery1-soc-factor": "sensor.soc"},
    )
    sent = await entry.runtime_data.pusher.async_send(raise_errors=True)
    assert sent == {"battery1-soc-factor": 0.61}
    assert _rows(aioclient_mock) == [{"battery1-soc-factor": 0.61}]
    assert "cannot be sent as measurement typed-soc-factor" in caplog.text


async def test_action_and_mapping_validate_alike(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
) -> None:
    """The action checks a value as a mapped state is checked: the channel first."""
    hass.states.async_set("sensor.power", "2.5", {"unit_of_measurement": "kW"})
    await _setup_slot(hass, entry, aioclient_mock, {"typed-soc-factor": "sensor.power"})
    aioclient_mock.clear_requests()
    answer(aioclient_mock, "put", "/v1/measurement/dataframe", "measurement_put")
    aioclient_mock.get(
        f"{BASE_URL}/v1/measurement/keys", json=["someone", "typed-soc-factor", "slot"]
    )
    for value in (3, 0.5):
        with pytest.raises(ServiceValidationError) as error:
            await hass.services.async_call(
                "wattwerk",
                "set_measurement",
                {"config_entry_id": entry.entry_id, "key": "someone", "value": value},
                blocking=True,
            )
        assert error.value.translation_key == "invalid_measurement_value"
    for key, value in (("someone", 1), ("typed-soc-factor", 2500)):
        await hass.services.async_call(
            "wattwerk",
            "set_measurement",
            {"config_entry_id": entry.entry_id, "key": key, "value": value},
            blocking=True,
            return_response=True,
        )
    assert _rows(aioclient_mock) == [{"someone": 1.0}, {"typed-soc-factor": 2500.0}]
