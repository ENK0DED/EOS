"""Offline calls of the residual-load price provider and its numerical model."""

import asyncio
import json
import tempfile
from pathlib import Path
from typing import Any
from unittest.mock import patch

import numpy as np
import pandas as pd

from akkudoktoreos.prediction import (
    elecpricecalibration as calibration,
    elecpriceenergycharts as ec,
    elecpriceresidualload as provider,
    elecpriceresidualloadcore as core,
    elecpriceresidualloaddata as data,
    elecpriceresidualloadengine as engine,
    elecpricesmard as sm,
)
from akkudoktoreos.utils.datetimeutil import to_datetime, to_duration
from parity.case import Case
from parity.logcapture import messages
from parity.pricestandin import Network, instant, stand_ins, uncached
from parity.rest.harness import Fixture
from parity.targets.datetimeutil import frozen_process

ZONE = "Europe/Berlin"
PRICE = provider.ElecPriceResidualLoad
SMARD = data.SMARD_BASE + "/4169/DE-LU/"
QUARTER = data.SMARD_BASE + "/4169/DE/"


def _times(index: pd.Index) -> list[int | None]:
    return [None if pd.isna(t) else instant(t) * 1000 for t in index]


def market_day(day: str, gap: int) -> list[Any]:
    """Calendar, publication cutoffs, repeated hours and the price grid."""
    d = to_datetime(day, in_timezone="UTC").date()
    index = core.local_day_hours(d)
    f = core.calendar_features(index)
    slots = pd.date_range(index[0], periods=len(index) * 4, freq="15min")
    raw = pd.Series(np.arange(len(slots), dtype=float) / 1e6, index=slots)
    if gap >= 0:
        raw.iloc[gap] = np.nan
    known = PRICE._known_hourly_ct(raw)
    complete = PRICE._last_complete_local_day(known)
    return [
        _times(index),
        instant(core.issue_time(d)) * 1000,
        _times(core.price_available_at(index)),
        _times(core.measurement_available_at(index)),
        _times(core.weather_available_at(index, 3)),
        f.to_numpy(dtype=float).tolist(),
        core.hour_keys(index).to_numpy().tolist(),
        _times(known.index),
        known.tolist(),
        complete.isoformat() if complete else None,
    ]


def sources(kind: str, fixtures: str) -> list[Any]:
    """Fetch through the pinned transport, recording errors at the provider boundary."""
    network = Network(json.loads(fixtures))
    result: Any
    with network.pinned([data]):
        try:
            if kind == "smard":
                series = data.fetch_smard_series(
                    data.http_get, "price_eur_mwh", pd.Timestamp("2026-11-16", tz="UTC")
                )
                result = [_times(series.index), series.tolist()]
            else:
                start = to_datetime("2026-11-16", in_timezone="UTC").date()
                weather = data.fetch_weather(data.http_get, start, start)
                result = [[_times(f.index), f.to_numpy().T.tolist()] for f in weather.values()]
        except Exception as exc:
            result = type(exc).__name__
        return [result, network.outgoing(), network.sleeps]


def _answer(url: str, payload: Any, status: int = 200, fail: bool = False) -> dict[str, Any]:
    body = payload if isinstance(payload, str) else json.dumps(payload, separators=(",", ":"))
    return Fixture(
        "GET", url, status=status, body=body.encode(), error="connection" if fail else None
    ).to_json()


def _sources(sample: dict[str, Any]) -> Case:
    case = Case(
        "residualload/sources",
        sources,
        "Hourly chunks in wire order, NaT as null, weather by lead and column, retry waits.",
    )
    index = SMARD + "index_hour.json"
    t = sample["index"]["timestamps"][0]

    def chunk(stamp: int, body: Any) -> dict[str, Any]:
        return _answer(SMARD + f"4169_DE-LU_hour_{stamp}.json", body)

    for label, table in [
        ("captured", [_answer(index, sample["index"]), chunk(t, sample["chunk"])]),
        (
            "mixed",
            [
                _answer(index, {"timestamps": [t + 1, t, t - 864000000]}),
                chunk(t, {"series": [[t, 3], [None, 6], [t + 3600000, 5]]}),
                chunk(t + 1, {"series": [[t + 7200000, None], [t, -1.25], [None, 1.5]]}),
            ],
        ),
        ("empty", [_answer(index, {"timestamps": []})]),
        ("no index", [_answer(index, {})]),
        ("empty chunk", [_answer(index, sample["index"]), chunk(t, {"series": []})]),
        ("missing series", [_answer(index, sample["index"]), chunk(t, {})]),
        ("wrong index type", [_answer(index, {"timestamps": None})]),
        ("short rows", [_answer(index, sample["index"]), chunk(t, {"series": [[t]]})]),
        (
            "ragged rows",
            [_answer(index, sample["index"]), chunk(t, {"series": [[t, 2], [t + 3600000]]})],
        ),
        ("wide rows", [_answer(index, sample["index"]), chunk(t, {"series": [[t, 2, 1]]})]),
        ("invalid value", [_answer(index, sample["index"]), chunk(t, {"series": [[t, "bad"]]})]),
        ("malformed", [_answer(index, "[")]),
        ("rate limited", [_answer(index, {}, 429)]),
        ("server error", [_answer(index, {}, 503)]),
        ("connection", [_answer(index, {}, fail=True)]),
    ]:
        case.call(label, "smard", json.dumps(table))
    locations = []
    for i in range(12):
        hourly: dict[str, Any] = {"time": ["2026-11-16T00:00", "2026-11-16T02:00"]}
        for k in core.WEATHER_LEADS:
            for j, var in enumerate(core.WEATHER_VARS):
                hourly[f"{var}_previous_day{k}"] = [
                    i * 100 + k * 10 + j,
                    None if j == 3 else i / 7.0,
                ]
        locations.append({"hourly": hourly})
    for label, body in [
        ("weather", locations),
        ("empty weather", []),
        ("one", {}),
        ("missing hourly", [{}] * 12),
        ("missing time", [{"hourly": {"wind": [2]}}] * 12),
        ("incomplete fields", [{"hourly": {"time": ["2026-10-12T00:00"]}}] * 12),
    ]:
        case.call(label, "weather", json.dumps([_answer(data.OPENMETEO_PREVIOUS_RUNS, body)]))
    return case


def anchor_forecast(day: str, known: int, normal: int, split: bool) -> list[Any]:
    """Exercise the two anchor thresholds and the repeated autumn hour."""
    d = to_datetime(day, in_timezone="UTC").date()
    tomorrow = core.local_day_hours(d + to_duration((1, 0, 0, 0)))
    price = pd.Series(10.0 + np.arange(known), index=tomorrow[:known])
    k = core.build_knowledge(core.Inputs(price, pd.DataFrame(index=price.index), {}), d)
    targets = k.all_target_hours()
    stage = pd.DataFrame(
        {
            "resid_mw": [49000.0 if i < normal else 50000.0 for i in range(len(tomorrow))]
            + [49000.0 if i % 2 else 51000.0 for i in range(len(targets))],
            "n": [1] * len(tomorrow) + [n for n in core.TARGET_DAYS for _ in k.target_hours(n)],
        },
        index=tomorrow.append(targets),
    )
    fc = core.anchor_forecast(
        k,
        stage,
        pd.Series(20.0, index=targets),
        pd.Series(10.0, index=tomorrow),
        50000.0 if split else None,
    )
    return [fc.point.tolist(), fc.offset, fc.anchor_hours, fc.offset_normal, fc.anchor_hours_normal]


def forecast(day: str, start: int, history: np.ndarray) -> list[Any]:
    """Fit sixteen monthly models and the weekly curve, then issue and calibrate."""
    d = to_datetime(day, in_timezone="UTC").date()
    idx = pd.date_range(
        pd.Timestamp(start, unit="s", tz="UTC"), periods=history.shape[1], freq="1h"
    )
    smard = pd.DataFrame(history[:5].T, index=idx, columns=list(data.SERIES))
    weather = {
        k: pd.DataFrame(
            {
                name: np.roll(history[5], (i + k) % 7)
                for i, name in enumerate(core.weather_columns())
            },
            index=idx,
        )
        for k in core.WEATHER_LEADS
    }
    inputs = data.to_inputs(smard, weather)
    k = core.build_knowledge(inputs, d)
    stage = core.StageA()
    month = core.month_start(d)
    stage.train_month(inputs, month)
    # Capture the actual feature rows passed to the load model on the short day.
    load: Any = stage.models[month, core.weather_lead(3), "load_mw"]
    with patch.object(load, "predict", wraps=load.predict) as predict:
        sa = stage.predict(k, inputs)
        features = predict.call_args.args[0].to_numpy(dtype=float).tolist()
    curve = core.PriceCurve()
    fc = core.forecast_day(inputs, k, stage, curve)
    rec = core.error_record(inputs, curve, fc)
    records = {}
    archive = calibration.new_archive(core.BASIS_VERSION)
    for age in range(6, 46):
        past = d - to_duration((age, 0, 0, 0))
        errors = {}
        for n in core.TARGET_DAYS:
            hours = core.local_day_hours(past + to_duration((n, 0, 0, 0)))
            keys = core.hour_keys(hours)
            errors[str(n)] = {
                "hour": keys.hour.tolist(),
                "occ": keys.occ.tolist(),
                "e_r": [float(age * 30 + h * 20) for h in keys.hour],
                "e_p": [float(age / 10 - n) for _ in hours],
            }
        records[past.isoformat()] = {"day": past.isoformat(), "n": errors}
        grid = calibration._hours(past)
        calibration.archive_raw(
            archive,
            [[float(i + age % 5)] * len(grid) for i in range(5)],
            grid,
            past,
            basis_version=core.BASIS_VERSION,
            model_month=past.strftime("%Y-%m"),
            issued_at=core.issue_time(past).isoformat(),
        )
    scen = core.residual_scenarios(inputs, k, curve, fc, records)
    raw = core.scenario_quantiles(scen)
    adjusted, diag = calibration.apply(
        raw.tolist(),
        list(fc.point.index),
        d,
        archive,
        inputs.price.to_dict(),
        basis_version=core.BASIS_VERSION,
        window_days=60,
        mode="normalized",
        outward_only=True,
    )
    return [
        [a["rows"] for a in stage.audit],
        np.array(core.rolling_level(inputs.meas["load_mw"]), copy=True),
        _times(sa.index),
        sa.to_numpy().T.tolist(),
        sa.attrs["load_error_mw"],
        _times(fc.point.index),
        fc.point.tolist(),
        fc.offset,
        fc.anchor_hours,
        fc.offset_normal,
        fc.anchor_hours_normal,
        fc.threshold_mw,
        rec,
        np.array(scen, order="C", copy=True),
        raw.tolist(),
        adjusted,
        diag["status"],
        diag["sample_days"],
        features,
    ]


async def _update(now: int, hours: int, fixtures: str, model: bool) -> list[Any]:
    zone = ZONE
    setup = {
        "timezone": zone,
        "ems_start": [to_datetime(now, in_timezone="UTC").isoformat(), zone],
        "hours": hours,
        "provider": PRICE.provider_id(),
    }
    network = Network(json.loads(fixtures))
    PRICE.reset_instance()
    PRICE._last_fallback_log = {}
    with (
        tempfile.TemporaryDirectory() as work,
        messages() as logged,
        frozen_process(now * 1000000),
        stand_ins(setup, None, now * 1000000) as cfg,
        network.pinned([sm, ec, data]),
        patch.object(sm.ElecPriceSMARD, "_request_forecast", uncached(sm.ElecPriceSMARD)),
        patch.object(
            ec.ElecPriceEnergyCharts, "_request_forecast", uncached(ec.ElecPriceEnergyCharts)
        ),
    ):
        cfg.general.data_folder_path = work
        obj = PRICE()
        folder = Path(work) / "elecprice_residualload"
        eng = engine.ResidualLoadEngine(folder)

        def predict(day: Any, hourly: pd.Series, today: Any) -> tuple[Any, str]:
            if not model:
                return None, "Data cache is being populated"
            idx = core.build_knowledge(
                core.Inputs(hourly, pd.DataFrame(index=hourly.index), {}), day
            ).all_target_hours()
            point = pd.Series(np.arange(len(idx)) / 7.0 - 1.0, index=idx)
            point.iloc[2] = np.nan
            fc = core.DayForecast(day, point, point, 0.0, 24)
            return engine.ForecastOutcome(fc, core.month_start(day), None, "no bands"), "ok"

        error = None
        with (
            patch.object(provider, "get_engine", return_value=eng),
            patch.object(eng, "forecast", side_effect=predict),
        ):
            try:
                await obj._update_data()
            except Exception as exc:
                error = type(exc).__name__
        side = folder / "uncertainty.json"
        doc = json.loads(side.read_text()) if side.exists() else {}
        return [
            error,
            network.outgoing(),
            instant(obj.highest_orig_datetime) if obj.highest_orig_datetime else None,
            [
                [instant(r.date_time), r.elecprice_marketprice_raw_wh, r.elecprice_marketprice_wh]
                for r in obj.records
            ],
            json.dumps(doc, sort_keys=True, separators=(",", ":")),
            logged,
        ]


def update(now: int, hours: int, fixtures: str, model: bool) -> list[Any]:
    """Published data, fallback and native-slot replacements with a fixed engine outcome."""
    return asyncio.run(_update(now, hours, fixtures, model))


def record() -> list[Case]:
    """Record the provider's market, network, training and update boundaries."""
    sample = json.loads(
        (
            Path(__file__).resolve().parents[2] / "tests/testdata/elecpriceresidualload_smard.json"
        ).read_text()
    )
    market = Case(
        "residualload/market_day",
        market_day,
        "UTC nanoseconds, Berlin calendar features and complete hourly prices across clock changes.",
    )
    for year in range(2024, 2029):
        for suffix in [
            "01-01",
            "03-29",
            "03-30",
            "03-31",
            "04-01",
            "05-01",
            "05-09",
            "10-03",
            "10-25",
            "10-26",
            "10-27",
            "12-25",
        ]:
            day = f"{year}-{suffix}"
            market.call(day, day, -1)
    for gap in [0, 2, 47, 91]:
        market.call(f"missing {gap}", "2026-10-25", gap)
    anchor = Case(
        "residualload/anchor_forecast",
        anchor_forecast,
        "D+1 offsets, including six normal hours, twenty known hours and a strict MW threshold.",
    )
    for known, normal, split in [
        (19, 10, True),
        (20, 5, True),
        (20, 6, True),
        (24, 24, True),
        (24, 0, False),
    ]:
        anchor.call(f"{known} known, {normal} normal", "2026-10-22", known, normal, split)
    source = _sources(sample)
    provider_case = Case(
        "residualload/update",
        update,
        "Stored raw and gross prices and uncertainty after SMARD and Energy-Charts.",
    )
    for day, slots in [("2026-03-29", 92), ("2026-10-25", 100), ("2026-11-16", 96)]:
        now = int(to_datetime(day, in_timezone=ZONE).timestamp())
        stamps = [now + 900 * i for i in range(slots)]
        for label, skip, extra, model in [
            ("complete", 0, 0, False),
            ("fill", 1, 0, False),
            ("incomplete", 2, 1, False),
            ("replace", 0, 0, True),
            ("outage", slots, 0, False),
            ("both fail", slots, 1, False),
        ]:
            stamp = now * 1000
            rows = [[t * 1000, 100 + i % 7] for i, t in enumerate(stamps[: slots - skip])]
            charts = {
                "license_info": "CC",
                "unit": "EUR/MWh",
                "deprecated": False,
                "unix_seconds": stamps[: slots - extra],
                "price": [75.0] * (slots - extra),
            }
            table = [
                _answer(QUARTER + "index_quarterhour.json", {"timestamps": [stamp]}),
                _answer(
                    QUARTER + f"4169_DE_quarterhour_{stamp}.json",
                    dict(sample["chunk"], series=rows),
                ),
                _answer("https://api.energy-charts.info/price", charts),
            ]
            provider_case.call(day + " " + label, now, 30 if model else 4, json.dumps(table), model)
            if label == "fill" and slots == 96:
                for name, change in (
                    ("other unit", {"unit": "EUR / kWh"}),
                    ("fewer prices", {"price": [75.0] * 9}),
                ):
                    table[2] = _answer(
                        "https://api.energy-charts.info/price", {**charts, **change}
                    )
                    provider_case.call(name, now, 4, json.dumps(table), False)
                table[2] = _answer("https://api.energy-charts.info/price", None, fail=True)
                provider_case.call("no fallback", now, 4, json.dumps(table), False)
            if label == "complete" and slots == 96:
                # At 14:00 a complete today no longer skips the second service.
                table[2] = _answer(
                    "https://api.energy-charts.info/price",
                    dict(charts, unix_seconds=[t + 86400 for t in stamps], price=[76.0] * slots),
                )
                for hour in (13, 14):
                    provider_case.call(
                        f"complete at {hour}", now + hour * 3600, 24, json.dumps(table), False
                    )
    model_case = Case(
        "residualload/forecast",
        forecast,
        "Full Stage A features, predictions, weekly price curve, historical errors, scenarios and normalized calibration.",
    )
    rng = np.random.default_rng(26)
    hist = rng.random((6, 24 * 104))
    hist[0] = hist[0] * 130 - 10
    hist[1] = hist[1] * 18000 + 40000
    hist[2:5] *= 7000
    hist[1, 55] = np.nan
    model_case.call(
        "spring clock change",
        "2026-03-26",
        int(to_datetime("2025-12-20", in_timezone="UTC").timestamp()),
        hist,
    )
    return [market, anchor, source, provider_case, model_case]
