"""Offline load profiles, meter adjustments, VRM and the bundled probability table."""

import asyncio
import contextlib
import json
from pathlib import Path
from types import SimpleNamespace
from typing import Any
from unittest.mock import patch

import numpy as np

from akkudoktoreos.core import coreabc
from akkudoktoreos.prediction.interpolator import SelfConsumptionProbabilityInterpolator
from akkudoktoreos.prediction.load import LoadCommonSettings
from akkudoktoreos.prediction.loadakkudoktor import LoadAkkudoktor, LoadAkkudoktorAdjusted
from akkudoktoreos.prediction.loadvrm import LoadVrm
from parity import reference
from parity.case import Case
from parity.datastandin import decode, stand_ins
from parity.feedharness import body_array, configure, reply, run_update
from parity.logcapture import messages
from parity.targets.datetimeutil import _context, frozen_process
from parity.targets.pvfeed import BERLIN, VRM, _ctx, _setup, vrm_variants

POWER = "loadforecast_power_w"
KEYS = [POWER, "loadakkudoktor_mean_power_w", "loadakkudoktor_std_power_w"]


def _package() -> Path:
    return Path(reference.source_checkout()) / "src/akkudoktoreos"


def _settings(adjusted: bool, energy: float | None) -> LoadCommonSettings:
    return LoadCommonSettings.model_validate(
        {
            "provider": "LoadAkkudoktorAdjusted" if adjusted else "LoadAkkudoktor",
            "loadakkudoktor": {"loadakkudoktor_year_energy_kwh": energy},
        }
    )


def load_data(energy: float) -> np.ndarray:
    """Return all days, both statistics and every hour from the packaged profile."""
    with stand_ins({}) as config:
        config.load = _settings(False, energy)
        config.package_root_path = _package()
        LoadAkkudoktor.reset_instance()
        try:
            return LoadAkkudoktor().load_data()
        finally:
            LoadAkkudoktor.reset_instance()


class _Meter:
    """Supply the common period and hourly readings, recording the requested bounds."""

    def __init__(self, meter: dict[str, Any]) -> None:
        self.meter = meter
        self.events: list[Any] = []

    async def keys_common_period(self, keys: list[str], caller: str) -> Any:
        self.events.append([keys, caller])
        if "first" not in self.meter:
            return None
        return SimpleNamespace(
            first=decode({"dt": [self.meter["first"], BERLIN]}),
            last=decode({"dt": [self.meter["last"], BERLIN]}),
            last_key="meter",
        )

    async def load_total_kwh(
        self, start_datetime: Any, end_datetime: Any, interval: Any
    ) -> np.ndarray:
        self.events.append([str(start_datetime), str(end_datetime), interval.in_seconds()])
        if "values" not in self.meter:
            raise ValueError("meter error")
        return self.meter["values"][
            : int((end_datetime.timestamp() - start_datetime.timestamp()) / 3600)
        ]

    def report_conversion_failure(self, caller: str, message: str) -> None:
        self.events.append([caller, message])

    def clear_conversion_failure(self, caller: str) -> None:
        self.events.append([caller])


def update_data(
    ctx: dict[str, Any], setup: dict[str, Any], energy: float | None, meter: dict[str, Any] | None
) -> dict[str, Any]:
    """Record all fields after a load forecast, including meter calls."""
    source = _Meter(meter or {})
    sections = {
        "load": _settings(meter is not None, energy),
        "package_root_path": _package(),
        "measurement": SimpleNamespace(load_emr_keys=["meter"] if meter else []),
    }
    result = run_update(
        LoadAkkudoktorAdjusted if meter is not None else LoadAkkudoktor,
        ctx,
        setup,
        [],
        [],
        KEYS,
        sections,
        measurement=source,
    )
    result["events"] = source.events
    return result


def stale_adjustment(
    ctx: dict[str, Any], setup: dict[str, Any], ends: list[str], energy: float
) -> list[list[list[str]]]:
    """The messages of each update of one provider, the load meters ending at ``ends``.

    The repeated warning is kept at its DEBUG level.
    """
    source = _Meter({})
    logged = []
    with contextlib.ExitStack() as stack:
        stack.enter_context(frozen_process(ctx["now"]))
        stack.enter_context(_context(ctx))
        config = stack.enter_context(
            stand_ins({"timezone": setup["timezone"], "ems_start": setup["ems_start"]})
        )
        configure(config, setup)
        config.load = _settings(True, energy)
        config.package_root_path = _package()
        config.measurement = SimpleNamespace(load_emr_keys=["meter"])
        stack.enter_context(patch.object(coreabc, "get_measurement", return_value=source))
        LoadAkkudoktorAdjusted.reset_instance()
        stack.callback(LoadAkkudoktorAdjusted.reset_instance)
        provider = LoadAkkudoktorAdjusted()
        for end in ends:
            source.meter = {"first": "2024-12-01T00:00:00", "last": end, "values": np.zeros(180)}
            with messages(debug=("LoadAkkudoktorAdjusted: ",)) as kept:
                asyncio.run(provider._update_data())
            logged.append(kept)
    return logged


def update_data_vrm(
    ctx: dict[str, Any],
    setup: dict[str, Any],
    settings: dict[str, Any],
    fixtures: list[dict[str, Any]],
) -> dict[str, Any]:
    """Record the consumption series and requests of LoadVrm."""
    return run_update(
        LoadVrm,
        ctx,
        setup,
        fixtures,
        [],
        [POWER],
        {"load": LoadCommonSettings.model_validate(settings)},
    )


def consumption(backend: str, loads: np.ndarray, pv: np.ndarray) -> dict[str, Any]:
    """Evaluate the two public methods on the same table, for one backend."""
    with stand_ins({}) as config:
        config.optimization = SimpleNamespace(self_consumption_interpolator=backend)
        model = SelfConsumptionProbabilityInterpolator(
            _package() / "data/regular_grid_interpolator.pkl"
        )
        return {
            "legacy": np.array(
                [
                    model.calculate_self_consumption(float(x), float(y))
                    for x, y in zip(loads, pv, strict=True)
                ]
            ),
            "direct": np.array(
                [
                    model.calculate_expected_direct_consumption(float(x), float(y))
                    for x, y in zip(loads, pv, strict=True)
                ]
            ),
        }


def record() -> list[Case]:
    """Load provider cases, including both clock changes and the last day of a leap year."""
    rng = np.random.default_rng(20261228)
    profiles = Case(
        "loadfeed/akkudoktor/load_data", load_data, "All 366 days of means and deviations in watts."
    )
    profiles.call("rough energy", 4321.987654321)
    forecast = Case(
        "loadfeed/akkudoktor/update_data",
        update_data,
        "Base and adjusted load forecasts with hourly meter readings in kWh.",
    )
    for start in [
        "2024-02-28T19:00:00",
        "2024-12-31T12:15:00",
        "2024-03-30T06:00:00",
        "2024-10-26T14:00:00",
        "2025-03-01T04:00:00",
        "2025-03-01T04:00:00.250000",
    ]:
        forecast.call(start, _ctx(), _setup(start), 4042.123456, None)
    setup = _setup("2025-01-03T13:15:00")
    for energy in [None, 0.0, -31.5]:
        forecast.call(f"energy {energy}", _ctx(), setup, energy, None)
    values = rng.uniform(0, 1.0, 180)
    values[::7] = np.nan
    period = {"first": "2024-12-20T08:13:00", "last": "2025-01-03T12:44:00"}
    for label, meter in [
        ("no keys", {}),
        ("no common period", {"missing": True}),
        ("conversion failed", period),
        ("full week", {**period, "values": values}),
        ("zero meter", {**period, "values": np.zeros(180)}),
        ("short", {**period, "first": "2025-01-01T10:01:00", "values": values}),
        ("fractional first", {**period, "first": "2025-01-01T10:00:00.250000", "values": values}),
        ("less than an hour", {**period, "first": "2025-01-03T11:55:00"}),
        ("stale", {**period, "last": "2024-12-27T13:14:59", "values": values}),
        ("seven days", {**period, "last": "2024-12-27T13:15:00", "values": values}),
    ]:
        forecast.call(label, _ctx(), setup, 4200.0, meter)
    for start in ["2024-04-02T08:00:00", "2024-10-29T08:00:00"]:
        forecast.call(
            f"adjusted {start}",
            _ctx(),
            _setup(start),
            4200.0,
            {"first": "2024-03-01T00:00:00", "last": start, "values": values},
        )
    stale = Case(
        "loadfeed/akkudoktor/stale_adjustment",
        stale_adjustment,
        "The warning about old load meters: once per end of their readings, then as debug.",
    )
    old, older = "2024-12-20T10:00:00", "2024-12-19T10:00:00"
    stale.call(
        "outage, repeats, another end, recovery, the outage again",
        _ctx(),
        setup,
        [old, old, old, older, older, "2025-01-03T12:00:00", older, old],
        4200.0,
    )
    vrm = Case(
        "loadfeed/vrm/update_data_vrm",
        update_data_vrm,
        "VRM consumption forecast, malformed responses, HTTP errors and clock changes.",
    )

    def call(
        label: str, body: Any, setup: Any = None, status: int = 200, fixtures: Any = None
    ) -> None:
        if fixtures is None:
            text = body if isinstance(body, str) else json.dumps(body)
            fixtures = [reply("GET", f"{VRM}/12345/stats", body_array(text), status)]
        vrm.call(
            label,
            _ctx(),
            setup or _setup("2025-01-01T10:20:00"),
            {"provider": "LoadVrm", "vrm": {"site_id": 12345, "token": "dummy-token"}},
            fixtures,
        )

    vrm_variants(call, "vrm_consumption_fc", rng)
    grid = Case(
        "loadfeed/interpolator/consumption",
        consumption,
        "Legacy probability and expected watts from the bundled table.",
    )
    for backend in ["scipy", "numpy"]:
        grid.call(
            backend,
            backend,
            np.r_[[-1.0, 0.0, 1.0, 100.0, 1e6, 500.0, 500.0], rng.uniform(1, 6000, 128)],
            np.r_[[3.0, 100.0, 0.0, 49.99, 1e6, -1.0, 50.0], rng.uniform(0, 6500, 128)],
        )
    return [profiles, forecast, stale, vrm, grid]
