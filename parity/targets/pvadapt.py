"""Golden cases for adaptive PV learning, its archive and actual provider writes."""

import asyncio
import inspect
import json
import socket
from contextlib import contextmanager
from pathlib import Path
from types import SimpleNamespace
from typing import Any, AsyncIterator, Callable, Iterator, Optional
from unittest.mock import patch

import numpy as np
import pandas as pd
import requests

from akkudoktoreos.measurement.measurement import MeasurementChannelSettings
from akkudoktoreos.measurement.quality import MeasurementSample
from akkudoktoreos.prediction import pvakkuadapt as pv
from akkudoktoreos.prediction import pvakkuadaptresponse as response
from akkudoktoreos.prediction import pvakkuadaptstore as archive
from akkudoktoreos.prediction import pvforecastakkudoktorlocal
from akkudoktoreos.prediction.pvforecast import PVForecastPlaneSetting
from akkudoktoreos.prediction.pvforecastakkudoktorlocal import OPENMETEO_URL, OPENMETEO_VARIABLES
from akkudoktoreos.utils.datetimeutil import to_datetime
from parity import reference
from parity.case import Case
from parity.logcapture import messages
from parity.rest import harness

ZONE = "Europe/Berlin"
NOW = pd.Timestamp("2026-03-31T10:00Z")
STEP = pd.Timedelta(minutes=15)


def _result(value: Any) -> dict[str, Any]:
    """Separate exact JSON structure and discrete results from BAR2 float comparisons."""
    numbers: list[float] = []

    def split(item: Any) -> Any:
        if isinstance(item, dict):
            return {k: split(item[k]) for k in sorted(item)}
        if isinstance(item, list):
            return [split(v) for v in item]
        if isinstance(item, float):
            numbers.append(item)
            return "#"
        return item

    structure = split(json.loads(archive.PVLearningStore.dump(value)))
    return {
        "structure": json.dumps(structure, ensure_ascii=False, separators=(",", ":")),
        "numbers": numbers,
    }


def calibration(variant: int, step: int) -> dict[str, Any]:
    """Daily gains and predictions spanning the spring clock change."""
    start = NOW.normalize() - pd.Timedelta(days=7)
    index = pd.date_range(start, NOW, freq=f"{step}min", inclusive="left")
    i = np.arange(len(index))
    raw = 75.0 + (i * 37 % 800)
    history = pd.DataFrame(
        dict(raw_power=raw, measured_power=raw * (0.6 + (i % 17) / 30), available_at=index + STEP),
        index=index,
    )
    if variant == 1:
        history.loc[history.index[::37], "available_at"] = pd.NaT
    elif variant == 2:
        history.loc[history.index[120:217], "measured_power"] = np.nan
    elif variant == 3:
        history.loc[history.index[20:40], "available_at"] = NOW + STEP
    elif variant == 4:
        history = pd.concat([history, history.iloc[:1]])
    elif variant == 5:
        history = history.iloc[:0]
    elif variant == 6:
        history.index = history.index + pd.Timedelta(minutes=1)
    elif variant >= 7:
        day = i * step // 1440
        # Low output on three of the days and little sun on one of them.
        history.loc[day == 5, "raw_power"] /= 10
        history.loc[np.isin(day, [2, 3, 5]), "measured_power"] = history["raw_power"] * 0.3
    model = pv.AdaptivePVModel(
        interval_minutes=step,
        allow_partial_days=variant == 1,
        outage_threshold=0 if variant == 8 else 0.55,
        min_days=7 if variant == 9 else 4,
    ).fit(history, NOW)
    predicted = model.predict(
        pd.Series(raw[:32], index=index[:32]), capacity_w=630, resolution_minutes=step
    )
    return _result([model.gain, model.trained_days, model.shape.tolist(), predicted.tolist()])


def request_days(hours: int, days: Optional[int]) -> list[int]:
    """Days of weather that the adaptive provider asks for."""
    provider: Any = SimpleNamespace(
        _settings=pv.PVForecastAdaptiveAkkudoktorCommonSettings(forecast_days=days),
        config=SimpleNamespace(prediction=SimpleNamespace(hours=hours, historic_hours=48)),
        _calibration_lookback_days=lambda: 30,
    )
    base = pv.PVForecastAkkudoktorLocal._horizon_days
    with patch.object(
        pv, "super", lambda: SimpleNamespace(_horizon_days=lambda: base(provider)), create=True
    ):
        return list(pv.PVForecastAdaptiveAkkudoktor._horizon_days(provider))


def nowcast(variant: int, interval: int) -> dict[str, Any]:
    """Reference residuals, local trend features and their transfer to a plant."""
    issue = NOW.tz_convert(ZONE) if variant != 8 else pd.Timestamp("2026-03-31 23:30", tz=ZONE)
    delta = pd.Timedelta(minutes=interval)
    times = pd.date_range(end=issue - delta, periods=4, freq=delta, tz=issue.tz).tz_convert("UTC")
    hist = pd.DataFrame(
        dict(
            calibrated_power=[210.0, 260.0, 240.0, 410.0],
            clear_sky_power=750.0,
            measured_power=[240.0, 320.0, 280.0, 580.0],
            eligible=True,
            available_at=times + delta,
        ),
        index=times,
    )
    if variant == 1:
        hist.loc[times[-1], "eligible"] = False
    if variant == 2:
        hist.loc[times[-2], "available_at"] = pd.NaT
    if variant == 3:
        hist.loc[times[-1], "clear_sky_power"] = 149.0
    if variant == 4:
        hist = hist.iloc[:1]
    if variant == 5:
        hist.loc[times[-1], "measured_power"] = np.nan
    if variant == 6:
        hist.index = pd.DatetimeIndex(hist.index) - pd.Timedelta(hours=1)
    if variant == 7:
        hist = pd.concat([hist, hist.iloc[-1:]])
    if variant == 9:
        hist.loc[times[-1], "measured_power"] = -1.0
    index = pd.date_range(issue - STEP, periods=11, freq=STEP).tz_convert("UTC")
    raw = pd.Series([300.0 + i * 17 for i in range(11)], index=index)
    sky = pd.Series(810.0, index=index)
    if variant == 10:
        sky.iloc[3] = np.nan
    local = pv.apply_local_nowcast(raw, sky, hist, issue, reference_interval_minutes=interval)
    features = pv.local_trend_features(hist, raw, sky, issue, interval)
    trend = pv.LocalPVTrendModel()
    trend.coefficients = {lead: np.arange(8) * 0.07 for lead in range(0, 121, 15)}
    corrected = trend.predict(raw, sky, features, issue, local, capacity_w=600)
    return _result([local.tolist(), features.to_dict("records"), corrected.tolist()])


def train_trend(scaled: bool, enabled: bool, size: int) -> dict[str, Any]:
    """A fitted, robust lead model with late and censored labels."""
    model = pv.LocalPVTrendModel(scale_features=scaled, use_trend=enabled)
    samples = []
    for i in range(size):
        target = NOW - pd.Timedelta(days=1 + i % 6) + STEP * (i // 6)
        issued = target - STEP
        samples.append(
            dict(
                issue=issued,
                time=target,
                lead_minutes=15.0,
                feature_available_at=issued if i % 19 else target,
                target_available_at=target + STEP if i % 23 else NOW + STEP,
                target_residual=(i % 21 - 10) / 13,
                reference_sky_w=750.0 + i,
                **{
                    k: ((i * i + 13 * j * i + 3 * j) % 97 - 45) / 100
                    for j, k in enumerate(model.feature_names)
                },
            )
        )
    model.fit(pd.DataFrame(samples), NOW)
    return _result(
        [model.training_counts, {str(k): v.tolist() for k, v in model.coefficients.items()}]
    )


def solar(days: int, late: bool) -> dict[str, Any]:
    """Angular fit with common weather removed and insufficient knot support."""
    times = pd.DatetimeIndex(
        [
            NOW - pd.Timedelta(days=d + 1) + STEP * (slot - 16)
            for d in range(days)
            for slot in range(32)
        ]
    )
    i = np.arange(len(times))
    history = pd.DataFrame(
        dict(
            base=150.0 + i,
            actual=190.0 + (i % 31) * 6,
            common=0.8 + (i % 7) / 20,
            available_at=times + STEP,
        ),
        index=times,
    )
    if late:
        history.loc[times[::4], "available_at"] = NOW + STEP
    model = response.fit_solar_response(history, NOW, ZONE, 50.0, 10.0, 3)
    basis = response.solar_basis(times[:4], 50.0, 10.0)
    return _result([model, response.solar_factors(basis, model).tolist()])


def validation(days: int, variant: int) -> dict[str, Any]:
    """Actual issued candidates, member families, curtailment and evidence guards."""
    observations = []
    rows = []
    short = []
    for d in range(days):
        for slot in range(12):
            target = NOW - pd.Timedelta(days=d + 1) + STEP * slot
            t = int(target.timestamp() * 1000)
            actual = 200.0 + slot * 60
            observations.append(
                dict(
                    time=target,
                    p=actual,
                    p_available=target + STEP if variant != 1 or slot else NOW + STEP,
                    p_eligible=variant != 2 or d != 0,
                )
            )
            short.append(
                dict(
                    issue_ms=t - 600000,
                    target_ms=t,
                    lead_minutes=10.0,
                    groups={
                        "g": dict(calibrated=actual + 60, local=actual + 20, trend=actual + 10)
                    },
                )
            )
            for lead in (180, 240, 900, 2160):
                rows.append(
                    dict(
                        target_ms=t,
                        issued_ms=t - lead * 60000,
                        response_version=1 if variant == 3 else 2,
                        planes={
                            "p": dict(
                                calibrated=actual + 80,
                                solar=actual + 20 + d,
                                weather=actual + (8 if lead != 180 else 90),
                                sky=1000.0,
                            )
                        },
                        members={
                            "a": {"p": actual + 10},
                            "b": {"p": actual + 10.5},
                            "c": {"p": actual - 50},
                        },
                    )
                )
    frame = pd.DataFrame(observations).set_index("time")
    selected = pv.select_corrections(short, frame, {"g": ["p"]}, NOW, ZONE)
    paired = response.paired_rows(rows, frame, ["p"], NOW, ZONE, response_version=2)
    weather = response.fit_weather_response(paired, 3, 32)
    long = response.select_responses(paired, 3, 32, 0.02)
    return _result([selected, weather, long])


@contextmanager
def _store() -> Iterator[archive.PVLearningStore]:
    config = SimpleNamespace(database=SimpleNamespace(provider="NoDB"))
    with (
        patch.object(archive, "get_database", return_value=None),
        patch.object(archive, "get_config", return_value=config),
    ):
        store = archive.PVLearningStore(Path("unused"))
        try:
            yield store
        finally:
            store.close()


def transactions(variant: int) -> dict[str, Any]:
    """Issue thinning, sample revisions, availability, daily metrics and pruning."""
    with _store() as store:
        point = MeasurementSample(
            key="p", date_time=to_datetime(NOW.to_pydatetime(), in_timezone="UTC"), value=125.0
        )
        store.import_samples([point], NOW - STEP if variant == 1 else NOW)
        store.import_samples([point], NOW + STEP)
        first = store.samples("p", NOW, NOW)
        if variant == 2:
            store.import_samples([point.model_copy(update={"value": 300.0})], NOW + STEP)
        target = NOW + STEP
        for lead in (780, 15, 12, 8, 7, 5, 0):
            issue = target - pd.Timedelta(minutes=lead)
            data = {"plant_raw_w": float(lead), "features": None}
            store.remember("s", issue, [(target, data)], ZONE)
            store.remember_long("s", issue, [(target, data)])
        observed = pd.DataFrame(
            dict(
                actual_w=[None if variant == 3 else 800.0],
                reference_actual_w=[430.0],
                available_at=[target + STEP],
            ),
            index=[target],
        )
        store.resolve("s", observed, target if variant == 4 else target + STEP)
        end = NOW + pd.Timedelta(days=1)
        if variant == 5:
            store.prune(end, 0)
        return _result(
            [
                first,
                store.samples("p", NOW, NOW),
                store.samples("p", NOW, NOW + STEP),
                store.counts(),
                store.latest(0),
                store.comparisons("s", 0, int(end.timestamp() * 1000)),
                store.long_rows("s", NOW, end),
                store.daily_metrics("s", NOW, end, ZONE),
            ]
        )


class _Provider:
    """Bind the reference methods to controlled configuration, IO and record writes."""

    def __init__(self, store: archive.PVLearningStore, config: dict[str, Any]) -> None:
        self.store = lambda: store
        self._settings = pv.PVForecastAdaptiveAkkudoktorCommonSettings(**config["adaptive"])
        self.config = SimpleNamespace(
            general=SimpleNamespace(latitude=50.0, longitude=10.0, timezone=ZONE),
            pvforecast=SimpleNamespace(
                planes=[PVForecastPlaneSetting(**p) for p in config["planes"]]
            ),
        )
        self.measurement = SimpleNamespace(
            _energy_channel=lambda k: MeasurementChannelSettings(**config["channels"][k])
        )
        self.records: list[Any] = []

    def __getattr__(self, name: str) -> Any:
        descriptor = inspect.getattr_static(pv.PVForecastAdaptiveAkkudoktor, name)
        return descriptor.__get__(self, type(self))

    def enabled(self) -> bool:
        """Enable the adaptive provider for every recorded update."""
        return True

    def _horizon_days(self) -> tuple[int, int]:
        # 48 hours of quarter hours, as the replay asks for.
        return (4, 2)

    def _request_local_forecast(self, force_update: bool) -> Any:
        # Bypass only the shared cache decorator. The service call goes to _pin_network.
        func = inspect.getclosurevars(
            pv.PVForecastAdaptiveAkkudoktor._request_local_forecast
        ).nonlocals["func"]
        return func(self)

    async def _holds_usable_forecast(self) -> bool:
        return bool(self.records)

    async def update_value(self, stamp: Any, values: dict[str, Any]) -> None:
        """Retain every field written by the production update in issue order."""
        self.records.append(
            [int(stamp.timestamp() * 1000), {k: float(v) for k, v in values.items()}]
        )


def _history(store: archive.PVLearningStore, signature: str, outage: bool, failed: bool) -> None:
    """Five days of prior issues and measurements across the 23-hour local day."""
    from akkudoktoreos.prediction.pvakkuadapttrend import FEATURES

    end = NOW.tz_convert(ZONE).normalize()
    start = end - pd.DateOffset(days=5)
    times = pd.date_range(start, end, freq=STEP, inclusive="left").tz_convert("UTC")
    points = []
    for i, t in enumerate(times):
        power = 250.0 + i % 53
        if not (outage and 110 <= i < 116):
            for minute in (0, 5, 10):
                points.append(
                    MeasurementSample(
                        key="micro",
                        date_time=(t + pd.Timedelta(minutes=minute)).to_pydatetime(),
                        value=power * 0.1 if failed and 110 <= i < 206 else power,
                    )
                )
        features = {key: (i * (j + 1) % 17 - 8) / 30 for j, key in enumerate(FEATURES)}
        data = dict(
            plant_raw_w=power + 50,
            plant_calibrated_w=power + 30,
            plant_local_w=power + 14,
            plant_adaptive_w=power + 7,
            reference_raw_w=power + 50,
            reference_calibrated_w=power + 30,
            reference_local_w=power + 14,
            reference_adaptive_w=power + 7,
            reference_sky_w=700.0,
            plane_raw={"micro": power + 50},
            algorithm_version=2,
            features={**features, "feature_available_at": t - STEP},
        )
        store.remember(signature, t - pd.Timedelta(hours=25), [(t, data)], ZONE)
        store.remember(signature, t - STEP, [(t, data)], ZONE)
        candidates = dict(
            planes={
                "micro": dict(calibrated=power + 30, solar=power + 14, weather=power + 7, sky=700.0)
            },
            members={"icon_seamless": {"micro": power + 15}},
            response_version=2,
        )
        store.remember_long(signature, t - pd.Timedelta(hours=4), [(t, candidates)])
    points.append(MeasurementSample(key="micro", date_time=end.to_pydatetime(), value=250.0))
    store.import_samples(points, NOW)


def update_data(settings: str, fixture: str, samples: str, history: str) -> dict[str, Any]:
    """Record all provider writes plus status, latest and frozen weather members."""
    with _store() as store:
        provider = _Provider(store, json.loads(settings))
        harness._pin_network([harness.Fixture.from_json(json.loads(fixture))])

        async def readings(start: Any, end: Any) -> AsyncIterator[SimpleNamespace]:
            for t, k, v in json.loads(samples):
                yield SimpleNamespace(
                    date_time=to_datetime(t, in_timezone="UTC"),
                    configured_data={k: v},
                    sample_quality={},
                )

        provider.measurement.db_iterate_records = readings
        failed = history in ("failed", "unfiltered")
        if failed or history in ("trained", "outage"):
            _history(store, provider._signature(), history == "outage", failed)
        # The second update finds the service down and keeps the forecast of the first one.
        down = harness.Fixture("GET", OPENMETEO_URL, error="connection")
        with (
            messages() as logged,
            patch.object(pvforecastakkudoktorlocal, "time", SimpleNamespace(sleep=id)),
        ):
            asyncio.run(provider._update_data(True))
            harness._pin_network([down])
            asyncio.run(provider._update_data(True))
        sig = provider._signature()
        return _result(
            [
                provider.records,
                store.metadata("status"),
                store.latest(int(NOW.timestamp() * 1000)),
                store.long_rows(sig, NOW, NOW + pd.Timedelta(days=1)),
                store.counts(),
                store.metadata("daily_models")["fit_parameters"],
                logged,
            ]
        )


def _provider_args(variant: str) -> tuple[str, str, str]:
    total = variant == "total"
    adaptive = pv.PVForecastAdaptiveAkkudoktorCommonSettings(
        weather_models=["icon_seamless"],
        regional_weather_model="icon_d2" if variant == "blend" else None,
        correction_mode="local",
        total_measurement_key="plant" if total else None,
        max_ac_power_w=450 if variant == "limit" else 0,
        calibration_outage_filter_enabled=variant != "unfiltered",
    )
    plane = PVForecastPlaneSetting(
        peakpower=1.0,
        measurement_key="micro",
        inverter_paco=650 if variant == "limit" else None,
        curtailment_key="flag" if variant == "guard" else None,
    )
    channel = MeasurementChannelSettings(
        quantity="power", unit="W", integration_method="hold", max_gap_seconds=600
    )
    settings = dict(
        adaptive=adaptive.model_dump(mode="json"),
        planes=[plane.model_dump(mode="json")]
        + (
            [
                PVForecastPlaneSetting(
                    peakpower=2.0, measurement_key="plant", curtailment_sensitive=True
                ).model_dump(mode="json")
            ]
            if variant == "hybrid"
            else [
                PVForecastPlaneSetting(
                    measurement_key="plant", inverter_paco=600, curtailment_sensitive=True
                ).model_dump(mode="json")
            ]
            if variant == "unrated"
            else []
        ),
        channels={k: channel.model_dump(mode="json") for k in ("plant", "micro")},
    )
    snow_path = reference.source_checkout() / "tests" / "testdata" / "pvforecast_snow_feb2026.json"
    hourly = json.loads(snow_path.read_text())["openmeteo"]["hourly"]
    times = pd.date_range(NOW - 3 * STEP, periods=16, freq=STEP)
    raw: dict[str, Any] = {"time": times.strftime("%Y-%m-%dT%H:%M").tolist()}
    for name in OPENMETEO_VARIABLES:
        values = hourly[name][9:25]
        if variant == "blend":
            raw[name + "_icon_seamless"] = values
            raw[name + "_icon_d2"] = [x * 1.1 if i < 9 else None for i, x in enumerate(values)]
        else:
            raw[name] = values
    if variant == "gap":
        raw["shortwave_radiation"][6] = None
    if variant == "missing":
        del raw["wind_speed_10m"]
    data = dict(elevation=291.0, minutely_15=raw)
    fixture = harness.Fixture(
        "GET",
        OPENMETEO_URL,
        status=400 if variant == "error" else 200,
        body=json.dumps(data).encode(),
    )
    samples = []
    if variant != "cold":
        for i in range(13):
            stamp = (NOW - pd.Timedelta(minutes=5 * i)).isoformat()
            samples.append([stamp, "plant" if total else "micro", 310.0 + i * 2])
            if total:
                samples.append([stamp, "micro", 130.0 + i])
                samples.append([stamp, "unrelated", 100.0])
            if variant == "guard":
                samples.append([stamp, "flag", float(i == 3)])
    return json.dumps(settings), json.dumps(fixture.to_json()), json.dumps(samples)


def record() -> list[Case]:
    """Build deterministic calls against local fixtures only."""
    cases = []
    calls: list[tuple[Callable[..., Any], list[tuple[Any, ...]]]] = [
        (calibration, [(v, s) for s in (15, 60) for v in range(10)] + [(0, 5)]),
        (
            request_days,
            [(h, None) for h in (0, 1, 22, 23, 46, 47, 48, 336, 360, 400)] + [(48, 5)],
        ),
        (nowcast, [(v, s) for s in (5, 15) for v in range(11)] + [(0, 10)]),
        (
            train_trend,
            [(s, t, n) for s in (False, True) for t in (False, True) for n in (0, 50, 144)],
        ),
        (solar, [(d, late) for d in (1, 2, 3, 5) for late in (True, False)]),
        (validation, [(d, v) for d in (1, 3, 5) for v in range(4)]),
        (transactions, [(v,) for v in range(6)]),
        (
            response.lead_bucket,
            [(v,) for v in (-1.0, 0.0, 119.9, 120.0, 359.9, 360.0, 1439.9, 1440.0, 2880.0, 2880.1)],
        ),
        (response.regime, [(v,) for v in (0.0, 0.299, 0.3, 0.69, 0.7, 1.0)]),
    ]
    for func, arguments in calls:
        case = Case("pvadapt/" + func.__name__, func, func.__doc__ or func.__name__)
        for args in arguments:
            case.call(str(args), *args)
        cases.append(case)
    provider = Case(
        "pvadapt/update_data",
        update_data,
        "Provider records, archived issues, diagnostics and error paths with a frozen clock.",
    )
    saved = (
        requests.adapters.HTTPAdapter.send,
        socket.getaddrinfo,
        socket.socket.connect,
        socket.socket.connect_ex,
    )
    old_now = vars(pd.Timestamp)["now"]
    try:
        harness._pin_clock(int(NOW.timestamp() * 1e6))
        for variant in (
            "trained",
            "outage",
            "failed",
            "unfiltered",
            "hybrid",
            "unrated",
            "cold",
            "local",
            "limit",
            "blend",
            "total",
            "guard",
            "gap",
            "missing",
            "error",
        ):
            provider.call(variant, *_provider_args(variant), variant)
    finally:
        (
            requests.adapters.HTTPAdapter.send,  # type: ignore[method-assign]
            socket.getaddrinfo,
            socket.socket.connect,  # type: ignore[method-assign]
            socket.socket.connect_ex,  # type: ignore[method-assign]
        ) = saved
        harness._CLOCKS.close()
        setattr(pd.Timestamp, "now", old_now)
    return [*cases, provider]
