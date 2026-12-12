"""Tests of the diagnostics."""

from __future__ import annotations

import json

from pytest_homeassistant_custom_component.common import MockConfigEntry
from pytest_homeassistant_custom_component.components.diagnostics import (
    get_diagnostics_for_config_entry,
)
from pytest_homeassistant_custom_component.test_util.aiohttp import AiohttpClientMocker
from pytest_homeassistant_custom_component.typing import ClientSessionGenerator

from custom_components.wattwerk.const import CONF_MEASUREMENTS, CONF_WEBHOOK_ID
from homeassistant.core import HomeAssistant
from homeassistant.setup import async_setup_component

from .conftest import answer, body, config_with, mock_server

PRIVATE = {
    "load/loadimport/import_file_path": "/home/mock-person/private/load.json",
    "eosdash/plan/device_alias": {"battery1": "Mock Person's battery"},
    "general/latitude": 52.1234,
    "ems/notify_url": "http://ha.mock-person.example/api/webhook/secret-hook",
}


async def test_diagnostics(
    hass: HomeAssistant,
    berlin: None,
    entry: MockConfigEntry,
    aioclient_mock: AiohttpClientMocker,
    hass_client: ClientSessionGenerator,
) -> None:
    """The diagnostics hold status and counts, nothing personal."""
    hass.states.async_set("device_tracker.mock_person", "home")
    hass.states.async_set("sensor.mock_person_soc", "61.25", {"unit_of_measurement": "%"})
    hass.config_entries.async_update_entry(
        entry,
        options={
            CONF_WEBHOOK_ID: "secret-hook",
            CONF_MEASUREMENTS: {
                "battery1-soc-factor": "sensor.mock_person_soc",
                "someone-home": "device_tracker.mock_person",
            },
        },
    )
    mock_server(aioclient_mock, bodies={"config": config_with(PRIVATE)})
    answer(aioclient_mock, "put", "/v1/measurement/dataframe", "measurement_put")
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()
    assert await async_setup_component(hass, "diagnostics", {})
    sent = await entry.runtime_data.pusher.async_send(raise_errors=True)
    assert sent == {"battery1-soc-factor": 0.6125, "someone-home": 1.0}

    diagnostics = await get_diagnostics_for_config_entry(hass, hass_client, entry)
    assert diagnostics["entry"]["has_webhook"] is True
    assert diagnostics["entry"]["mapped_measurements"] == 2
    assert diagnostics["server"]["status"] == "alive"
    assert diagnostics["plan_coordinator"]["last_update_success"] is True
    assert diagnostics["plan"]["generated_at"] == body("plan")["generated_at"]
    assert diagnostics["plan"]["instructions"] == len(body("plan")["instructions"])
    assert diagnostics["config"]["devices"]["battery"] == 1
    assert diagnostics["config"]["settings"]["ems/mode"] == "OPTIMIZATION"
    assert diagnostics["config"]["backups"] == 1
    assert diagnostics["measurements"]["mapped"] == 2
    assert diagnostics["measurements"]["values_sent"] == 2

    text = json.dumps(diagnostics)
    for private in (
        "eos.test",
        "secret-hook",
        "mock-person",
        "Mock Person",
        "52.1234",
        "device_tracker",
        "battery1",
        "someone-home",
        "0.6125",
        "loadforecast_power_w",
        body("health")["pid"].__str__(),
    ):
        assert private not in text, private
