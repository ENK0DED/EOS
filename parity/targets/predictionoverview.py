"""Record ``server/rest/predictionoverview.py``: the overview of the coming days.

The stored series, the plan, the heat plans, the learning state, the absences and the file of
the price model are stand-ins built from a scenario in JSON, so each part can be recorded
without a run. That the server hands the real ones over is shown by the REST cases.

A series is ``{"start": unix seconds, "step": seconds, "values": [...]}`` or, for uneven
times, ``{"times": [...], "values": [...]}``; ``null`` is NaN.
"""

import asyncio
import json
import math
import random
import tempfile
from pathlib import Path
from types import SimpleNamespace
from typing import Any, Optional
from unittest.mock import Mock, patch

import numpy as np
import pandas as pd

from akkudoktoreos.server.rest import predictionoverview as overview
from akkudoktoreos.utils.datetimeutil import to_datetime
from parity.case import Case

HOUR = 3600
QUARTER = 900
BERLIN = "Europe/Berlin"


def _times(series: dict[str, Any]) -> list[int]:
    if "times" in series:
        return series["times"]
    return [series["start"] + i * series["step"] for i in range(len(series["values"]))]


def _floats(values: list[Any]) -> list[float]:
    return [math.nan if value is None else value for value in values]


class _Store:
    """The prediction or measurement container: its keys and raw series."""

    def __init__(
        self, series: dict[str, Any], meters: dict[str, Any], learning: Any, absences: Any
    ):
        self.series = series
        self.record_keys = [*series, "unknown_later"]
        self.meters = meters
        self.providers = {
            overview.ADAPTIVE_PV_PROVIDER: _Adaptive(learning),
            "PresenceHistory": _Presence(absences),
        }

    async def key_to_raw_series(
        self, key: str, start_datetime: Any, end_datetime: Any, dropna: bool
    ) -> pd.Series:
        series = self.series[key]
        index = pd.to_datetime(np.array(_times(series)), unit="s", utc=True)
        values = pd.Series(_floats(series["values"]), index=index, dtype=float)
        first, last = (
            pd.Timestamp(d.timestamp(), unit="s", tz="UTC") for d in (start_datetime, end_datetime)
        )
        return values[(values.index >= first) & (values.index < last)]

    async def meter_energy_kwh(
        self, keys: list[str], start: Any, end: Any, interval: Any
    ) -> dict[str, np.ndarray]:
        hours = round((end - start) / interval)
        result = {}
        for key in keys:
            meter = self.meters.get(key, {"times": [], "values": []})
            if meter is None:
                raise ValueError(f"{key} is no energy meter")
            energy = np.full(hours, np.nan)
            for time, value in zip(_times(meter), _floats(meter["values"])):
                slot = (time - round(start.timestamp())) // HOUR
                if 0 <= slot < hours:
                    energy[slot] = value
            result[key] = energy
        return result

    def provider_by_id(self, provider: str) -> Any:
        return self.providers[provider]


class _Adaptive:
    """The adaptive PV provider: ``metadata("status")`` of its archive."""

    def __init__(self, status: Any):
        self.status = status

    def store(self) -> Any:
        return SimpleNamespace(metadata=lambda key: self.status)


class _Presence:
    """The presence provider: the summary of its absence store."""

    def __init__(self, summary: Any):
        self.summary = summary

    @staticmethod
    def provider_id() -> str:
        return "PresenceHistory"

    def absence_store(self) -> Any:
        return SimpleNamespace(summary=lambda now: self.summary)


def _frame(slots: dict[str, Any], zone: str) -> Any:
    index = [to_datetime(time, in_timezone=zone) for time in slots["times"]]
    columns = {name: _floats(values) for name, values in slots["columns"].items()}
    return SimpleNamespace(to_dataframe=lambda: pd.DataFrame(columns, index=index))


def _ems(plan: Optional[dict[str, Any]], zone: str) -> Any:
    if plan is None:
        return SimpleNamespace(
            optimization_solution=lambda: None,
            ohmrakel42_solution=lambda: None,
            thermal_plans=lambda: [],
        )
    solution = SimpleNamespace(
        generated_at=to_datetime(plan["generated_at"], in_timezone=zone),
        total_costs_amt=plan["total_costs_amt"],
        solution=_frame(plan["solution"], zone),
        prediction=_frame(plan["prediction"], zone),
    )
    heat = [
        SimpleNamespace(
            zone_id=entry["zone_id"],
            plan_id=entry["plan_id"],
            intervals=[
                SimpleNamespace(
                    start_datetime=to_datetime(start, in_timezone="UTC"),
                    target_temperature_c=target,
                    defrost_probability=probability,
                    defrost_extra_electric_w=extra,
                )
                for start, target, probability, extra in entry["intervals"]
            ],
        )
        for entry in plan["heat"]
    ]
    warnings = [SimpleNamespace(code=code, message=text) for code, text in plan["warnings"]]
    return SimpleNamespace(
        optimization_solution=lambda: solution,
        ohmrakel42_solution=lambda: SimpleNamespace(warnings=warnings),
        thermal_plans=lambda: heat,
    )


def _config(settings: dict[str, Any], folder: str) -> Any:
    providers = settings["providers"]

    def named(entries: dict[str, Any]) -> dict[str, Any]:
        return {name: SimpleNamespace(**entry) for name, entry in entries.items()}

    return SimpleNamespace(
        general=SimpleNamespace(timezone=settings["timezone"], data_folder_path=folder),
        pvforecast=SimpleNamespace(
            provider=providers.get("pvforecast"),
            planes=[SimpleNamespace(**plane) for plane in settings["planes"]],
        ),
        **{
            name: SimpleNamespace(provider=providers.get(name))
            for name in ("load", "elecprice", "weather", "presence")
        },
        measurement=SimpleNamespace(
            pv_production_emr_keys=settings["pv_meters"], load_emr_keys=settings["load_meters"]
        ),
        devices=SimpleNamespace(
            batteries=named(settings["batteries"]), heat_sources=named(settings["heat_sources"])
        ),
        thermal=SimpleNamespace(zones=named(settings["zones"])) if settings["zones"] else None,
    )


def prediction_overview(scenario: str) -> dict[str, Any]:
    """Return ``build_prediction_overview`` of a scenario and how many warnings it logged."""
    given = json.loads(scenario)
    settings = given["settings"]
    zone = settings["timezone"] or "UTC"
    store = _Store(given["prediction"], {}, given["learning"], given["absences"])
    measured = _Store(given["measurement"], given["meters"], None, None)
    log = Mock()

    def clock(*args: Any, **kwargs: Any) -> Any:
        return to_datetime(*(args or (given["now"],)), **kwargs)

    with tempfile.TemporaryDirectory() as folder:
        if given["band"] is not None:
            path = Path(folder) / overview.PRICE_BAND_FILE
            path.parent.mkdir()
            path.write_text(given["band"], encoding="utf-8")
        with patch.multiple(
            overview,
            get_config=lambda: _config(settings, folder),
            get_ems=lambda: _ems(given["plan"], zone),
            get_prediction=lambda: store,
            get_measurement=lambda: measured,
            PVForecastAdaptiveAkkudoktor=_Adaptive,
            PresenceHistory=_Presence,
            to_datetime=clock,
            logger=log,
        ):
            answer = asyncio.run(
                overview.build_prediction_overview(given["past_days"], given["future_days"])
            )
    return {"overview": answer.model_dump(mode="json"), "warnings": log.warning.call_count}


SETTINGS: dict[str, Any] = {
    "timezone": BERLIN,
    "providers": {},
    "planes": [],
    "pv_meters": None,
    "load_meters": None,
    "batteries": {},
    "heat_sources": {},
    "zones": {},
}


def _scenario(now: str, settings: dict[str, Any], **given: Any) -> str:
    """A scenario of the given parts, everything else missing."""
    # The absence store always answers, also without absences.
    empty: dict[str, Any] = {
        "now": now,
        "past_days": 2,
        "future_days": 2,
        "settings": SETTINGS | settings,
        "prediction": {},
        "measurement": {},
        "meters": {},
        "learning": None,
        "absences": {"active": None, "next": None},
        "band": None,
        "plan": None,
    }
    if unknown := given.keys() - empty.keys():
        raise ValueError(f"unknown parts {unknown}")
    return json.dumps(empty | given)


def _unix(text: str) -> int:
    return round(to_datetime(text).timestamp())


def _wave(start: str, step: int, hours: float, base: float, swing: float, seed: int) -> Any:
    """A daily curve with noise, never below zero, so that nights are exactly zero."""
    rng = random.Random(seed)  # noqa: S311 - test data
    first = _unix(start)
    values = [
        round(
            max(
                0.0,
                base
                + swing * math.sin((first + i * step) / 86400 * 2 * math.pi - 1.5)
                + rng.uniform(-0.1, 0.1) * swing,
            ),
            5,
        )
        for i in range(round(hours * HOUR / step))
    ]
    return {"start": first, "step": step, "values": values}


METERED = {
    "providers": {
        "pvforecast": "PVForecastImport",
        "load": "LoadAkkudoktor",
        "elecprice": "ElecPriceImport",
        "weather": "OpenMeteo",
    },
    "pv_meters": ["pv_a", "pv_b", "pv_a"],
    "load_meters": ["house"],
    "zones": {
        "bath": {
            "presence_area_id": None,
            "room_temperature_measurement_key": None,
            "outdoor_temperature_measurement_key": None,
        },
        "living": {
            "presence_area_id": "downstairs",
            "room_temperature_measurement_key": "living_c",
            "outdoor_temperature_measurement_key": "outdoor_c",
        },
    },
}


def _forecasts(start: str, step: int, hours: float) -> dict[str, Any]:
    return {
        "pvforecast_ac_power": _wave(start, step, hours, 0.0, 4000.0, 1),
        "pvforecast_adaptive_raw_ac_power": _wave(start, step, hours, 100.0, 4400.0, 2),
        "loadforecast_power_w": _wave(start, step, hours, 500.0, 300.0, 3),
        "loadakkudoktor_std_power_w": _wave(start, step, hours, 350.0, 50.0, 4),
        "elecprice_marketprice_kwh": _wave(start, step, hours, 0.3, 0.1, 5),
        "feed_in_tariff_kwh": _wave(start, step, hours, 0.08, 0.0, 6),
        "elecfee_consumption_amt_kwh": _wave(start, step, hours, 0.1, 0.0, 7),
        "weather_temp_air": _wave(start, step, hours, 8.0, 7.0, 8),
        "weather_total_clouds": _wave(start, step, hours, 50.0, 50.0, 9),
        "weather_ghi": _wave(start, step, hours, 0.0, 600.0, 10),
    }


def _measured(start: str, hours: int) -> dict[str, Any]:
    house = _wave(start, HOUR, hours, 0.55, 0.3, 13)
    # An hour without readings, and one of only one of the two PV meters.
    house["values"][5] = None
    meters = {
        "pv_a": _wave(start, HOUR, hours, 0.0, 2.1, 11),
        "pv_b": _wave(start, HOUR, hours - 1, 0.002, 1.7, 12),
        "house": house,
    }
    measurement = {
        "outdoor_c": _wave(start, 600, hours, 7.0, 6.0, 14),
        "living_c": _wave(start, 700, hours, 20.5, 0.8, 15),
    }
    return {"meters": meters, "measurement": measurement}


def _days() -> dict[str, str]:
    """Windows across changes of the clock, in zones with half hours, of every length."""
    return {
        "hourly, winter": _scenario(
            "2026-12-17T14:30:00.123456+01:00",
            METERED,
            prediction=_forecasts("2026-12-15T00:00:00+01:00", HOUR, 120),
            **_measured("2026-12-15T00:00:00+01:00", 62),
        ),
        "spring, quarter hours": _scenario(
            "2026-03-29T12:07:00+02:00",
            METERED,
            prediction=_forecasts("2026-03-28T06:00:00+01:00", QUARTER, 60),
            **_measured("2026-03-27T00:00:00+01:00", 58),
        ),
        "autumn, half hours": _scenario(
            "2026-10-25T02:30:00+01:00",
            METERED,
            past_days=1,
            future_days=1,
            prediction=_forecasts("2026-10-24T00:00:00+02:00", 1800, 74),
            **_measured("2026-10-24T00:00:00+02:00", 27),
        ),
        "day of 23 hours in the middle of the forecast": _scenario(
            "2026-03-28T23:59:59.999999+01:00",
            METERED,
            prediction=_forecasts("2026-03-28T00:00:00+01:00", HOUR, 60),
            **_measured("2026-03-28T00:00:00+01:00", 24),
        ),
        "zone of half an hour": _scenario(
            "2026-12-17T14:45:00+05:30",
            {**METERED, "timezone": "Asia/Kolkata"},
            prediction=_forecasts("2026-12-16T00:00:00+00:00", QUARTER, 60),
            **_measured("2026-12-15T18:30:00+00:00", 38),
        ),
        "change of the clock by half an hour": _scenario(
            "2026-10-04T12:00:00+11:00",
            {**METERED, "timezone": "Australia/Lord_Howe"},
            past_days=1,
            prediction=_forecasts("2026-10-02T13:30:00+00:00", HOUR, 72),
            **_measured("2026-10-02T13:30:00+00:00", 30),
        ),
        "longest window": _scenario(
            "2026-06-20T09:00:00+02:00",
            METERED,
            past_days=14,
            future_days=7,
            prediction=_forecasts("2026-06-01T00:00:00+02:00", 6 * HOUR, 700),
            **_measured("2026-06-05T00:00:00+02:00", 360),
        ),
    }


def _sections() -> dict[str, str]:
    """Missing, broken and odd input of the forecasts and meters."""
    now = "2026-12-17T14:30:00+01:00"
    start = "2026-12-16T00:00:00+01:00"
    first = _unix(start)
    adaptive = {
        **METERED,
        "providers": {"pvforecast": overview.ADAPTIVE_PV_PROVIDER},
        "planes": [
            {"name": "South roof", "measurement_key": "roof_south"},
            {"name": None, "measurement_key": "roof_west"},
            {"name": "Garage", "measurement_key": None},
        ],
    }
    pv = {"pvforecast_ac_power": _wave(start, HOUR, 60, 0.0, 3000.0, 21)}
    metrics = [
        {"scope": "plant", "method": "raw", "horizon_minutes": 1440, "mae_w": 300.5},
        {"scope": "plant", "method": "raw", "horizon_minutes": 60, "mae_w": 211.5},
        {"scope": "plant", "method": "adaptive", "horizon_minutes": 60, "mae_w": 150.2},
        {"scope": "string", "method": "raw", "horizon_minutes": 30, "mae_w": 99.0},
        {"scope": "plant", "method": "adaptive", "horizon_minutes": 1440, "mae_w": None},
        {"scope": "plant", "method": "blend", "horizon_minutes": 2880, "mae_w": 12},
    ]
    learned = {
        "state": "active",
        "message": "Die Prognose lernt.",
        "training_days": 12,
        "minimum_training_days": 7,
        "metrics_window_days": 14.0,
        "gains": {
            "roof_south": {"gain": 0.815, "days": 12, "curtailed": 1},
            "roof_west": {"gain": 1, "days": None},
            "broken": {"gain": "n/a"},
            "none": None,
        },
        "metrics": metrics,
    }
    odd: dict[str, Any] = {
        "times": [first + HOUR, first, first + 2 * HOUR, first, first + 3 * HOUR, first + 90061],
        "values": [100.0, 5.0, None, 7.25, -0.04, 1e3],
    }
    return {
        "nothing configured": _scenario(now, {}),
        "no time zone": _scenario(now, {"timezone": None}),
        "providers without data": _scenario(
            now,
            {
                **METERED,
                "batteries": {"bat1": _battery("bat1")},
                "heat_sources": {"hp": {"electric_power_measurement_key": None}},
            },
        ),
        "no meters": _scenario(
            now,
            {"providers": METERED["providers"]},
            prediction=_forecasts(start, HOUR, 60),
        ),
        "only the load meter": _scenario(
            now,
            {"providers": METERED["providers"], "load_meters": ["house"]},
            prediction=_forecasts(start, HOUR, 60),
            meters={"house": None},
        ),
        "meters without readings": _scenario(
            now,
            METERED,
            prediction=_forecasts(start, HOUR, 60),
            meters={key: {"times": [], "values": []} for key in ("pv_a", "pv_b", "house")},
        ),
        "a meter that gives no energy": _scenario(
            now,
            METERED,
            prediction=_forecasts(start, HOUR, 60),
            meters=_measured(start, 38)["meters"] | {"pv_b": None},
        ),
        "measured without a forecast": _scenario(now, METERED, **_measured(start, 38)),
        "only clouds": _scenario(
            now, METERED, prediction={"weather_total_clouds": _wave(start, HOUR, 9, 50, 50, 1)}
        ),
        "uneven times, gaps and double values": _scenario(
            now,
            METERED,
            prediction={
                "pvforecast_ac_power": odd,
                "loadforecast_power_w": odd,
                "loadakkudoktor_std_power_w": {"times": odd["times"][3:], "values": [8.5, 2.5, 3]},
                "elecprice_marketprice_kwh": odd,
                "weather_temp_air": odd,
            },
            **_measured(start, 38),
        ),
        "nothing but NaN": _scenario(
            now,
            METERED,
            prediction={
                key: {"start": first, "step": HOUR, "values": [None] * 5}
                for key in ("pvforecast_ac_power", "loadforecast_power_w", "weather_ghi")
            },
        ),
        "learning": _scenario(now, adaptive, prediction=pv, learning=learned),
        "learning without a status": _scenario(now, adaptive, prediction=pv),
        "learning with an empty status": _scenario(now, adaptive, prediction=pv, learning={}),
        "learning of a provider not in use": _scenario(
            now, METERED, prediction=pv, learning=learned
        ),
    }


def _band(changes: dict[str, Any]) -> str:
    count = 36
    first = pd.Timestamp("2026-12-18T11:00:00Z")
    rng = random.Random(31)  # noqa: S311 - test data
    point = [round(rng.uniform(-3, 20), 4) for _ in range(count)]
    document = {
        "provider": overview.PRICE_BAND_PROVIDER,
        "issued_at": "2026-12-17T12:30:00.250000+00:00",
        "reason": None,
        "hours_utc": [(first + pd.Timedelta(hours=i)).isoformat() for i in range(count)],
        "point": point,
        "quantiles": {
            level: [round(p + 2 * i, 4) for p in point]
            for i, level in enumerate(overview.PRICE_BAND_LEVELS)
        },
    }
    return json.dumps(document | changes)


def _prices() -> dict[str, str]:
    now = "2026-12-17T14:30:00+01:00"
    start = "2026-12-17T00:00:00+01:00"
    model = {"providers": {"elecprice": overview.PRICE_BAND_PROVIDER}}
    price = _wave(start, HOUR, 48, 0.25, 0.1, 32)
    fees = {
        "elecfee_consumption_amt_kwh": _wave(start, 5 * HOUR, 90, 0.1, 0.0, 1),
        "elecfee_consumption_percent_amt": _wave("2026-12-18T14:00:00Z", HOUR, 3, 19.0, 0.0, 1),
    }
    scenarios = {
        "price band": _scenario(
            now, model, prediction={"elecprice_marketprice_kwh": price, **fees}, band=_band({})
        ),
        "price band without fees": _scenario(
            now, model, prediction={"elecprice_marketprice_kwh": price}, band=_band({})
        ),
        "price band beyond the window": _scenario(
            now,
            model,
            past_days=1,
            future_days=1,
            prediction={"elecprice_marketprice_kwh": price, **fees},
            band=_band({}),
        ),
        "price band of a provider not in use": _scenario(
            now, METERED, prediction={"elecprice_marketprice_kwh": price}, band=_band({})
        ),
        "no price band file": _scenario(
            now, model, prediction={"elecprice_marketprice_kwh": price}
        ),
    }
    complete = json.loads(_band({}))
    holes = [None if i % 3 else value for i, value in enumerate(complete["point"])]
    without_median = {k: v for k, v in complete["quantiles"].items() if k != "0.5"}
    for label, band in {
        "too old": _band({"issued_at": "2026-12-17T10:29:59Z"}),
        "three hours old": _band({"issued_at": "2026-12-17T10:30:00Z"}),
        "reason": _band({"reason": "no residual load forecast", "quantiles": None}),
        "other provider": _band({"provider": "SomethingElse"}),
        "incomplete": _band({"point": [14.0]}),
        "holes": _band({"point": holes}),
        "only holes": _band({"point": [None] * 36}),
        "no quantiles": _band({"quantiles": None}),
        "level missing": _band({"quantiles": without_median}),
        "no time": _band({"issued_at": "yesterday"}),
        "of the year 2300": _band({"issued_at": "2300-01-01T00:00:00Z"}),
        "of the year 1600": _band({"issued_at": "1600-01-01T00:00:00Z"}),
        "an hour of the year 2300": _band(
            {
                "hours_utc": [
                    *json.loads(_band({}))["hours_utc"][:-1],
                    "2300-01-01T00:00:00Z",
                ]
            }
        ),
        "a list": "[]",
        "cut off": _band({})[:200],
    }.items():
        scenarios[f"price band, {label}"] = _scenario(
            now, model, prediction={"elecprice_marketprice_kwh": price}, band=band
        )
    for label, series in {
        "one value": {"start": _unix("2026-12-17T13:00:00Z"), "step": HOUR, "values": [0.31]},
        "one old value": {"start": _unix("2026-12-17T12:30:00Z"), "step": HOUR, "values": [0.31]},
        "yesterday only": _wave("2026-12-16T00:00:00+01:00", HOUR, 24, 0.25, 0.1, 33),
        "from tomorrow on": _wave("2026-12-18T00:00:00+01:00", QUARTER, 12, 0.25, 0.1, 34),
        "same price all day": {
            "start": _unix(start),
            "step": QUARTER,
            "values": [0.285] * 120,
        },
        "two steps": {
            "times": [_unix(start) + i * HOUR for i in (0, 4, 13, 14, 20)],
            "values": [0.2, 0.3, -0.05, 0.2, 0.3],
        },
    }.items():
        scenarios[f"price, {label}"] = _scenario(
            now, METERED, prediction={"elecprice_marketprice_kwh": series}
        )
    return scenarios


def _battery(name: str, low: Any = 5, high: Any = 95.5) -> dict[str, Any]:
    return {
        "measurement_key_soc_factor": f"{name}-soc-factor",
        "min_soc_percentage": low,
        "max_soc_percentage": high,
    }


def _plan(slots: dict[str, Any], **given: Any) -> dict[str, Any]:
    empty: dict[str, Any] = {
        "generated_at": "2026-12-17T14:29:59.123+01:00",
        "total_costs_amt": 1.005,
        "solution": slots,
        "prediction": {"times": slots["times"], "columns": {}},
        "warnings": [],
        "heat": [],
    }
    return empty | given


def _plans() -> dict[str, str]:
    now = "2026-12-17T14:30:00+01:00"
    start = _unix("2026-12-17T14:30:00+01:00")
    settings = {"batteries": {"bat1": _battery("bat1"), "bat2": _battery("bat2", 0, None)}}
    soc = {"bat1-soc-factor": _wave("2026-12-17T03:00:00Z", 420, 9, 0.5, 0.3, 41)}
    rng = random.Random(42)  # noqa: S311 - test data
    count = 260
    times = [start + QUARTER * i for i in range(count)]
    modes = {
        "bat1_soc_factor": [round(rng.random(), 4) for _ in range(count)],
        "bat1_idle_op_mode": [float(i % 7 == 0) for i in range(count)],
        "bat1_forced_charge_op_mode": [float(12 <= i % 90 < 20) for i in range(count)],
        "bat1_forced_discharge_op_mode": [float(18 <= i % 90 < 30) for i in range(count)],
        "bat1_non_export_op_mode": [0.5 if i % 2 else 1.0 for i in range(count)],
        "bat1_fault_op_mode": [None if i % 5 else 1.0 for i in range(count)],
        "bat2_forced_charge_op_mode": [1.0] * count,
        "grid_consumption_energy_wh": [round(rng.uniform(0, 900), 3) for _ in range(count)],
    }
    small = {
        "times": [start + 2 * HOUR, start, start + HOUR],
        "columns": {
            "bat1_soc_factor": [None, 0.555, 0.6],
            "bat2_soc_factor": [None, None, None],
            "bat2_self_consumption_op_mode": [1.0, 0.0, None],
            "bat1_forced_charge_op_mode": [1.0, 1.0, 0.0],
        },
    }
    one = {"times": [start], "columns": {"bat1_soc_factor": [0.3]}}
    late = {"times": [start + 40 * 86400], "columns": {"bat1_soc_factor": [0.3]}}
    return {
        "battery, measured only": _scenario(now, settings, measurement=soc),
        "battery, plan and measured": _scenario(
            now, settings, measurement=soc, plan=_plan({"times": times, "columns": modes})
        ),
        "battery, slots out of order": _scenario(now, settings, plan=_plan(small)),
        "battery, one slot": _scenario(now, settings, plan=_plan(one)),
        "battery, plan after the window": _scenario(now, settings, plan=_plan(late)),
        "battery, plan without the battery": _scenario(
            now, settings, plan=_plan({"times": times[:4], "columns": {"other": [1.0] * 4}})
        ),
        "battery, empty plan": _scenario(
            now, settings, measurement=soc, plan=_plan({"times": [], "columns": {}})
        ),
        "a plan without a battery": _scenario(now, {}, plan=_plan(small)),
    }


def _heat() -> dict[str, str]:
    now = "2026-12-17T14:30:00+01:00"
    start = _unix("2026-12-17T14:30:00+01:00")
    settings = {
        **METERED,
        "providers": {"presence": "PresenceHistory"},
        "heat_sources": {
            "hp": {"electric_power_measurement_key": "hp_w"},
            "rod": {"electric_power_measurement_key": None},
        },
    }
    count = 230
    times = [start + QUARTER * i for i in range(count)]
    slots = {"times": times, "columns": {}}
    electric = {"hp_planned_electric_w": [None if i % 9 == 8 else i * 7.5 for i in range(count)]}
    zones = [
        {
            "zone_id": "living",
            "plan_id": "hp@2026-12-17T14:30:00@x",
            "intervals": [
                [time, 20 + i / 300, None if i % 4 == 0 else i / 700, None if i % 3 else i + 0.5]
                for i, time in enumerate(times)
            ],
        },
        {"zone_id": "bath", "plan_id": "rod", "intervals": [[start, 22.005, None, None]]},
        {"zone_id": "gone", "plan_id": "none@x", "intervals": [[start, 21, 0, None]]},
    ]
    prediction = {
        "presence_probability_downstairs": _wave("2026-12-16T00:00:00Z", QUARTER, 60, 0.5, 0.5, 51),
        "presence_probability_bath": _wave("2026-12-16T00:00:00Z", HOUR, 60, 0.4, 0.5, 52),
    }
    measurement = {
        "living_c": _wave("2026-12-16T00:00:00Z", 333, 37, 20.5, 0.8, 53),
        "hp_w": _wave("2026-12-16T00:00:00Z", 60, 37, 0, 1800, 54),
    }
    absence = {
        "id": "a1",
        "label": "Holiday",
        "start": "2026-12-17T08:00:00+01:00",
        "end": "2026-12-20T18:00:00.500+01:00",
        "zone_ids": ["living"],
        "note": "not shown",
    }
    until_back = {"id": 7, "label": None, "start": "2026-12-24T08:00:00Z", "end": None}
    warnings = [
        ["thermal_protection_violated", "Zone living gets too cold."],
        ["battery_empty", "not about heat"],
        ["thermal_not_planned", ""],
    ]
    heated = _plan(slots, prediction={"times": times, "columns": electric}, heat=zones)
    return {
        "heat": _scenario(
            now,
            settings,
            prediction=prediction,
            measurement=measurement,
            absences={"active": absence, "next": until_back},
            plan=heated,
        ),
        "heat with warnings": _scenario(now, settings, plan={**heated, "warnings": warnings}),
        "no heat planned": _scenario(now, settings, plan=_plan(slots)),
        "no heat planned, with the reasons": _scenario(
            now, settings, plan=_plan(slots, warnings=warnings)
        ),
        "no heat plan yet": _scenario(now, settings),
        "absences without the presence forecast": _scenario(
            now, {**settings, "providers": {}}, absences={"active": absence, "next": None}
        ),
        "absence without a start": _scenario(
            now, settings, absences={"active": {"id": "x"}, "next": None}
        ),
        "absence with a broken time": _scenario(
            now, settings, absences={"active": None, "next": {**absence, "end": "later"}}
        ),
        "absence after the last time of pandas": _scenario(
            now,
            settings,
            absences={
                "active": absence,
                "next": {**until_back, "start": "2262-04-11T23:47:17+00:00"},
            },
        ),
        "absence of the year 2300": _scenario(
            now, settings, absences={"active": {**absence, "end": "2300-01-01T00:00:00Z"}}
        ),
        "absence before the first time of pandas": _scenario(
            now, settings, absences={"active": {**absence, "start": "1677-09-21T00:12:43Z"}}
        ),
        "absences of the whole time of pandas": _scenario(
            now,
            settings,
            absences={
                "active": {**absence, "start": "1677-09-21T00:12:44Z"},
                "next": {**absence, "end": "2262-04-11T23:47:16Z"},
            },
        ),
        "no heat source": _scenario(
            now,
            {**settings, "heat_sources": {}},
            plan=heated,
            absences={"active": absence, "next": None},
        ),
    }


def record() -> list[Case]:
    """One case per group, so a difference names the part of the overview."""
    cases = []
    for name, scenarios, description in (
        ("days", _days(), "Windows across changes of the clock and zones of half an hour."),
        ("sections", _sections(), "Missing, uneven and broken forecasts, meters and learning."),
        ("prices", _prices(), "Prices with fees, and the file of the price model."),
        ("plans", _plans(), "Batteries, their modes and the figures of the plan."),
        ("heat", _heat(), "Heat plans, defrosts, presence, absences and their notes."),
    ):
        case = Case(
            f"predictionoverview/{name}/prediction_overview", prediction_overview, description
        )
        for label, scenario in scenarios.items():
            case.call(label, scenario)
        cases.append(case)
    return cases
