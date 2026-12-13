"""Golden capacity requests and estimates through the fitter and Measurement."""

import asyncio
from types import SimpleNamespace
from typing import Any

import numpy as np
from pydantic import ValidationError

from akkudoktoreos.measurement.batterycapacity import (
    BatteryCapacityEstimationSettings,
    BatteryCapacityRequest,
    estimate_capacity,
)
from akkudoktoreos.measurement.measurement import (
    Measurement,
    MeasurementChannelSettings,
    MeasurementCommonSettings,
)
from akkudoktoreos.measurement.quality import SampleQuality
from parity.case import Case
from parity.datastandin import decode, error, stand_ins
from parity.targets.datasequence import FALL, _ctx, _quiet, _utc, dt, fresh
from parity.targets.datetimeutil import _bundled_zone_data, _context, _frozen_clock


async def _stored(
    request: BatteryCapacityRequest,
    settings: Any,
    channel: Any,
    points: list[Any],
    params: Any,
    mode: str,
) -> Any:
    measurement = MeasurementCommonSettings(channels={"dc": channel})
    battery = SimpleNamespace(
        device_id="main",
        capacity_estimation=None if mode == "unset" else settings,
        resolve_operating_parameters=lambda: SimpleNamespace(**params),
    )
    Measurement.reset_instance()
    try:
        with stand_ins({}, measurement) as config:
            config.devices.batteries = {"main": battery}
            m = Measurement()
            for date, value, q in points:
                await m.update_value(date, "dc", value)
                record = await m.get_by_datetime(date)
                if record is not None:
                    record.sample_quality["dc"] = q
            return await m.estimate_battery_capacity(
                "missing" if mode == "missing" else "main", request
            )
    finally:
        Measurement.reset_instance()


def run(ctx: dict[str, Any], data: dict[str, Any]) -> Any:
    """Compare every field of an estimate, or the validation type, location and message."""
    with _context(ctx):
        try:
            request = BatteryCapacityRequest.model_validate(data["request"])
            settings = BatteryCapacityEstimationSettings.model_validate(data["settings"])
            channel = MeasurementChannelSettings.model_validate(data["channel"])
            points = [(decode(t), v, SampleQuality.model_validate(q)) for t, v, q in data["points"]]
            if data["mode"] == "direct":
                output = estimate_capacity(
                    request, settings, channel, points, battery_id="main", **data["params"]
                )
            else:
                output = asyncio.run(
                    _stored(request, settings, channel, points, data["params"], data["mode"])
                )
            return output.model_dump(mode="json")
        except ValidationError as exc:
            return {"validation": [[e["type"], list(e["loc"]), e["msg"]] for e in exc.errors()]}
        except Exception as exc:  # noqa: BLE001 - record each outcome
            return error(exc)


def record() -> list[Case]:
    """Record both polarities, crossing segments, clipping and validation failures."""
    case = Case(
        "data/battery/run", run, "Effective capacity from independent SoC and signed power."
    )
    request = {
        "start": FALL,
        "end": _utc(FALL, 7200),
        "start_soc_percentage": 20.0,
        "end_soc_percentage": 80.0,
        "soc_reference": "bms",
    }
    settings = {"power_key": "dc", "positive_power": "charging"}
    channel = {
        "quantity": "power",
        "unit": "kW",
        "integration_method": "linear",
        "max_gap_seconds": 3600,
    }
    params = {"capacity_wh": 5300.0, "charging_efficiency": 0.95, "discharging_efficiency": 0.91}
    points = [[dt(_utc(FALL, 1800 * i)), v, {}] for i, v in enumerate([2.0, -0.5, 1.3, 1.6, 2.4])]

    def add(label: str, **changes: Any) -> None:
        data = {
            "mode": "direct",
            "request": request,
            "settings": settings,
            "channel": channel,
            "params": params,
            "points": points,
        }
        data.update(changes)
        case.call(label, _ctx(), fresh(data))

    with _bundled_zone_data(), _frozen_clock(), _quiet():
        for mode in ("direct", "stored", "missing", "unset"):
            add(mode, mode=mode)
        for key, value in (
            ("start", "2024-01-01"),
            ("end", FALL),
            ("end", None),
            ("start_soc_percentage", -1),
            ("end_soc_percentage", 102),
            ("soc_reference", "bad"),
            ("extra", True),
            ("store_estimate", "bad"),
        ):
            add(f"{key} {value}", request={**request, key: value})
        add("empty", request={})
        add("default full", request={k: v for k, v in request.items() if k != "end_soc_percentage"})
        add("small change", request={**request, "end_soc_percentage": 25})
        add("duration", settings={**settings, "max_duration_hours": 1})
        add("capacity", params={**params, "capacity_wh": 0.0})
        add("efficiency", params={**params, "charging_efficiency": 1.1})
        for mode in ("direct", "stored"):
            add(
                f"energy {mode}",
                mode=mode,
                channel={"quantity": "cumulative_energy", "unit": "kWh"},
            )
        add("gap", channel={**channel, "max_gap_seconds": 900})
        add("opposite", settings={**settings, "positive_power": "discharging"})
        add("duplicates", points=points + points[:1])
        add("start missing", points=points[1:])
        add("end missing", points=points[:-1])
        add("no points", points=[])
        add("intermediate full", points=[[p[0], v, {}] for p, v in zip(points, [4, 4, 4, -3, -3])])
        for i, (v, q) in enumerate(
            [
                (None, {}),
                (False, {}),
                (1, {"reset": True}),
                (1, {"generation": "new"}),
                (1, {"status": "estimated"}),
                (1, {"status": "invalid"}),
            ]
        ):
            add(f"quality {i}", points=[points[0], [points[1][0], v, q], *points[2:]])
        rng = np.random.default_rng(42)
        for i in range(32):
            sign = 1 if i % 2 else -1
            samples = [[p[0], sign * float(rng.uniform(-1, 4)), {}] for p in points]
            add(
                f"clipped {i}",
                request={
                    **request,
                    "start": _utc(FALL, 133.7),
                    "end": _utc(FALL, 6987.5),
                    "soc_reference": "voltage_current_anchor",
                },
                settings={**settings, "positive_power": "charging" if sign == 1 else "discharging"},
                channel={
                    **channel,
                    "unit": "W" if i % 3 else "kW",
                    "integration_method": "linear" if i % 4 < 2 else "hold",
                },
                points=list(reversed(samples)),
            )
    return [case]
