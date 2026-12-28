"""Opt-in HA Core acceptance test against the real Wattwerk executable."""

from __future__ import annotations

from collections.abc import Iterator
import json
import os
from pathlib import Path
import subprocess
from typing import Any

import pytest

from custom_components.wattwerk.const import CONF_VERIFY_SSL, DOMAIN
from homeassistant.config_entries import SOURCE_USER, ConfigEntryState
from homeassistant.const import CONF_URL
from homeassistant.core import HomeAssistant
from homeassistant.data_entry_flow import FlowResultType
from rust.packaging.smoke import free_port, ready


@pytest.fixture(autouse=True)
def frozen_time() -> None:
    """Use the same clock as the production process instead of the recorded slot."""


@pytest.fixture
def native_url(tmp_path: Path, socket_enabled: None, configured: bool) -> Iterator[str]:
    """Start an isolated server with local forecasts and no household connections."""
    executable = os.getenv("WATTWERK_TEST_BINARY")
    if not executable:
        pytest.skip("Set WATTWERK_TEST_BINARY to run the native acceptance test")
    binary = Path(executable).resolve(strict=True)
    if configured:
        config = json.loads(Path(__file__).with_name("server_config.json").read_text())
        config["ems"]["startup_delay"] = 3600
        (tmp_path / "EOS.config.json").write_text(json.dumps(config))
    port = free_port()
    marker = tmp_path / "health-port"
    env = {
        "HOME": str(tmp_path),
        "EOS_DIR": str(tmp_path),
        "EOS_DATA_DIR": str(tmp_path),
        "EOS_CONFIG_DIR": str(tmp_path),
        "EOS_HEALTHCHECK_PORT_FILE": str(marker),
        "EOS_SERVER__MDNS_ENABLED": "false",  # Never announce a test server.
        "WATTWERK_PACKAGE_ROOT": str(Path(__file__).resolve().parents[1] / "src/akkudoktoreos"),
    }
    with subprocess.Popen(  # noqa: S603 - explicitly selected local test executable
        [binary, "--host", "127.0.0.1", "--port", str(port)], cwd=tmp_path, env=env
    ) as server:
        try:
            ready(server, marker, port)
            yield f"http://127.0.0.1:{port}"
        finally:
            server.terminate()
            try:
                server.wait(timeout=10)
            except subprocess.TimeoutExpired:
                server.kill()
                raise


@pytest.mark.native_server
class TestNativeIntegration:
    """Check the client and the production server together over loopback."""

    @pytest.mark.parametrize("configured", [False, True], ids=["fresh", "household"])
    async def test_setup_actions_and_reload(
        self, hass: HomeAssistant, berlin: None, native_url: str, configured: bool
    ) -> None:
        """Exercise discovery by URL, writes, optimization and a fresh coordinator."""
        flow = await hass.config_entries.flow.async_init(DOMAIN, context={"source": SOURCE_USER})
        result = await hass.config_entries.flow.async_configure(
            flow["flow_id"], {CONF_URL: native_url, CONF_VERIFY_SSL: True}
        )
        assert result["type"] is FlowResultType.CREATE_ENTRY, result
        await hass.async_block_till_done()
        entry = result["result"]
        assert entry.state is ConfigEntryState.LOADED
        called: set[str] = set()

        async def action(name: str, *, response: bool = True, **data: Any) -> Any:
            called.add(name)
            return await hass.services.async_call(
                DOMAIN,
                name,
                {"config_entry_id": entry.entry_id, **data},
                blocking=True,
                return_response=response,
            )

        if not configured:
            assert (await action("get_config_value", path="ems/mode"))["value"] == "DISABLED"
            assert await hass.config_entries.async_unload(entry.entry_id)
            return

        path = "devices/batteries/battery1/min_soc_percentage"
        assert (await action("get_config_value", path=path))["value"] == 20
        await action("set_config_value", path=path, value=25)
        await action("save_config", response=False)
        await action("set_measurement", key="battery1-soc-factor", value=0.56)
        await action("update_forecasts", response=False)
        forecast = await action("get_forecast", kind="pv")
        assert any(row["value"] > 0 for row in forecast["forecast"])
        run = await action("run_optimization", soc={"battery1": 56, "ev1": 65})
        assert "battery1" in run["devices"]
        assert (await action("get_plan"))["plan"]["id"] == run["plan"]["id"]
        assert (await action("get_solution"))["solution"]["id"]
        assert await hass.config_entries.async_reload(entry.entry_id)
        await hass.async_block_till_done()
        assert (await action("get_config_value", path=path))["value"] == 25
        assert float(hass.states.get("number.battery1_minimum_state_of_charge").state) == 25
        await action("set_config_value", path=path, value=30)
        await action("reset_config", response=False)
        assert (await action("get_config_value", path=path))["value"] == 25
        absence = await action("report_absence", label="Away")
        assert absence["absence"]["label"] == "Away"
        assert (await action("end_absence"))["ended"][0]["label"] == "Away"
        backups = (await action("list_config_backups"))["backups"]
        assert (await action("revert_config"))["backup_id"] in backups
        assert called == set(hass.services.async_services_for_domain(DOMAIN))
        assert await hass.config_entries.async_unload(entry.entry_id)
