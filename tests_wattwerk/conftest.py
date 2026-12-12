"""Fixtures of the tests of the Wattwerk integration.

The server is mocked at the HTTP level with answers recorded from the Python server of
Akkudoktor-EOS (``fixtures/``, written by ``record_fixtures.py``). Time is frozen inside
the first slot of the recorded plan.
"""

from __future__ import annotations

from collections.abc import Generator
import copy
import json
from pathlib import Path
from typing import Any

from freezegun.api import FrozenDateTimeFactory
import pytest
from pytest_homeassistant_custom_component.common import MockConfigEntry
from pytest_homeassistant_custom_component.test_util.aiohttp import AiohttpClientMocker

from custom_components.wattwerk.const import CONF_VERIFY_SSL, DOMAIN
from homeassistant.const import CONF_URL
from homeassistant.core import HomeAssistant

FIXTURES = Path(__file__).parent / "fixtures"
BASE_URL = "http://eos.test:8503"
#: Inside the first slot of the recorded plan (20:00 to 21:00 local time, Europe/Berlin).
NOW = "2026-12-12T19:30:00+00:00"


def load(name: str) -> tuple[int, Any]:
    """Return status and body of a recorded answer.

    Args:
        name: File name without ``.json``.
    """
    recording = json.loads((FIXTURES / f"{name}.json").read_text(encoding="utf-8"))
    return recording["status"], recording["body"]


def body(name: str) -> Any:
    """Return the body of a recorded answer.

    Args:
        name: File name without ``.json``.
    """
    return load(name)[1]


def answer(
    aioclient_mock: AiohttpClientMocker, method: str, path: str, name: str, **kwargs: Any
) -> None:
    """Register a recorded answer.

    Args:
        aioclient_mock: The HTTP mocker.
        method: HTTP method.
        path: Path, optionally with a query that the request must contain.
        name: Fixture name.
        **kwargs: Further arguments of the mocker.
    """
    status, content = load(name)
    aioclient_mock.request(method, BASE_URL + path, status=status, json=content, **kwargs)


def mock_server(
    aioclient_mock: AiohttpClientMocker,
    bodies: dict[str, Any] | None = None,
    **overrides: str,
) -> None:
    """Register the answers of a healthy server.

    Args:
        aioclient_mock: The HTTP mocker.
        bodies: Bodies (status 200) that replace the default answer, by key of ``ROUTES``.
        **overrides: Fixture names that replace the default answer, by key of ``ROUTES``.
    """
    for key, (method, path, name) in ROUTES.items():
        if bodies and key in bodies:
            aioclient_mock.request(method, BASE_URL + path, json=bodies[key])
        else:
            answer(aioclient_mock, method, path, overrides.get(key, name))


def config_with(changes: dict[str, Any]) -> dict[str, Any]:
    """Return the recorded configuration with some values changed.

    Args:
        changes: New values by ``/``-separated path.
    """
    config = copy.deepcopy(body("config"))
    for path, value in changes.items():
        *parents, last = path.split("/")
        node = config
        for part in parents:
            node = node.setdefault(part, {})
        node[last] = value
    return config


def thermal_plans() -> list[dict[str, Any]]:
    """Return a synthetic thermal plan for zone ``living`` of ``heater1``.

    The recorded server has no thermal zone, so its thermal plan list is empty. This plan
    follows the ``ThermalPlan`` schema of ``openapi.json``: heating is allowed until
    21:00 local time at 21 °C, then barred.
    """
    return [
        {
            "zone_id": "living",
            "plan_id": "thermal-1",
            "source": "synthetic",
            "revision": 1,
            "basis_control_revision": 0,
            "issued_at": "2026-12-12T19:10:23Z",
            "valid_until": "2026-12-13T19:00:00Z",
            "intervals": [
                {
                    "start_datetime": "2026-12-12T19:00:00Z",
                    "end_datetime": "2026-12-12T20:00:00Z",
                    "min_temperature_c": 19.0,
                    "target_temperature_c": 21.0,
                    "max_temperature_c": 23.0,
                    "heating_allowed": True,
                },
                {
                    "start_datetime": "2026-12-12T20:00:00Z",
                    "end_datetime": "2026-12-13T19:00:00Z",
                    "min_temperature_c": 17.0,
                    "target_temperature_c": 18.5,
                    "max_temperature_c": 23.0,
                    "heating_allowed": False,
                },
            ],
            "defrost_flags": [],
        }
    ]


#: Default answers by key: method, path and fixture name.
ROUTES: dict[str, tuple[str, str, str]] = {
    "health": ("get", "/v1/health", "health"),
    "config_backups": ("get", "/v1/config/backup", "config_backups"),
    "config": ("get", "/v1/config", "config"),
    "plan": ("get", "/v1/energy-management/plan", "plan"),
    "details": (
        "get",
        "/v1/energy-management/optimization/solution/OHMRAKEL42",
        "optimizer_details",
    ),
    "solution": ("get", "/v1/energy-management/optimization/solution", "solution"),
    "thermal_plan": ("get", "/v1/energy-management/thermal-plan", "thermal_plan"),
    "dataframe": ("get", "/v1/prediction/dataframe", "prediction_dataframe"),
    "series": ("get", "/v1/prediction/series", "prediction_series_pv"),
    "log": ("get", "/v1/logging/log", "log_provider_failing"),
    "measurement_keys": ("get", "/v1/measurement/keys", "measurement_keys"),
}


@pytest.fixture(autouse=True)
def auto_enable_custom_integrations(enable_custom_integrations: None) -> None:
    """Allow loading the integration from ``custom_components``."""


@pytest.fixture(autouse=True)
def frozen_time(freezer: FrozenDateTimeFactory) -> FrozenDateTimeFactory:
    """Freeze the time inside the first slot of the recorded plan."""
    freezer.move_to(NOW)
    return freezer


@pytest.fixture
async def berlin(hass: HomeAssistant) -> None:
    """Use the time zone of the recordings."""
    await hass.config.async_set_time_zone("Europe/Berlin")
    hass.config.currency = "EUR"


@pytest.fixture
def entry(hass: HomeAssistant) -> MockConfigEntry:
    """Return a config entry of the mocked server, added to Home Assistant."""
    config_entry = MockConfigEntry(
        domain=DOMAIN,
        title="Wattwerk (eos.test)",
        data={CONF_URL: BASE_URL, CONF_VERIFY_SSL: True},
        entry_id="01JTESTENTRY",
    )
    config_entry.add_to_hass(hass)
    return config_entry


@pytest.fixture
def server(aioclient_mock: AiohttpClientMocker) -> Generator[AiohttpClientMocker]:
    """Mock a healthy server."""
    mock_server(aioclient_mock)
    yield aioclient_mock


@pytest.fixture
async def loaded(
    hass: HomeAssistant, berlin: None, entry: MockConfigEntry, server: AiohttpClientMocker
) -> MockConfigEntry:
    """Set up the integration against the mocked server."""
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()
    return entry


def requests(aioclient_mock: AiohttpClientMocker, method: str, path: str) -> list[tuple[Any, ...]]:
    """Return the requests sent to a path.

    Args:
        aioclient_mock: The HTTP mocker.
        method: HTTP method.
        path: Path without query.
    """
    return [
        call
        for call in aioclient_mock.mock_calls
        if call[0].lower() == method.lower() and call[1].path == path
    ]
