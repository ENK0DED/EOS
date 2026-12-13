"""Tests of the config flow, the reconfiguration and the options."""

from __future__ import annotations

from collections.abc import Generator
from unittest.mock import patch

import pytest
from pytest_homeassistant_custom_component.common import MockConfigEntry
from pytest_homeassistant_custom_component.test_util.aiohttp import AiohttpClientMocker

from custom_components.wattwerk.const import (
    CONF_INSTANT_UPDATES,
    CONF_MEASUREMENTS,
    CONF_SCAN_INTERVAL,
    CONF_VERIFY_SSL,
    CONF_WEBHOOK_ID,
    DOMAIN,
)
from homeassistant.config_entries import SOURCE_USER
from homeassistant.const import CONF_URL
from homeassistant.core import HomeAssistant
from homeassistant.data_entry_flow import FlowResultType, InvalidData

from .conftest import BASE_URL, answer, mock_server

USER_INPUT = {CONF_URL: "eos.test:8503/", CONF_VERIFY_SSL: True}


@pytest.fixture
def no_setup() -> Generator[None]:
    """Do not set up the entry that a flow creates or reloads."""
    with patch("custom_components.wattwerk.async_setup_entry", return_value=True):
        yield


@pytest.mark.usefixtures("no_setup")
class TestUserFlow:
    """Check user setup, validation, recovery and duplicates."""

    async def test_user_flow(
        self, hass: HomeAssistant, aioclient_mock: AiohttpClientMocker
    ) -> None:
        """A reachable server is added with a normalized URL."""
        answer(aioclient_mock, "get", "/v1/health", "health")
        result = await hass.config_entries.flow.async_init(DOMAIN, context={"source": SOURCE_USER})
        assert result["type"] is FlowResultType.FORM
        assert result["step_id"] == "user"
        result = await hass.config_entries.flow.async_configure(result["flow_id"], USER_INPUT)
        assert result["type"] is FlowResultType.CREATE_ENTRY
        assert result["title"] == "Wattwerk (eos.test)"
        assert result["data"] == {CONF_URL: BASE_URL, CONF_VERIFY_SSL: True}

    @pytest.mark.parametrize(
        ("mock_kwargs", "error"),
        [
            ({"status": 500, "json": {"title": "Internal Server Error"}}, "cannot_connect"),
            ({"json": {"status": "starting"}}, "invalid_server"),
            ({"json": ["not", "a", "dict"]}, "invalid_server"),
        ],
    )
    async def test_user_flow_errors(
        self,
        hass: HomeAssistant,
        aioclient_mock: AiohttpClientMocker,
        mock_kwargs: dict,
        error: str,
    ) -> None:
        """Errors are shown in the form; the flow recovers on the next try."""
        aioclient_mock.get(f"{BASE_URL}/v1/health", **mock_kwargs)
        result = await hass.config_entries.flow.async_init(DOMAIN, context={"source": SOURCE_USER})
        result = await hass.config_entries.flow.async_configure(result["flow_id"], USER_INPUT)
        assert result["type"] is FlowResultType.FORM
        assert result["errors"] == {"base": error}
        aioclient_mock.clear_requests()
        answer(aioclient_mock, "get", "/v1/health", "health")
        result = await hass.config_entries.flow.async_configure(result["flow_id"], USER_INPUT)
        assert result["type"] is FlowResultType.CREATE_ENTRY

    async def test_local_app_default(self, hass: HomeAssistant) -> None:
        """Offer the local app's internal URL on supervised installations."""
        with patch("custom_components.wattwerk.config_flow.is_hassio", return_value=True):
            result = await hass.config_entries.flow.async_init(
                DOMAIN, context={"source": SOURCE_USER}
            )
        assert result["data_schema"]({})[CONF_URL] == "http://local-wattwerk:8503"

    @pytest.mark.parametrize(
        "url",
        [
            "ftp://",
            "http://[",
            "http://eos.test:65536",
            "https://ha.test/api/hassio_ingress/example/",
        ],
    )
    async def test_user_flow_invalid_url(self, hass: HomeAssistant, url: str) -> None:
        """Reject malformed addresses and temporary ingress links before sending requests."""
        result = await hass.config_entries.flow.async_init(DOMAIN, context={"source": SOURCE_USER})
        result = await hass.config_entries.flow.async_configure(
            result["flow_id"], {CONF_URL: url, CONF_VERIFY_SSL: True}
        )
        assert result["errors"] == {CONF_URL: "invalid_url"}

    async def test_user_flow_unexpected_error(self, hass: HomeAssistant) -> None:
        """An unexpected error is reported as unknown."""
        with patch(
            "custom_components.wattwerk.config_flow.validate_server", side_effect=RuntimeError
        ):
            result = await hass.config_entries.flow.async_init(
                DOMAIN, context={"source": SOURCE_USER}
            )
            result = await hass.config_entries.flow.async_configure(result["flow_id"], USER_INPUT)
        assert result["errors"] == {"base": "unknown"}

    async def test_user_flow_duplicate(
        self, hass: HomeAssistant, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
    ) -> None:
        """The same server cannot be added twice."""
        answer(aioclient_mock, "get", "/v1/health", "health")
        result = await hass.config_entries.flow.async_init(DOMAIN, context={"source": SOURCE_USER})
        result = await hass.config_entries.flow.async_configure(result["flow_id"], USER_INPUT)
        assert result["type"] is FlowResultType.ABORT
        assert result["reason"] == "already_configured"


@pytest.mark.usefixtures("no_setup")
async def test_reconfigure(
    hass: HomeAssistant, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """The URL of an entry can be changed after a successful test."""
    aioclient_mock.get("http://new.test:8503/v1/health", exc=TimeoutError())
    result = await entry.start_reconfigure_flow(hass)
    assert result["step_id"] == "reconfigure"
    new_input = {CONF_URL: "http://new.test:8503", CONF_VERIFY_SSL: False}
    result = await hass.config_entries.flow.async_configure(result["flow_id"], new_input)
    assert result["errors"] == {"base": "cannot_connect"}
    aioclient_mock.clear_requests()
    aioclient_mock.get("http://new.test:8503/v1/health", json={"status": "alive"})
    result = await hass.config_entries.flow.async_configure(result["flow_id"], new_input)
    assert result["type"] is FlowResultType.ABORT
    assert result["reason"] == "reconfigure_successful"
    assert entry.data == new_input


@pytest.mark.usefixtures("no_setup")
async def test_reconfigure_to_existing(
    hass: HomeAssistant, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Reconfiguring to the URL of another entry aborts."""
    other = MockConfigEntry(
        domain=DOMAIN, data={CONF_URL: "http://other.test:8503", CONF_VERIFY_SSL: True}
    )
    other.add_to_hass(hass)
    aioclient_mock.get("http://other.test:8503/v1/health", json={"status": "alive"})
    result = await entry.start_reconfigure_flow(hass)
    result = await hass.config_entries.flow.async_configure(
        result["flow_id"], {CONF_URL: "http://other.test:8503", CONF_VERIFY_SSL: True}
    )
    assert result["reason"] == "already_configured"


@pytest.mark.usefixtures("no_setup")
async def test_options_updates(hass: HomeAssistant, entry: MockConfigEntry) -> None:
    """The polling interval is stored; instant updates get a webhook id once."""
    result = await hass.config_entries.options.async_init(entry.entry_id)
    assert result["type"] is FlowResultType.MENU
    result = await hass.config_entries.options.async_configure(
        result["flow_id"], {"next_step_id": "updates"}
    )
    assert result["step_id"] == "updates"
    result = await hass.config_entries.options.async_configure(
        result["flow_id"], {CONF_SCAN_INTERVAL: 60, CONF_INSTANT_UPDATES: True}
    )
    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert entry.options[CONF_SCAN_INTERVAL] == 60
    webhook_id = entry.options[CONF_WEBHOOK_ID]
    assert webhook_id
    result = await hass.config_entries.options.async_init(entry.entry_id)
    result = await hass.config_entries.options.async_configure(
        result["flow_id"], {"next_step_id": "updates"}
    )
    result = await hass.config_entries.options.async_configure(
        result["flow_id"], {CONF_SCAN_INTERVAL: 30, CONF_INSTANT_UPDATES: False}
    )
    assert entry.options[CONF_INSTANT_UPDATES] is False
    assert entry.options[CONF_WEBHOOK_ID] == webhook_id


async def test_options_measurements_not_loaded(hass: HomeAssistant, entry: MockConfigEntry) -> None:
    """Without a loaded entry the measurements cannot be listed."""
    result = await hass.config_entries.options.async_init(entry.entry_id)
    result = await hass.config_entries.options.async_configure(
        result["flow_id"], {"next_step_id": "measurements"}
    )
    assert result["errors"] == {"base": "not_loaded"}


async def test_options_measurements(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """Measurement keys of the server are offered; chosen entities are stored."""
    mock_server(aioclient_mock)
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()
    hass.states.async_set("sensor.battery_soc", "55", {"unit_of_measurement": "%"})

    result = await hass.config_entries.options.async_init(entry.entry_id)
    result = await hass.config_entries.options.async_configure(
        result["flow_id"], {"next_step_id": "measurements"}
    )
    assert result["step_id"] == "measurements"
    keys = [str(key) for key in result["data_schema"].schema]
    assert "battery1-soc-factor" in keys
    assert "date_time" not in keys
    result = await hass.config_entries.options.async_configure(
        result["flow_id"], {"battery1-soc-factor": "sensor.battery_soc"}
    )
    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert entry.options[CONF_MEASUREMENTS] == {"battery1-soc-factor": "sensor.battery_soc"}
    await hass.async_block_till_done()


async def test_options_measurements_cannot_connect(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A server that does not answer is reported; mapped keys stay visible."""
    hass.config_entries.async_update_entry(
        entry, options={CONF_MEASUREMENTS: {"old-key": "sensor.x"}}
    )
    mock_server(aioclient_mock, measurement_keys="config_revert_unknown")
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()
    result = await hass.config_entries.options.async_init(entry.entry_id)
    result = await hass.config_entries.options.async_configure(
        result["flow_id"], {"next_step_id": "measurements"}
    )
    assert result["errors"] == {"base": "cannot_connect"}
    assert [str(key) for key in result["data_schema"].schema] == ["old-key"]


async def test_options_measurements_refuse_own_entities(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, aioclient_mock: AiohttpClientMocker
) -> None:
    """A planned value of the same server cannot become one of its measurements."""
    mock_server(aioclient_mock)
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()
    planned = "sensor.house_battery_planned_state_of_charge"

    result = await hass.config_entries.options.async_init(entry.entry_id)
    result = await hass.config_entries.options.async_configure(
        result["flow_id"], {"next_step_id": "measurements"}
    )
    field = next(
        value for key, value in result["data_schema"].schema.items() if key == "battery1-soc-factor"
    )
    assert planned in field.config["exclude_entities"]
    with pytest.raises(InvalidData):
        await hass.config_entries.options.async_configure(
            result["flow_id"], {"battery1-soc-factor": planned}
        )
    assert CONF_MEASUREMENTS not in entry.options
