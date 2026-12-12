"""Tests of the REST client."""

from __future__ import annotations

from datetime import UTC, datetime
import json

import aiohttp
import pytest
from pytest_homeassistant_custom_component.test_util.aiohttp import AiohttpClientMocker

from custom_components.wattwerk.api import (
    WattwerkApiError,
    WattwerkClient,
    WattwerkConnectionError,
    WattwerkNotFoundError,
    _config_path,
)
from homeassistant.core import HomeAssistant
from homeassistant.helpers.aiohttp_client import async_get_clientsession

from .conftest import BASE_URL, answer, body, requests


@pytest.fixture
async def client(hass: HomeAssistant, aioclient_mock: AiohttpClientMocker) -> WattwerkClient:
    """Return a client of the mocked server."""
    return WattwerkClient(async_get_clientsession(hass), BASE_URL + "/")


async def test_health(client: WattwerkClient, aioclient_mock: AiohttpClientMocker) -> None:
    """The health answer is returned as recorded; the trailing slash is dropped."""
    answer(aioclient_mock, "get", "/v1/health", "health")
    assert await client.get_health() == body("health")
    assert client.base_url == BASE_URL


async def test_problem_document(
    client: WattwerkClient, aioclient_mock: AiohttpClientMocker
) -> None:
    """A refused value raises an API error with the detail of the server."""
    answer(
        aioclient_mock,
        "put",
        "/v1/config/devices/batteries/battery1/min_soc_percentage",
        "config_put_invalid",
    )
    with pytest.raises(WattwerkApiError) as err:
        await client.set_config_value("devices/batteries/battery1/min_soc_percentage", 150)
    assert err.value.status == 400
    assert "less than or equal to 100" in err.value.detail
    sent = requests(
        aioclient_mock, "put", "/v1/config/devices/batteries/battery1/min_soc_percentage"
    )
    assert json.loads(sent[0][2]) == 150


async def test_not_found(client: WattwerkClient, aioclient_mock: AiohttpClientMocker) -> None:
    """HTTP 404 raises the not-found error."""
    answer(aioclient_mock, "get", "/v1/config/devices/batteries/nope", "config_value_unknown")
    with pytest.raises(WattwerkNotFoundError):
        await client.get_config_value("/devices/batteries/nope/")


async def test_server_error(client: WattwerkClient, aioclient_mock: AiohttpClientMocker) -> None:
    """HTTP 5xx is treated like an unreachable server."""
    answer(aioclient_mock, "put", "/v1/config/revert", "config_revert_unknown")
    with pytest.raises(WattwerkConnectionError, match="500"):
        await client.revert_config("nope")


@pytest.mark.parametrize("exc", [aiohttp.ClientError("boom"), TimeoutError()])
async def test_network_errors(
    client: WattwerkClient, aioclient_mock: AiohttpClientMocker, exc: Exception
) -> None:
    """Network errors and time-outs raise the connection error."""
    aioclient_mock.get(f"{BASE_URL}/v1/health", exc=exc)
    with pytest.raises(WattwerkConnectionError):
        await client.get_health()


async def test_invalid_json(client: WattwerkClient, aioclient_mock: AiohttpClientMocker) -> None:
    """An answer that is not JSON raises the connection error."""
    aioclient_mock.get(f"{BASE_URL}/v1/health", text="<html>")
    with pytest.raises(WattwerkConnectionError, match="not JSON"):
        await client.get_health()


async def test_error_without_problem_document(
    client: WattwerkClient, aioclient_mock: AiohttpClientMocker
) -> None:
    """An error answer without problem document keeps its text as detail."""
    aioclient_mock.get(f"{BASE_URL}/v1/health", status=403, text="Forbidden by proxy")
    with pytest.raises(WattwerkApiError) as err:
        await client.get_health()
    assert err.value.detail == "Forbidden by proxy"
    assert str(err.value) == "403 Error: Forbidden by proxy"


async def test_set_none(client: WattwerkClient, aioclient_mock: AiohttpClientMocker) -> None:
    """None is sent as JSON null; parts of the path are quoted."""
    aioclient_mock.put(f"{BASE_URL}/v1/config/a%20b/c", json={})
    await client.set_config_value("a b/c", None)
    assert aioclient_mock.mock_calls[0][2] == "null"


def test_empty_path() -> None:
    """An empty path is refused before any request."""
    with pytest.raises(ValueError):
        _config_path(" / ")


async def test_dataframe_and_measurements(
    client: WattwerkClient, aioclient_mock: AiohttpClientMocker
) -> None:
    """Forecast keys are repeated in the query; measurements go as one data frame."""
    answer(aioclient_mock, "get", "/v1/prediction/dataframe", "prediction_dataframe")
    answer(aioclient_mock, "put", "/v1/measurement/dataframe", "measurement_put")
    start = datetime(2026, 12, 12, 19, tzinfo=UTC)
    frame = await client.get_prediction_dataframe(["a", "b"], start=start, end=start)
    assert frame["data"]
    query = aioclient_mock.mock_calls[0][1].query
    assert query.getall("keys") == ["a", "b"]
    assert query["start_datetime"] == start.isoformat()
    await client.put_measurements(start, {"battery1-soc-factor": 0.5})
    sent = json.loads(aioclient_mock.mock_calls[1][2])
    assert sent["data"] == {start.isoformat(): {"battery1-soc-factor": 0.5}}
    with pytest.raises(ValueError):
        await client.put_measurements(start, {"battery1-soc-factor": float("nan")})
    assert len(aioclient_mock.mock_calls) == 2


async def test_other_operations(
    client: WattwerkClient, aioclient_mock: AiohttpClientMocker
) -> None:
    """The remaining operations reach their paths and decode the answers."""
    answer(aioclient_mock, "get", "/v1/prediction/series", "prediction_series_pv")
    answer(aioclient_mock, "get", "/v1/measurement/keys", "measurement_keys")
    answer(aioclient_mock, "post", "/v1/prediction/update", "prediction_update")
    answer(aioclient_mock, "get", "/v1/logging/log", "log_provider_failing")
    answer(aioclient_mock, "post", "/v1/thermal/absences/back", "absence_end")
    start = datetime(2026, 12, 12, 19, tzinfo=UTC)
    series = await client.get_prediction_series(
        "pvforecast_ac_power", start=start, end=start, interval="1 hour"
    )
    assert series["data"]
    assert "battery1-soc-factor" in await client.get_measurement_keys()
    assert await client.update_predictions(force=True) is None
    assert len(await client.get_log_tail()) == len(body("log_provider_failing"))
    assert "ended" in await client.end_absence()
    update = requests(aioclient_mock, "post", "/v1/prediction/update")[0]
    assert update[1].query["force_update"] == "true"
