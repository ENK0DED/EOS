"""Tests of the diagnostics."""

from __future__ import annotations

import json

from pytest_homeassistant_custom_component.common import MockConfigEntry
from pytest_homeassistant_custom_component.components.diagnostics import (
    get_diagnostics_for_config_entry,
)
from pytest_homeassistant_custom_component.typing import ClientSessionGenerator

from custom_components.wattwerk.const import CONF_WEBHOOK_ID
from homeassistant.core import HomeAssistant
from homeassistant.setup import async_setup_component

from .conftest import body


async def test_diagnostics(
    hass: HomeAssistant, loaded: MockConfigEntry, hass_client: ClientSessionGenerator
) -> None:
    """The diagnostics hold the state of the server without addresses or secrets."""
    hass.config_entries.async_update_entry(
        loaded, options={**loaded.options, CONF_WEBHOOK_ID: "secret-hook"}
    )
    await hass.async_block_till_done()
    assert await async_setup_component(hass, "diagnostics", {})
    diagnostics = await get_diagnostics_for_config_entry(hass, hass_client, loaded)
    assert diagnostics["entry"]["data"]["url"] == "**REDACTED**"
    assert diagnostics["entry"]["options"][CONF_WEBHOOK_ID] == "**REDACTED**"
    assert diagnostics["health"]["status"] == "alive"
    assert diagnostics["plan_coordinator"]["last_update_success"] is True
    assert diagnostics["plan"]["id"] == body("plan")["id"]
    assert "solution" not in diagnostics["solution_summary"]
    assert diagnostics["config_backups"] == ["20261212184915"]
    assert diagnostics["config"]["general"]["latitude"] == "**REDACTED**"
    assert diagnostics["measurements"] is None
    text = json.dumps(diagnostics)
    assert "eos.test" not in text
    assert "secret-hook" not in text
