"""Golden cases of the PV forecasts EOS computes itself.

``prediction/pvforecastakkudoktorlocal.py`` (the local backend of ``PVForecastAkkudoktor``:
Open-Meteo weather, the pvlib chain per plane, the snow model and the calibration against
measured production) and the provider glue of ``prediction/pvforecastpvlib.py`` (the pvlib
computations themselves are cases of the target ``pvlib``).

The methods run on stand-ins that bind the functions of the reference (``_Local``,
``_PVLib``): their configuration is a namespace with the real settings model of the
provider, the measurement store is ``_Measurement`` (cumulative meters given as readings,
the same in the Rust replay), the records are a dict. No request leaves the machine: the
Open-Meteo answers come from the fixture harness of the REST cases
(``parity.rest.harness._pin_network``), the clocks are frozen
(``parity.targets.datetimeutil.frozen_process``) and ``time.sleep`` of the module only
notes its argument.

Times cross as int64 microseconds since 1970 UTC. The Open-Meteo answers are derived from
``tests/testdata/pvforecast_snow_feb2026.json`` and ``pvforecast_snow_nov2026.json``
(real hourly answers and meter readings of one plant): as they are, moved to other days
(a summer week, the change to summer time), at 15 minutes (linear between the hours), and
with the defects a service can send.
"""

from __future__ import annotations

import asyncio
import contextlib
import copy
import functools
import inspect
import json
import socket
import types
from typing import Any, Iterator, Optional
from unittest import mock

import numpy as np
import pandas as pd
import requests
import requests.adapters

from akkudoktoreos.measurement.measurement import MeterPeriod
from akkudoktoreos.prediction import pvforecast
from akkudoktoreos.prediction import pvforecastakkudoktorlocal as local
from akkudoktoreos.prediction import pvforecastpvlib as pvlibprovider
from akkudoktoreos.utils.datetimeutil import to_datetime
from parity import reference
from parity.case import Case
from parity.logcapture import messages

# Messages that the reference lowers to DEBUG when they repeat.
REPEATED = (
    "PVForecastAkkudoktorLocal calibration: PV production meter",
    "PVForecastAkkudoktorLocal snow feedback: last PV production reading",
    "Open-Meteo has no irradiance",
    "PVForecastPVLib: the weather data",
)

US = 1_000_000
HOUR_US = 3600 * US
DAY_US = 24 * HOUR_US
TIMEZONE = "Europe/Berlin"
LATITUDE = 48.0
LONGITUDE = 11.0

# The plant of tests/test_pvforecastakkudoktorlocalsnow.py.
PLANES: list[dict[str, Any]] = [
    {"surface_tilt": 28.0, "surface_azimuth": 17.0, "peakpower": 5.7, "inverter_paco": 10000},
    {"surface_tilt": 28.0, "surface_azimuth": 197.0, "peakpower": 5.7, "inverter_paco": 10000},
    {"surface_tilt": 21.0, "surface_azimuth": 28.0, "peakpower": 1.0, "inverter_paco": 1600},
    {"surface_tilt": 21.0, "surface_azimuth": 208.0, "peakpower": 1.0, "inverter_paco": 1600},
]

# A plant with a horizon, a tracker and planes the model treats specially.
SHADED_PLANES: list[dict[str, Any]] = [
    {
        "surface_tilt": 30.0,
        "surface_azimuth": 180.0,
        "peakpower": 6.0,
        "userhorizon": [10.0, 25.0, 30.0, 35.0, 15.0, 20.0, 40.0, 5.0],
        "inverter_paco": 5000,
        "loss": 10.0,
        "albedo": 0.3,
        "mountingplace": "free",
    },
    {"surface_tilt": 15.0, "surface_azimuth": 90.0, "peakpower": 2.0, "trackingtype": 1},
    {"surface_tilt": 20.0, "surface_azimuth": 270.0, "peakpower": 1.5, "trackingtype": 2},
    {"surface_tilt": 40.0, "surface_azimuth": 200.0, "peakpower": None},
]


# --------------------------------------------------------------------------------------
# Test data
# --------------------------------------------------------------------------------------


def _testdata(name: str) -> dict[str, Any]:
    path = reference.source_checkout() / "tests" / "testdata" / name
    with path.open(encoding="utf-8") as handle:
        data: dict[str, Any] = json.load(handle)
    return data


def _us(text: str) -> int:
    return int(pd.Timestamp(text).tz_convert("UTC").value // 1000)


def _iso(us: int) -> str:
    return pd.Timestamp(us * 1000, tz="UTC").strftime("%Y-%m-%dT%H:%M")


def _moved(fixture: dict[str, Any], days: int, snow: bool = True) -> dict[str, Any]:
    """The answer and the meter readings ``days`` later; without snow if ``snow`` is off."""
    moved = copy.deepcopy(fixture)
    hourly = moved["openmeteo"]["hourly"]
    hourly["time"] = [_iso(_us(t + "Z") + days * DAY_US) for t in hourly["time"]]
    if not snow:
        hourly["snowfall"] = [0.0 for _ in hourly["snowfall"]]
        hourly["snow_depth"] = [0.0 for _ in hourly["snow_depth"]]
    moved["pv_meter_kwh"] = [
        [pd.Timestamp((_us(t) + days * DAY_US) * 1000, tz="UTC").isoformat(), v]
        for t, v in moved["pv_meter_kwh"]
    ]
    return moved


def _quarter_hours(answer: dict[str, Any]) -> dict[str, Any]:
    """The answer with a ``minutely_15`` block, linear between the hourly values."""
    hourly = answer["hourly"]
    hours = np.array([_us(t + "Z") for t in hourly["time"]], dtype=np.int64)
    quarter = np.arange(hours[0], hours[-1] + 1, 15 * 60 * US, dtype=np.int64)
    block: dict[str, Any] = {"time": [_iso(int(t)) for t in quarter]}
    for variable in local.OPENMETEO_VARIABLES:
        values = np.asarray(hourly[variable], dtype=float)
        block[variable] = [
            round(float(v), 2)
            for v in np.interp(quarter.astype(float), hours.astype(float), values)
        ]
    moved = copy.deepcopy(answer)
    moved["minutely_15"] = block
    return moved


def _meters(fixture: dict[str, Any], until_us: int) -> dict[str, list[list[float]]]:
    readings = [[_us(t), float(v)] for t, v in fixture["pv_meter_kwh"] if _us(t) <= until_us]
    return {"pv_meter": readings}


# --------------------------------------------------------------------------------------
# Stand-ins
# --------------------------------------------------------------------------------------


def _datetime(us: int) -> Any:
    return to_datetime(pd.Timestamp(us * 1000, tz="UTC").to_pydatetime(), in_timezone="UTC")


def _datetime_us(moment: Any) -> int:
    return int(pd.Timestamp(moment.isoformat()).tz_convert("UTC").value // 1000)


class _Measurement:
    """The measurement store as the PV forecast asks it, over cumulative meters.

    A meter is a list of readings ``[us, kWh]``, ascending. ``keys_common_period`` is the
    latest first and the earliest last reading of the meters (``None`` for a meter
    without readings or meters without a common period), ``last_key`` the first meter
    whose last reading is that one. ``keys_valid_datetimes`` gives the stamps of
    ``start <= t < end``. ``meter_energy_kwh`` gives per slot of ``[start, end)`` (a last
    partial slot extended) the difference of the meter interpolated linearly at the slot
    bounds, NaN where a bound is outside the readings; ``fail`` makes it raise that
    ``ValueError``, as a pair ``[us, text]`` only for the period that starts then. Every
    question is noted in ``calls``.
    """

    def __init__(
        self,
        meters: dict[str, list[list[float]]],
        fail: Optional[str | list[Any]],
        zone: str = "UTC",
    ) -> None:
        self.meters = meters
        self.fail = fail
        self.zone = zone
        self.calls: list[list[Any]] = []

    async def keys_common_period(self, keys: list[str], consumer: str) -> Optional[MeterPeriod]:
        self.calls.append(["keys_common_period", list(keys), consumer])
        firsts: list[int] = []
        lasts: list[tuple[int, str]] = []
        for key in keys:
            readings = self.meters.get(key) or []
            if not readings:
                return None
            firsts.append(int(readings[0][0]))
            lasts.append((int(readings[-1][0]), key))
        first = max(firsts)
        last = min(stamp for stamp, _ in lasts)
        if first >= last:
            return None
        last_key = next(key for stamp, key in lasts if stamp == last)
        # keys_first_datetime and keys_last_datetime return the installation's zone.
        return MeterPeriod(
            first=_datetime(first).in_timezone(self.zone),
            last=_datetime(last).in_timezone(self.zone),
            last_key=last_key,
        )

    async def keys_valid_datetimes(
        self, keys: list[str], start_datetime: Any, end_datetime: Any
    ) -> dict[str, list[Any]]:
        start, end = _datetime_us(start_datetime), _datetime_us(end_datetime)
        self.calls.append(["keys_valid_datetimes", list(keys), start, end])
        return {
            key: [_datetime(int(t)) for t, _ in self.meters.get(key) or [] if start <= int(t) < end]
            for key in keys
        }

    async def meter_energy_kwh(
        self, keys: list[str], start_datetime: Any, end_datetime: Any, interval: Any
    ) -> dict[str, np.ndarray]:
        start, end = _datetime_us(start_datetime), _datetime_us(end_datetime)
        step = int(round(interval.total_seconds())) * US
        self.calls.append(["meter_energy_kwh", list(keys), start, end, step])
        failing, text = self.fail if isinstance(self.fail, list) else (start, self.fail)
        if text is not None and failing == start:
            raise ValueError(text)
        count = -(-(end - start) // step)
        bounds = start + step * np.arange(count + 1, dtype=np.int64)
        result: dict[str, np.ndarray] = {}
        for key in keys:
            readings = np.asarray(self.meters.get(key) or [[0, np.nan]], dtype=float)
            stamps, values = readings[:, 0], readings[:, 1]
            at = np.interp(bounds.astype(float), stamps, values)
            covered = (bounds >= stamps[0]) & (bounds <= stamps[-1])
            at = np.where(covered, at, np.nan)
            result[key] = at[1:] - at[:-1]
        return result

    async def cumulative_meter_intervals(
        self, keys: list[str], windows: list[tuple[Any, Any, int]]
    ) -> list[Any]:
        """The conversion shared by calibration and snow, noted as one per window."""
        results: list[Any] = []
        for start, end, seconds in windows:
            try:
                results.append(
                    await self.meter_energy_kwh(keys, start, end, pd.Timedelta(seconds=seconds))
                )
            except ValueError as error:
                results.append(error)
        return results

    @staticmethod
    def intervals_to_kwh(slots: np.ndarray) -> np.ndarray:
        return slots

    def report_conversion_failure(self, consumer: str, message: str) -> None:
        self.calls.append(["report_conversion_failure", consumer, message])

    def clear_conversion_failure(self, consumer: str) -> None:
        self.calls.append(["clear_conversion_failure", consumer])


def _settings(settings: dict[str, Any]) -> Any:
    return local.PVForecastAkkudoktorLocalCommonSettings(**settings)


def _config(
    settings: Optional[dict[str, Any]],
    planes: list[dict[str, Any]],
    place: dict[str, Any],
    keys: Optional[list[str]],
) -> types.SimpleNamespace:
    """The configuration the provider reads; ``settings`` None is no ``akkudoktor`` entry."""
    built = [pvforecast.PVForecastPlaneSetting(**plane) for plane in planes]
    return types.SimpleNamespace(
        general=types.SimpleNamespace(
            latitude=place.get("latitude"),
            longitude=place.get("longitude"),
            timezone=place.get("timezone"),
        ),
        prediction=types.SimpleNamespace(
            hours=place.get("hours"), historic_hours=place.get("historic_hours")
        ),
        pvforecast=types.SimpleNamespace(
            planes=built,
            akkudoktor=None if settings is None else _settings(settings),
            provider="PVForecastAkkudoktor",
        ),
        measurement=types.SimpleNamespace(pv_production_emr_keys=keys),
    )


def _undecorated(wrapper: Any) -> Any:
    """The function ``cache_request`` wrapped: the cell of the wrapper's closure that holds it.

    ``cache_in_file`` keeps the function in the closure of its wrapper without
    ``functools.wraps``; the stand-in calls it directly, so no answer is cached.
    """
    for cell in wrapper.__closure__ or ():
        value = cell.cell_contents
        if inspect.isfunction(value) and value.__name__ == "_request_local_forecast":
            return value
    raise RuntimeError("no _request_local_forecast in the closure of its wrapper")


_UNWRAPPED_REQUEST = _undecorated(local.PVForecastAkkudoktorLocal._request_local_forecast)


class _Local:
    """The methods of ``PVForecastAkkudoktorLocal`` on a configuration namespace."""

    _settings = local.PVForecastAkkudoktorLocal._settings
    provider_id = local.PVForecastAkkudoktorLocal.provider_id
    _horizon_days = local.PVForecastAkkudoktorLocal._horizon_days
    _calibration_lookback_days = local.PVForecastAkkudoktorLocal._calibration_lookback_days
    _fetch_open_meteo = local.PVForecastAkkudoktorLocal._fetch_open_meteo
    _weather_frame = local.PVForecastAkkudoktorLocal._weather_frame
    _fill_irradiance_gaps = local.PVForecastAkkudoktorLocal._fill_irradiance_gaps
    _snow_weather = local.PVForecastAkkudoktorLocal._snow_weather
    _horizon_elevation = staticmethod(local.PVForecastAkkudoktorLocal._horizon_elevation)
    _tracked_orientation = staticmethod(local.PVForecastAkkudoktorLocal._tracked_orientation)
    _plane_power = local.PVForecastAkkudoktorLocal._plane_power
    _plane_power_and_poa = local.PVForecastAkkudoktorLocal._plane_power_and_poa
    _forecast_frame = local.PVForecastAkkudoktorLocal._forecast_frame
    _installed_ac_capacity_w = local.PVForecastAkkudoktorLocal._installed_ac_capacity_w
    _plant_peak_power_w = local.PVForecastAkkudoktorLocal._plant_peak_power_w
    _row_start_index = local.PVForecastAkkudoktorLocal._row_start_index
    _pv_measurement_window = local.PVForecastAkkudoktorLocal._pv_measurement_window
    _calibration_interval_minutes = local.PVForecastAkkudoktorLocal._calibration_interval_minutes
    _fit_azimuth_factors = local.PVForecastAkkudoktorLocal._fit_azimuth_factors
    _meter_grid = local.PVForecastAkkudoktorLocal._meter_grid
    _shared_meter_grids = local.PVForecastAkkudoktorLocal._shared_meter_grids
    _pv_production_total_kwh = local.PVForecastAkkudoktorLocal._pv_production_total_kwh
    _fit_calibration = local.PVForecastAkkudoktorLocal._fit_calibration
    _interpolate_azimuth_factors = staticmethod(
        local.PVForecastAkkudoktorLocal._interpolate_azimuth_factors
    )
    _apply_calibration = staticmethod(local.PVForecastAkkudoktorLocal._apply_calibration)
    _simulate_snow_coverage = staticmethod(local.PVForecastAkkudoktorLocal._simulate_snow_coverage)
    _snow_observations = local.PVForecastAkkudoktorLocal._snow_observations
    _apply_snow = local.PVForecastAkkudoktorLocal._apply_snow
    _holds_usable_forecast = local.PVForecastAkkudoktorLocal._holds_usable_forecast
    _update_local_data = local.PVForecastAkkudoktorLocal._update_local_data
    _replace_forecast = local.PVForecastAkkudoktorLocal._replace_forecast
    _drop_off_grid_records = local.PVForecastAkkudoktorLocal._drop_off_grid_records
    _report_irradiance_gap = local.PVForecastAkkudoktorLocal._report_irradiance_gap
    _measured_key = None
    record_keys_writable = ("date_time", "pvforecast_dc_power", "pvforecast_ac_power")

    def __init__(
        self,
        config: types.SimpleNamespace,
        ems_start_us: int,
        measurement: _Measurement,
        records: Optional[dict[int, dict[str, Any]]] = None,
    ) -> None:
        self.config = config
        self.ems_start_datetime = _datetime(ems_start_us)
        self.measurement = measurement
        self._stale_calibration_reported_end = None
        self._stale_snow_reported_end = None
        self._irradiance_gap_reported = None
        self.records: dict[int, dict[str, Any]] = dict(records or {})
        self.update_datetime: Any = None

    def _request_local_forecast(self, force_update: Optional[bool] = False) -> Any:
        return _UNWRAPPED_REQUEST(self)

    async def update_value(self, date: Any, values: dict[str, Any]) -> None:
        self.records.setdefault(_datetime_us(date), {}).update(values)

    async def key_to_lists(
        self, key: str, start_datetime: Any = None, end_datetime: Any = None, dropna: bool = True
    ) -> tuple[list[Any], list[Any]]:
        start = None if start_datetime is None else _datetime_us(start_datetime)
        dates, values = [], []
        for stamp in sorted(self.records):
            value = self.records[stamp].get(key)
            if start is not None and stamp < start:
                continue
            if dropna and (value is None or (isinstance(value, float) and np.isnan(value))):
                continue
            dates.append(_datetime(stamp))
            values.append(value)
        return dates, values

    async def key_to_raw_series(self, key: str, dropna: bool = True) -> pd.Series:
        rows = [
            (_datetime(stamp), np.nan if row.get(key) is None else float(row[key]))
            for stamp, row in sorted(self.records.items())
        ]
        index = pd.to_datetime([stamp for stamp, _ in rows], utc=True)
        series = pd.Series([value for _, value in rows], index=index, dtype=float)
        return series.dropna() if dropna else series

    async def key_delete_by_datetime(
        self, key: str, start_datetime: Any, end_datetime: Any
    ) -> None:
        for stamp, row in self.records.items():
            if _datetime_us(start_datetime) <= stamp < _datetime_us(end_datetime):
                row[key] = None

    async def delete_by_datetime(self, start_datetime: Any, end_datetime: Any) -> None:
        start, end = _datetime_us(start_datetime), _datetime_us(end_datetime)
        self.records = {t: row for t, row in self.records.items() if not start <= t < end}

    async def max_datetime(self) -> Any:
        if not self.records:
            return None
        return _datetime(max(self.records)).in_timezone(self.config.general.timezone)


# --------------------------------------------------------------------------------------
# Network, clocks and sleep
# --------------------------------------------------------------------------------------


@contextlib.contextmanager
def _pinned(fixtures: list[dict[str, Any]], now_us: int) -> Iterator[dict[str, Any]]:
    """Answer requests from ``fixtures``, freeze the clocks at ``now_us``, note sleeps."""
    from parity.rest import harness
    from parity.targets import datetimeutil as datetimeutil_target

    noted: dict[str, Any] = {"sleeps": []}
    saved_send = requests.adapters.HTTPAdapter.send
    saved_socket = (socket.getaddrinfo, socket.socket.connect, socket.socket.connect_ex)
    saved_time = local.time
    harness.PINS.outgoing = []
    harness.PINS.unanswered = []
    local.time = types.SimpleNamespace(sleep=lambda seconds: noted["sleeps"].append(seconds))  # type: ignore[assignment]
    try:
        harness._pin_network([harness.Fixture.from_json(item) for item in fixtures])
        with datetimeutil_target.frozen_process(now_us):
            yield noted
    finally:
        local.time = saved_time
        requests.adapters.HTTPAdapter.send = saved_send  # type: ignore[method-assign]
        socket.getaddrinfo, socket.socket.connect, socket.socket.connect_ex = saved_socket  # type: ignore[method-assign]
        noted["outgoing"] = list(harness.PINS.outgoing)


def _answer(body: Any, status: int = 200) -> list[dict[str, Any]]:
    text = body if isinstance(body, str) else json.dumps(body)
    return [
        {
            "method": "GET",
            "url": local.OPENMETEO_URL,
            "status": status,
            "headers": [["content-type", "application/json"]],
            "body": text,
        }
    ]


# --------------------------------------------------------------------------------------
# Results
# --------------------------------------------------------------------------------------


def _index_us(index: pd.Index) -> np.ndarray:
    return np.asarray(
        pd.DatetimeIndex(index).tz_convert("UTC").as_unit("us").to_numpy(dtype="datetime64[us]"),
        dtype=np.int64,
    ).copy()


def _frame_columns(frame: pd.DataFrame) -> dict[str, Any]:
    columns: dict[str, Any] = {"index": _index_us(frame.index)}
    for name in frame.columns:
        values = frame[name].to_numpy()
        columns[str(name)] = (
            values.astype(bool) if values.dtype == bool else values.astype(float, copy=True)
        )
    return columns


def _calls(measurement: _Measurement) -> list[Any]:
    """The questions by operation: calibration and snow may ask in turn or at once."""
    return sorted(copy.deepcopy(measurement.calls), key=lambda call: call[0])


# --------------------------------------------------------------------------------------
# The functions of the cases
# --------------------------------------------------------------------------------------


def horizon_days(settings: Optional[dict[str, Any]], place: dict[str, Any]) -> list[int]:
    """``_horizon_days()``: forecast and past days of the request."""
    provider: Any = _Local(_config(settings, PLANES, place, None), 0, _Measurement({}, None))
    return list(provider._horizon_days())


def request_local_forecast(
    settings: Optional[dict[str, Any]],
    place: dict[str, Any],
    fixtures: list[dict[str, Any]],
) -> dict[str, Any]:
    """Record the response keys or error, outgoing requests and retry delays."""
    provider: Any = _Local(_config(settings, PLANES, place, None), 0, _Measurement({}, None))
    outcome: dict[str, Any]
    with _pinned(fixtures, 0) as noted, messages() as logged:
        try:
            data = provider._request_local_forecast()
            outcome = {"keys": [str(key) for key in data]}
        except Exception as error:  # noqa: BLE001 - every exception is a result here
            outcome = {"raised": [type(error).__name__, str(error)]}
    return {
        **outcome,
        "outgoing": noted["outgoing"],
        "sleeps": noted["sleeps"],
        "messages": logged,
    }


def weather_frame(settings: dict[str, Any], data: Any) -> dict[str, Any]:
    """``_weather_frame(data)``: the weather columns on the UTC index."""
    provider: Any = _Local(_config(settings, PLANES, {}, None), 0, _Measurement({}, None))
    with messages() as logged:
        frame = provider._weather_frame(data)
    return {**_frame_columns(frame), "messages": logged}


def plane_power(
    settings: dict[str, Any], plane: dict[str, Any], place: dict[str, Any], data: Any
) -> dict[str, Any]:
    """``_plane_power`` of one plane on the weather and geometry of ``_forecast_frame``."""
    import pvlib

    provider: Any = _Local(_config(settings, [plane], place, None), 0, _Measurement({}, None))
    weather = provider._weather_frame(data)
    location = pvlib.location.Location(
        latitude=float(place["latitude"]),
        longitude=float(place["longitude"]),
        tz="UTC",
        altitude=data.get("elevation"),
    )
    interval = pd.Timedelta(minutes=provider._settings.resolution_minutes)
    solar_times = pd.DatetimeIndex(weather.index) - interval / 2
    solpos = location.get_solarposition(solar_times)
    dni_extra = pd.Series(
        np.asarray(pvlib.irradiance.get_extra_radiation(solar_times), dtype=float),
        index=weather.index,
    )
    airmass = pd.Series(
        location.get_airmass(solar_times, solar_position=solpos)["airmass_relative"].to_numpy(),
        index=weather.index,
    )
    dc, ac = provider._plane_power(
        provider.config.pvforecast.planes[0],
        weather,
        solpos.set_axis(weather.index),
        dni_extra,
        airmass,
    )
    return {
        "dc_power": dc.to_numpy(dtype=float, copy=True),
        "ac_power": ac.to_numpy(dtype=float, copy=True),
    }


def forecast_frame(
    settings: dict[str, Any],
    planes: list[dict[str, Any]],
    place: dict[str, Any],
    data: str,
    ems_start_us: int,
    meters: dict[str, list[list[float]]],
    keys: Optional[list[str]],
    fail: Optional[str | list[Any]],
    calibrate: bool,
) -> dict[str, Any]:
    """``_forecast_frame(data, calibrate)``: the frame and what the store was asked."""
    measurement = _Measurement(meters, fail, place["timezone"])
    provider: Any = _Local(_config(settings, planes, place, keys), ems_start_us, measurement)
    with messages() as logged:
        frame = asyncio.run(provider._forecast_frame(json.loads(data), calibrate=calibrate))
    return {"frame": _frame_columns(frame), "calls": _calls(measurement), "messages": logged}


def fit_azimuth_factors(
    settings: dict[str, Any],
    modelled_kwh: np.ndarray,
    measured_kwh: np.ndarray,
    azimuth: np.ndarray,
    global_factor: float,
) -> np.ndarray:
    """``_fit_azimuth_factors``."""
    provider: Any = _Local(_config(settings, PLANES, {}, None), 0, _Measurement({}, None))
    return np.asarray(
        provider._fit_azimuth_factors(modelled_kwh, measured_kwh, azimuth, global_factor),
        dtype=float,
    )


def interpolate_azimuth_factors(azimuth: np.ndarray, factors: np.ndarray) -> np.ndarray:
    """``_interpolate_azimuth_factors``."""
    return np.asarray(_Local._interpolate_azimuth_factors(azimuth, factors), dtype=float)


def apply_calibration(
    index_us: np.ndarray,
    dc_power: np.ndarray,
    ac_power: np.ndarray,
    solar_azimuth: np.ndarray,
    factors: np.ndarray,
    ac_cap_w: float,
    global_factor: Optional[float],
    timezone: Optional[str],
    irradiance_unknown: np.ndarray,
) -> dict[str, Any]:
    """``_apply_calibration`` of a frame on a UTC index of ``index_us``."""
    frame = pd.DataFrame(
        {
            "dc_power": dc_power,
            "ac_power": ac_power,
            "solar_azimuth": solar_azimuth,
            "irradiance_unknown": irradiance_unknown,
        },
        index=pd.DatetimeIndex(index_us * 1000, tz="UTC").as_unit("us"),
    )
    result = _Local._apply_calibration(
        frame, factors, ac_cap_w, global_factor=global_factor, timezone=timezone
    )
    return {
        "dc_power": result["dc_power"].to_numpy(dtype=float, copy=True),
        "ac_power": result["ac_power"].to_numpy(dtype=float, copy=True),
    }


def slot_window(
    interval_minutes: int, lookback_start_us: int, last_us: int, earliest_us: list[int]
) -> Optional[list[int]]:
    """``_slot_window`` of UTC moments: the bounds of the window, or None."""
    window = local._slot_window(
        interval_minutes,
        _datetime(lookback_start_us),
        _datetime(last_us),
        [_datetime(moment) for moment in earliest_us],
    )
    if window is None:
        return None
    return [_datetime_us(window.start_datetime), _datetime_us(window.end_datetime)]


def fit_calibration(
    settings: dict[str, Any],
    planes: list[dict[str, Any]],
    place: dict[str, Any],
    frame: dict[str, Any],
    ems_start_us: int,
    meters: dict[str, list[list[float]]],
    keys: Optional[list[str]],
    fail: Optional[str],
) -> dict[str, Any]:
    """``_fit_calibration(frame, pv_window)`` with the window the store gives."""
    measurement = _Measurement(meters, fail, place["timezone"])
    provider: Any = _Local(_config(settings, planes, place, keys), ems_start_us, measurement)
    columns = {name: values for name, values in frame.items() if name != "index"}
    model = pd.DataFrame(
        columns, index=pd.DatetimeIndex(np.asarray(frame["index"]) * 1000, tz="UTC").as_unit("us")
    )
    window = asyncio.run(provider._pv_measurement_window()) if keys else None
    with messages() as logged:
        result = asyncio.run(provider._fit_calibration(model, window))
    fitted = None if result is None else [float(result[0]), np.asarray(result[1], dtype=float)]
    return {"result": fitted, "calls": _calls(measurement), "messages": logged}


def simulate_snow_coverage(inputs: dict[str, Any]) -> dict[str, Any]:
    """``_simulate_snow_coverage``: coverage per plane and row and the corrections."""
    arguments = dict(inputs)
    observations = arguments.pop("observations", None)
    if observations is not None:
        observations = [(int(a), int(b), float(c)) for a, b, c in observations]
    coverage, corrections = _Local._simulate_snow_coverage(observations=observations, **arguments)
    return {"coverage": np.asarray(coverage, dtype=float), "corrections": int(corrections)}


def update_local_data(
    settings: Optional[dict[str, Any]],
    planes: list[dict[str, Any]],
    place: dict[str, Any],
    fixtures: list[dict[str, Any]],
    ems_start_us: int,
    now_us: int,
    meters: dict[str, list[list[float]]],
    keys: Optional[list[str]],
    records: list[list[Any]],
) -> dict[str, Any]:
    """``_update_local_data()``: the records afterwards, or the exception.

    ``records`` are the records before, ``[us, dc, ac]``. The result holds the records
    as ``[us, dc, ac]`` in time order, ``update_datetime`` (``None`` where the update ended
    before), what the store was asked, the requests sent and the sleeps.
    """
    measurement = _Measurement(meters, None, place["timezone"])
    before = {
        int(stamp): {"pvforecast_dc_power": dc, "pvforecast_ac_power": ac}
        for stamp, dc, ac in records
    }
    provider: Any = _Local(
        _config(settings, planes, place, keys), ems_start_us, measurement, before
    )
    raised = None
    with _pinned(fixtures, now_us) as noted, messages() as logged:
        try:
            asyncio.run(provider._update_local_data())
        except Exception as error:  # noqa: BLE001 - every exception is a result here
            raised = [type(error).__name__, str(error)]
    rows = [
        [
            stamp,
            provider.records[stamp].get("pvforecast_dc_power"),
            provider.records[stamp].get("pvforecast_ac_power"),
        ]
        for stamp in sorted(provider.records)
    ]
    updated = provider.update_datetime
    return {
        "raised": raised,
        "records": rows,
        "update_datetime": None if updated is None else updated.isoformat(),
        "calls": _calls(measurement),
        "outgoing": noted["outgoing"],
        "sleeps": noted["sleeps"],
        "messages": logged,
    }


def repeated_updates(
    settings: dict[str, Any],
    planes: list[dict[str, Any]],
    place: dict[str, Any],
    keys: list[str],
    steps: list[dict[str, Any]],
) -> list[list[list[str]]]:
    """What each ``_update_local_data()`` of one provider logs, with repeated warnings.

    A step has the ``fixtures``, the run start ``ems_start_us`` and the ``meters``.
    """
    provider: Any = _Local(_config(settings, planes, place, keys), 0, _Measurement({}, None))
    result = []
    for step in steps:
        provider.ems_start_datetime = _datetime(step["ems_start_us"])
        provider.measurement = _Measurement(step["meters"], None, place["timezone"])
        with (
            _pinned(step["fixtures"], step["ems_start_us"]),
            messages(REPEATED) as logged,
            contextlib.suppress(RuntimeError),
        ):
            asyncio.run(provider._update_local_data())
        result.append(logged)
    return result


class _PVLib:
    """Bind the reference to the prediction store's resampled weather and a record sink."""

    _update_data = pvlibprovider.PVForecastPVLib._update_data
    _calculate_pvlib_power = pvlibprovider.PVForecastPVLib._calculate_pvlib_power
    _get_model_power = pvlibprovider.PVForecastPVLib._get_model_power
    _get_model = pvlibprovider.PVForecastPVLib._get_model
    _find_closest_model = pvlibprovider.PVForecastPVLib._find_closest_model
    _warn_once = pvlibprovider.PVForecastPVLib._warn_once
    _weather_end = pvlibprovider.PVForecastPVLib._weather_end
    provider_id = pvlibprovider.PVForecastPVLib.provider_id

    def __init__(
        self,
        config: Any,
        start: Any,
        weather: pd.DataFrame,
        stamps: dict[str, list[int]],
        records: dict[int, dict[str, Optional[float]]],
    ) -> None:
        self.config = config
        self.ems_start_datetime = start
        self.prediction = self
        self.weather = weather
        self.stamps = stamps
        self.records = records
        self._weather_end_reported = None
        self.query: list[Any] = []
        self._warned_features: set[str] = set()

    async def keys_to_dataframe(self, **kw: Any) -> pd.DataFrame:
        self.query = [
            kw["keys"],
            _datetime_us(kw["start_datetime"]),
            _datetime_us(kw["end_datetime"]),
            int(kw["interval"].total_seconds()),
            kw["fill_method"],
            kw["resample_method"],
            kw["dropna"],
            kw["boundary"],
            kw["align_to_interval"],
        ]
        return self.weather

    async def key_to_raw_series(self, key: str, start_datetime: Any) -> pd.Series:
        """The stored values of the weather: only their instants count."""
        start = _datetime_us(start_datetime)
        stamps = [_datetime(t) for t in self.stamps[key] if t >= start]
        return pd.Series(1.0, index=pd.to_datetime(stamps, utc=True))

    async def key_delete_by_datetime(self, key: str, start_datetime: Any) -> None:
        for stamp, row in self.records.items():
            if stamp >= _datetime_us(start_datetime):
                row[key] = None

    async def _update_value(self, stamp: Any, key: str, value: float) -> None:
        self.records.setdefault(_datetime_us(stamp), {})[key] = value


@functools.cache
def _tables(archived: bool) -> tuple[pd.DataFrame, pd.DataFrame]:
    """Read the upstream test databases or merge the current CSVs in memory."""
    from parity.targets.pvlibmodel import _merged, _PVLIB_DATA

    def table(kind: str) -> pd.DataFrame:
        root = reference.source_checkout()
        if archived:
            # Not _load_cec_database: it builds a missing database in the configured folder.
            return pvlibprovider._read_cec_database(
                root / "tests" / "testdata" / "pvforecastpvlib" / f"cec_{kind}.pbz2"
            )
        data = root / "src" / "akkudoktoreos" / "data"
        return _merged(
            [
                path.read_text(encoding="utf-8")
                for path in (
                    data / f"cec_{kind}.csv",
                    _PVLIB_DATA / f"sam-library-cec-{kind}-2019-03-05.csv",
                    data / f"emhass_{kind}.csv",
                )
            ]
        )

    return table("modules"), table("inverters")


def _archive_csv(table: pd.DataFrame, model: str, keys: list[str]) -> str:
    """Supply the archived parameters losslessly to the Rust SAM reader.

    The test pickle predates the current CSVs and differs in the low bits.
    Only named-model cases use this subset. Rating lookups use all current rows.
    """
    header = ",".join(["Name", *keys])
    values = ",".join([model, *(repr(float(table[model][k])) for k in keys)])
    return f"{header}\nUnits\n[0]\n{values}\n"


def update_pvlib(
    planes: list[dict[str, Any]],
    place: dict[str, Any],
    weather: dict[str, Any],
    start_us: int,
    stamps: dict[str, list[int]],
    records: list[list[Any]],
) -> dict[str, Any]:
    """Record the prediction query and the records after PVForecastPVLib._update_data.

    ``stamps`` are the instants of the stored weather values, ``records`` the records
    before, ``[us, dc, ac]``.
    """
    index = pd.DatetimeIndex(weather["index"] * 1000, tz="UTC").as_unit("us")
    frame = pd.DataFrame({k: v for k, v in weather.items() if k != "index"}, index=index)
    config = _config(None, planes, place, None)
    config.weather = types.SimpleNamespace(provider="OpenMeteo")
    provider: Any = _PVLib(
        config,
        _datetime(start_us).in_timezone(place["timezone"]),
        frame,
        stamps,
        {t: {"pvforecast_dc_power": dc, "pvforecast_ac_power": ac} for t, dc, ac in records},
    )
    raised = None
    modules, inverters = _tables("archive" in place)
    with (
        messages() as logged,
        mock.patch.object(pvlibprovider, "_cec_modules", return_value=modules),
        mock.patch.object(pvlibprovider, "_cec_inverters", return_value=inverters),
    ):
        try:
            asyncio.run(provider._update_data())
        except Exception as error:  # noqa: BLE001 - every exception is a result here
            raised = [type(error).__name__, str(error)]
    return {
        "raised": raised,
        "query": provider.query,
        "records": [
            [t, r["pvforecast_dc_power"], r["pvforecast_ac_power"]]
            for t, r in sorted(provider.records.items())
        ],
        "messages": logged,
    }


def repeated_pvlib(
    planes: list[dict[str, Any]],
    place: dict[str, Any],
    weather: dict[str, Any],
    start_us: int,
    steps: list[dict[str, list[int]]],
) -> list[list[list[str]]]:
    """What each ``PVForecastPVLib._update_data`` of one provider logs, by stored instants."""
    index = pd.DatetimeIndex(weather["index"] * 1000, tz="UTC").as_unit("us")
    frame = pd.DataFrame({k: v for k, v in weather.items() if k != "index"}, index=index)
    config = _config(None, planes, place, None)
    config.weather = types.SimpleNamespace(provider="OpenMeteo")
    start = _datetime(start_us).in_timezone(place["timezone"])
    provider: Any = _PVLib(config, start, frame, {}, {})
    modules, inverters = _tables("archive" in place)
    result = []
    with (
        mock.patch.object(pvlibprovider, "_cec_modules", return_value=modules),
        mock.patch.object(pvlibprovider, "_cec_inverters", return_value=inverters),
    ):
        for stamps in steps:
            provider.stamps = stamps
            with messages(REPEATED) as logged:
                asyncio.run(provider._update_data())
            result.append(logged)
    return result


def solar_features(index_us: np.ndarray, zone: str) -> dict[str, Any]:
    """Solar angles and fractional hours of the same instants in the given zone."""
    index = pd.DatetimeIndex(index_us * 1000, tz="UTC").as_unit("us").tz_convert(zone)
    frame = pvlibprovider.PVForecastPVLib.compute_solar_angles(
        pd.DataFrame(index=index), 52.52, 13.405
    )
    return _frame_columns(pvlibprovider.PVForecastPVLib.add_cyclic_hour_features(frame))


def _short(answer: dict[str, Any], n: int) -> dict[str, Any]:
    return {
        "elevation": answer["elevation"],
        "hourly": {k: v[:n] for k, v in answer["hourly"].items()},
    }


def _pvlib_cases() -> list[Case]:
    from parity.targets.pvlibmodel import _altitude_raw

    feature = Case(
        "pvlocal/solar_features",
        solar_features,
        "Solar position and cyclic time across the autumn fold.",
    )
    update = Case(
        "pvlocal/update_pvlib",
        update_pvlib,
        "PVLib on the prediction store's quarter hours, with the CEC fixtures, up to the end of "
        "the weather data.",
    )
    plane = dict(
        surface_tilt=7.0,
        surface_azimuth=170.0,
        module_model="AXITEC_AC_410MH_144S",
        inverter_model="Sungrow__SH25T",
        inverter_paco=10000,
        modules_per_string=12,
        strings_per_inverter=1,
    )
    place = dict(
        latitude=52.52,
        longitude=13.405,
        timezone=TIMEZONE,
        hours=48,
        altitude_raw=_altitude_raw(52.52, 13.405),
    )
    modules, inverters = _tables(True)
    archived = dict(
        place,
        archive=[
            _archive_csv(
                modules,
                "AXITEC_AC_410MH_144S",
                ["STC", "alpha_sc", "a_ref", "I_L_ref", "I_o_ref", "R_sh_ref", "R_s", "Adjust"],
            ),
            _archive_csv(
                inverters,
                "Sungrow__SH25T",
                ["Paco", "Pdco", "Vdco", "Pso", "C0", "C1", "C2", "C3", "Pnt"],
            ),
        ],
    )
    for source in ("brightsky", "openmeteo"):
        rows = _testdata(f"weatherforecast_{source}_2.json")["records"][:49]
        times = [_us(r["date_time"]) for r in rows]
        temp, wind, ghi, dhi, dni = (
            [r["weather_" + key] for r in rows]
            for key in ("temp_air", "wind_speed", "ghi", "dhi", "dni")
        )
        label = source
        grid = np.arange(times[0], times[-1], HOUR_US // 4, dtype=np.int64)
        weather = {"index": grid}
        for key, values in zip(
            ("temp_air", "wind_speed", "ghi", "dhi", "dni"), (temp, wind, ghi, dhi, dni)
        ):
            weather["weather_" + key] = np.interp(
                grid, times, np.nan_to_num(np.asarray(values, dtype=float))
            )
        feature.call(label, grid, TIMEZONE)
        stored = {"weather_" + key: list(times) for key in ("temp_air", "ghi", "dni", "dhi")}
        update.call(label, [plane], archived, weather, times[0], stored, [])
        update.call(label + " current", [plane], place, weather, times[0], stored, [])
        update.call(
            label + " shared",
            [
                dict(plane, inverter_paco=2500),
                dict(plane, inverter_paco=2500, surface_azimuth=270.0),
            ],
            archived,
            weather,
            times[0],
            stored,
            [],
        )

    def call(label: str, planes: list[dict[str, Any]], **stamps: list[int]) -> None:
        after = [[times[i], 100.0 + i, 90.0 + i] for i in (0, 5, 30, 48)]
        update.call(label, planes, place, weather, times[0], {**stored, **stamps}, after)

    call("no plane", [])
    call("missing module", [dict(plane, module_model=None)])
    call("unknown module", [dict(plane, module_model="unknown")])
    call("weather ends within the horizon", [plane], weather_dni=times[:30])
    call("gaps before the last value", [plane], weather_ghi=[*times[:20], times[25], times[31]])
    call("one value the day before", [plane], weather_dhi=[times[0] - 20 * HOUR_US])
    call("one value ends in the horizon", [plane], weather_dhi=[times[6]])
    call("only older values", [plane], weather_temp_air=[times[0] - 25 * HOUR_US])
    call("weather covers the horizon exactly", [plane], weather_ghi=times[:48])
    # The ends are compared by their local time: 02:00 occurs twice, the first of both counts.
    midnight = _us("2026-10-25T00:00:00+02:00")
    autumn = {**weather, "index": grid - times[0] + midnight}
    quarter = HOUR_US // 4
    for label, first, others in (
        ("first end in the repeated hour", 12, 8),
        ("other ends in the repeated hour", 8, 12),
        ("later moment with an earlier local time", 10, 12),
    ):
        update.call(
            label,
            [plane],
            place,
            autumn,
            midnight,
            {
                key: [
                    midnight + i * quarter
                    for i in range(first if key == "weather_temp_air" else others)
                ]
                for key in stored
            },
            [],
        )
    update.call(
        "ratings",
        [dict(plane, module_model="410", inverter_model="10000")],
        place,
        weather,
        times[0],
        stored,
        [],
    )
    repeat = Case(
        "pvlocal/repeated_pvlib",
        repeated_pvlib,
        "The messages of successive updates: a warning once, then DEBUG, and again after recovery.",
    )
    ends = {**stored, "weather_dni": times[:30]}
    repeat.call(
        "end of the weather and ignored settings",
        [
            dict(plane, userhorizon=[0.0, 10.0], optimalangles=True, albedo=None),
            dict(plane, trackingtype=1, albedo=None),
        ],
        place,
        weather,
        times[0],
        [
            copy.deepcopy(step)
            for step in (ends, ends, {**stored, "weather_dni": times[:31]}, stored, ends)
        ],
    )
    weather["weather_ghi"][0] = np.nan
    update.call("missing weather", [plane], place, weather, times[0], stored, [])
    return [feature, update, repeat]


def record() -> list[Case]:
    """Record both providers, including the meter calls and the actual writes."""
    from parity.targets.pvlibmodel import _altitude_raw

    horizon = Case("pvlocal/horizon_days", horizon_days, "Prediction horizon and lookbacks.")
    request = Case(
        "pvlocal/request_local_forecast",
        request_local_forecast,
        "Open-Meteo query, retries and response validation.",
    )
    weather = Case(
        "pvlocal/weather_frame",
        weather_frame,
        "Weather ensembles, gaps, snow alignment and malformed responses.",
    )
    power = Case(
        "pvlocal/plane_power",
        plane_power,
        "Per-plane power, horizon, mounting, trackers and losses.",
    )
    forecast = Case(
        "pvlocal/forecast_frame", forecast_frame, "Snow, calibration, feedback and raw forecasts."
    )
    update = Case(
        "pvlocal/update_local_data",
        update_local_data,
        "Rounded records and fallback on request errors.",
    )
    place: dict[str, Any] = dict(
        latitude=LATITUDE,
        longitude=LONGITUDE,
        altitude_raw=_altitude_raw(LATITUDE, LONGITUDE),
        timezone=TIMEZONE,
        hours=48,
        historic_hours=48,
    )
    hourly = dict(resolution_minutes=60)
    winter = dict(resolution_minutes=60, snow_enabled=True)
    fit = dict(calibration_enabled=True, calibration_days=3, calibration_reference_days=9)
    overrides: Any
    for i, overrides in enumerate(
        (
            {},
            dict(hours=0, historic_hours=None),
            dict(hours=1, historic_hours=25),
            dict(hours=97),
            dict(hours=888, historic_hours=3333),
        )
    ):
        for j, s in enumerate(
            (
                None,
                winter,
                fit,
                dict(fit, calibration_outage_filter_enabled=False),
                dict(forecast_days=2, past_days=0),
            )
        ):
            horizon.call(f"window {i} settings {j}", s, {**place, **overrides})
    # The reserve is an hour and a slot.
    for hours in (46, 47):
        for minutes in (15, 60):
            horizon.call(
                f"{hours} hours of {minutes} minutes",
                dict(resolution_minutes=minutes),
                dict(place, hours=hours),
            )
    for status in (200, 400, 429, 500, 501, 502, 503, 504):
        request.call(str(status), hourly, place, _answer({"hourly": {}}, status))
    request.call("missing latitude", None, {}, [])
    request.call("missing block", None, place, _answer({"reason": "bad", "error": True}))
    request.call(
        "ensemble",
        dict(snow_enabled=True, weather_models=["icon_seamless", "gfs_seamless"]),
        place,
        _answer({"minutely_15": {}, "hourly": {}}),
    )
    request.call(
        "connection",
        winter,
        place,
        [{"url": local.OPENMETEO_URL, "method": "GET", "error": "connection"}],
    )
    for body in ("{", "null", "[]", "false", "12"):
        request.call("body " + body, None, place, _answer(body))
    feb = _testdata("pvforecast_snow_feb2026.json")
    nov = _testdata("pvforecast_snow_nov2026.json")
    small = _short(feb["openmeteo"], 24)
    weather.call("normal", winter, small)
    weather.call("hourly snow", dict(snow_enabled=True), _quarter_hours(small))
    weather.call("no hourly", dict(snow_enabled=True), {"minutely_15": small["hourly"]})
    for name in ("time", *local.OPENMETEO_VARIABLES, *local.OPENMETEO_SNOW_VARIABLES):
        variant = copy.deepcopy(small)
        del variant["hourly"][name]
        weather.call("missing " + name, winter, variant)
    for variant_id, values in enumerate(
        ([], ["bad"], [None], ["2026-01-01", "2026-01-01T01:00+02:00"])
    ):
        weather.call(f"time {variant_id}", hourly, {"hourly": {"time": values}})
    for variant_id, value in enumerate(
        ([1], None, "2.5", [None, "bad", "1.1", True] + [None] * 20)
    ):
        weather.call(
            f"temperature {variant_id}",
            hourly,
            {"hourly": dict(small["hourly"], temperature_2m=value)},
        )
    ensemble = copy.deepcopy(small)
    block = ensemble["hourly"]
    for name in (*local.OPENMETEO_VARIABLES, *local.OPENMETEO_SNOW_VARIABLES):
        values = block.pop(name)
        block[name + "_icon"] = [None if i % 4 == 0 else v for i, v in enumerate(values)]
        block[name + "_gfs"] = [None if i % 3 == 0 else float(i - 7) for i in range(len(values))]
    weather.call("ensemble", winter, ensemble)
    for i, model in enumerate(local.TRANSPOSITION_MODELS):
        for season, day in (
            ("winter", small),
            ("summer", _short(_moved(feb, 125, False)["openmeteo"], 24)),
        ):
            power.call(
                f"{model} {season}",
                dict(hourly, transposition_model=model, apply_iam=i % 2 == 0),
                dict(SHADED_PLANES[0], trackingtype=i),
                place,
                day,
            )
    for i, plane in enumerate(PLANES + SHADED_PLANES):
        power.call(f"plane {i}", {}, plane, place, _quarter_hours(small))
    keys = ["pv_meter"]
    for season, fixture, stamp in (
        ("feb", feb, "2026-02-21T08:00:00+01:00"),
        ("nov", nov, "2026-12-02T18:00:00+01:00"),
        ("summer", _moved(feb, 125, False), "2026-06-26T18:00:00+02:00"),
        ("spring", _moved(feb, 42, False), "2026-04-04T00:00:00Z"),
    ):
        start = _us(stamp)
        meters = _meters(fixture, start)
        answer = fixture["openmeteo"]
        for label, options, calibrate, fail in (
            ("clean", hourly, True, None),
            ("raw", winter, False, None),
            ("physical", dict(winter, snow_feedback_enabled=False), True, None),
            ("feedback", winter, True, None),
            ("fit", dict(hourly, **fit), True, None),
            ("combined", dict(winter, **fit), True, None),
            ("unshifted", dict(winter, **fit, shift_to_interval_start=False), True, None),
            ("conversion", dict(winter, **fit), True, "bad readings"),
        ):
            forecast.call(
                season + " " + label,
                options,
                PLANES,
                place,
                json.dumps(answer),
                start,
                meters,
                keys,
                fail,
                calibrate,
            )
        if season == "feb":
            # The longer period is the one of the calibration, the other one of the snow.
            for label, first in (("calibration", 1771023600), ("snow", 1771052400)):
                forecast.call(
                    f"{season} conversion for the {label} only",
                    dict(winter, **fit),
                    PLANES,
                    place,
                    json.dumps(answer),
                    start,
                    meters,
                    keys,
                    [first * US, "bad readings"],
                    True,
                )
        update.call(
            season,
            dict(winter, **fit),
            PLANES,
            place,
            _answer(answer),
            start,
            start,
            meters,
            keys,
            [],
        )
    quarter = _quarter_hours(_short(feb["openmeteo"], 72))
    start = _us("2026-02-17T00:00:00Z")
    for label, store, selected in (
        ("no keys", {}, None),
        ("empty", {}, keys),
        ("hourly meters", _meters(feb, start), keys),
    ):
        forecast.call(
            label,
            dict(fit, snow_enabled=True),
            SHADED_PLANES,
            place,
            json.dumps(quarter),
            start,
            store,
            selected,
            None,
            True,
        )
    gap = _short(feb["openmeteo"], 48)
    gap["elevation"] = 425.5
    for series in gap["hourly"].values():
        del series[8:11]
    forecast.call(
        "gap with elevation",
        winter,
        PLANES,
        place,
        json.dumps(gap),
        start,
        _meters(feb, start),
        keys,
        None,
        True,
    )
    for label, fixtures, records in (
        ("past", _answer({}, 503), [[start - 1_000_000, 100.0, 91.0]]),
        ("future", _answer({}, 503), [[start, 0.0, 0.0]]),
        ("no ac", _answer({}, 503), [[start, None, None]]),
        ("malformed", _answer("!"), [[start, None, 1.0]]),
        ("bad weather", _answer({"hourly": {}}), [[start, None, 1.0]]),
        ("missing block", _answer({}), []),
        ("replace", _answer(small), [[_us(small["hourly"]["time"][0] + "Z"), 30.0, 20.0]]),
    ):
        update.call(label, hourly, PLANES, place, fixtures, start, start, {}, None, records)
    update.call("no planes", None, [], place, [], start, start, {}, None, [])
    update.call(
        "quarter hours",
        None,
        SHADED_PLANES,
        place,
        _answer(_quarter_hours(small)),
        start,
        start,
        {},
        None,
        [],
    )
    _gap_cases(place, small, weather, forecast, update)
    return [
        horizon,
        request,
        weather,
        power,
        forecast,
        update,
        _repeat_case(place, feb),
        *_fit_cases(place),
        *_pvlib_cases(),
    ]


def _repeat_case(place: dict[str, Any], feb: dict[str, Any]) -> Case:
    """Gap, repetition, outage and recovery with one provider."""
    case = Case(
        "pvlocal/repeated_updates",
        repeated_updates,
        "The messages of successive updates: a warning once, then DEBUG.",
    )
    start = _us("2026-02-21T08:00:00+01:00")
    hours = feb["openmeteo"]["hourly"]["time"]
    position = next(i for i, t in enumerate(hours) if _us(t + "Z") >= start)
    whole = _answer(feb["openmeteo"])
    noon = _answer(_gapped(feb["openmeteo"], (position + 2, position + 6)))

    def step(fixtures: list[dict[str, Any]], hour: int, metered_until: int) -> dict[str, Any]:
        moment = start + hour * HOUR_US
        readings = _meters(feb, start + metered_until * HOUR_US)
        return dict(fixtures=copy.deepcopy(fixtures), ems_start_us=moment, meters=readings)

    fit = dict(calibration_enabled=True, calibration_days=3, calibration_reference_days=9)
    case.call(
        "gap, outage, silent meter",
        dict(resolution_minutes=60, snow_enabled=True, **fit),
        PLANES,
        place,
        ["pv_meter"],
        [
            step(noon, 0, 0),
            step(noon, 1, 0),
            step(_answer({}, 503), 2, 0),
            step(_answer({}, 400), 3, 0),
            step(whole, 4, 0),
            step(noon, 5, 0),
            step(whole, 25, 0),
            step(whole, 26, 0),
            step(whole, 26, 26),
            step(whole, 51, 26),
            step(_answer({}, 500), 24 * 30, 26),
        ],
    )
    return case


def _gapped(answer: dict[str, Any], *gaps: tuple[Any, ...]) -> dict[str, Any]:
    """The answer with null in ``[first, stop, *variables]`` of its finest block."""
    changed = copy.deepcopy(answer)
    block = changed.get("minutely_15") or changed["hourly"]
    for first, stop, *variables in gaps:
        for variable in variables or local.IRRADIANCE_VARIABLES:
            block[variable][first:stop] = [None] * len(block[variable][first:stop])
    return changed


def _gap_cases(
    place: dict[str, Any], small: dict[str, Any], weather: Case, forecast: Case, update: Case
) -> None:
    """Missing irradiance: at night, short and long by day, at the ends of the answer."""
    hourly = dict(resolution_minutes=60)
    start = _us(small["hourly"]["time"][0] + "Z")
    negative = copy.deepcopy(small)
    for variable in local.OPENMETEO_VARIABLES:
        negative["hourly"][variable][9:12] = [-1.5, -0.0, None]
    weather.call("negative and missing", hourly, negative)
    quarter = _quarter_hours(small)
    for label, gaps in (
        ("an hour", [(44, 48)]),
        ("an hour and a quarter", [(44, 49, "direct_normal_irradiance")]),
        ("night and sunrise", [(0, 30)]),
        ("sunset and night", [(60, 93)]),
        ("overlap", [(40, 43, "diffuse_radiation"), (42, 47, "shortwave_radiation")]),
    ):
        body = json.dumps(_gapped(quarter, *gaps))
        forecast.call("gap " + label, None, PLANES[1:2], place, body, start, {}, None, None, True)
    held = [[start + i * HOUR_US, 1000.0 + i, None if i == 11 else 900.0 + i] for i in range(24)]
    one_hour = _gapped(small, (11, 12, "shortwave_radiation"))
    three_hours = _gapped(small, (10, 13))
    finer = [[start + i * HOUR_US // 4, float(i), float(i)] for i in range(-9, 60)]
    for label, options, answer, records in (
        ("one missing hour", hourly, one_hour, []),
        ("gap without a former forecast", hourly, three_hours, []),
        ("gap keeps the former forecast", hourly, three_hours, held),
        ("no known row", hourly, _gapped(_midday(small), (0, 24)), held),
        ("hourly after quarter hours", hourly, small, finer),
        ("quarter hours after hourly", None, quarter, held),
    ):
        update.call(label, options, PLANES, place, _answer(answer), start, start, {}, None, records)
    # Snow that only slides off in the sun, which is missing on the last day.
    frost = _testdata("pvforecast_snow_feb2026.json")["openmeteo"]
    count = 4 * 24
    frost["hourly"] = {name: values[:count] for name, values in frost["hourly"].items()}
    frost["hourly"]["temperature_2m"] = [-1.0] * count
    frost["hourly"]["snowfall"] = [2.0 if i == 80 else 0.0 for i in range(count)]
    frost["hourly"]["snow_depth"] = [0.05] * count
    forecast.call(
        "snow in the unknown sun",
        dict(hourly, snow_enabled=True, snow_feedback_enabled=False),
        PLANES,
        place,
        json.dumps(_gapped(frost, (81, 88))),
        _us(frost["hourly"]["time"][0] + "Z"),
        {},
        None,
        None,
        True,
    )
    fit = dict(calibration_enabled=True, calibration_days=3, calibration_reference_days=9)
    for season, name, days, stamp in (
        ("feb", "pvforecast_snow_feb2026.json", 0, "2026-02-21T08:00:00+01:00"),
        ("summer", "pvforecast_snow_feb2026.json", 125, "2026-06-26T18:00:00+02:00"),
    ):
        fixture = _moved(_testdata(name), days, snow=days == 0)
        hours = fixture["openmeteo"]["hourly"]["time"]
        now = _us(stamp)
        position = next(i for i, t in enumerate(hours) if _us(t + "Z") >= now)
        gaps = [(position - 24 * back + 2, position - 24 * back + 5) for back in (1, 2, 3, 5)]
        body = json.dumps(_gapped(fixture["openmeteo"], *gaps, (position + 26, None)))
        for label, options in (
            ("fit", dict(hourly, **fit)),
            ("combined", dict(hourly, snow_enabled=True, **fit)),
            ("unshifted", dict(hourly, snow_enabled=True, shift_to_interval_start=False)),
        ):
            forecast.call(
                f"{season} {label} with gaps",
                options,
                PLANES,
                place,
                body,
                now,
                _meters(fixture, now),
                ["pv_meter"],
                None,
                True,
            )


def _midday(answer: dict[str, Any]) -> dict[str, Any]:
    """The daylight hours only."""
    return {
        "elevation": answer["elevation"],
        "hourly": {name: values[10:15] for name, values in answer["hourly"].items()},
    }


def _fit_gap_cases(place: dict[str, Any], fit: Case) -> None:
    """Fourteen June days with known hours on some of them, as in the upstream tests."""
    first = _us("2026-06-01T00:00:00+02:00")
    count = 14 * 24
    hour, day = np.arange(count) % 24, np.arange(count) // 24
    clear = np.where((hour > 5) & (hour < 20), np.sin((hour - 5) / 15 * np.pi), 0.0) * 9000.0
    clear = np.round(clear * (1.0 + 0.03 * np.cos(day * 1.7)), 3)
    shaded = np.where(hour < 15, 1.0, 0.3) * np.where(day < 7, 1.0, 0.8)
    unshaded = np.where(hour < 10, 1.0, 0.2)
    dull = np.where(np.isin(day, [9, 11, 13]), 0.08, 1.0)
    partial = np.select([day < 5, (day >= 10) & (day < 13)], [1.0, 0.5], 0.7)
    late, even = np.isin(day, [9, 10, 11, 12]), np.isin(day, [7, 9, 11, 13])
    scenarios: tuple[tuple[str, np.ndarray, np.ndarray, np.ndarray], ...] = (
        ("shaded known hours, consecutive days", clear, shaded, late & (hour < 16)),
        ("shaded known hours, every other day", clear, shaded, even & (hour < 16)),
        ("unshaded known hours", clear, unshaded, late & (hour >= 10)),
        ("partial outage", clear, partial, (day >= 10) & (hour >= 10) & (hour < 12)),
        ("outage with few known hours", clear, np.where(late, 0.2, 0.8), late & (hour < 17)),
        ("low yield", clear * dull, np.where(dull < 1, 0.4, 0.8), (dull < 1) & (hour < 8)),
        ("other known hours", clear, np.where(hour < 7, 0.0, 0.9), late & (hour >= 7)),
        ("every day", clear, partial, hour < 12),
    )
    stamps = [first + i * HOUR_US for i in range(count + 1)]
    for label, model, factor, unknown in scenarios:
        energy = np.cumsum([0.0, *np.round(model * factor / 1000.0, 4)])
        for options in (dict(calibration_days=7), dict(calibration_min_healthy_days=5)):
            fit.call(
                f"gap, {label}, {next(iter(options))}",
                dict(options, resolution_minutes=60, calibration_enabled=True),
                PLANES,
                place,
                dict(
                    index=np.array(stamps[:-1], dtype=np.int64),
                    # Too low where one variable is missing.
                    ac_power=np.where(unknown, model * 0.3, model),
                    solar_azimuth=hour * 15.0,
                    irradiance_unknown=unknown,
                ),
                stamps[-1],
                {"pv_meter": [[t, float(v)] for t, v in zip(stamps, energy)]},
                ["pv_meter"],
                None,
            )


def _fit_cases(place: dict[str, Any]) -> list[Case]:
    slots = Case(
        "pvlocal/slot_window", slot_window, "Snap complete UTC slots including before the epoch."
    )
    bins = Case(
        "pvlocal/fit_azimuth_factors",
        fit_azimuth_factors,
        "Azimuth priors, clips and renormalisation.",
    )
    interp = Case(
        "pvlocal/interpolate_azimuth_factors",
        interpolate_azimuth_factors,
        "Circular interpolation at north.",
    )
    apply = Case(
        "pvlocal/apply_calibration",
        apply_calibration,
        "Per-day energy and AC clipping across the clock change.",
    )
    fit = Case(
        "pvlocal/fit_calibration",
        fit_calibration,
        "Hourly and native fits, bridging outages and excluding snow.",
    )
    snow = Case(
        "pvlocal/simulate_snow_coverage",
        simulate_snow_coverage,
        "Sliding, confirmation, damping, thaw and recovery.",
    )
    for step in (15, 60):
        for i, (start, end, earliest) in enumerate(
            (
                (0, HOUR_US, []),
                (-HOUR_US + 1, HOUR_US + 10, [-HOUR_US]),
                (1, HOUR_US - 1, []),
                (0, 5 * HOUR_US, [1, HOUR_US + 1]),
            )
        ):
            slots.call(f"{step} grid {i}", step, start, end, earliest)
    rng = np.random.default_rng(814)
    azimuth = rng.uniform(-50, 410, 96)
    model = rng.uniform(0.1, 3.8, 96)
    actual = rng.uniform(0, 4.1, 96)
    first = _us("2026-03-28T15:00:00Z")
    index = first + np.arange(96, dtype=np.int64) * HOUR_US // 4
    for width in (0, 15, 37, 45, 80, 180):
        bins.call(
            str(width), dict(calibration_azimuth_bin_degrees=width), model, actual, azimuth, 0.87
        )
        factors = rng.uniform(0.5, 1.5, max(1, round(360 / (width or 360))))
        interp.call(str(width), np.array([np.nan, -1.0, 0.0, 1.0, 359.0, 360.0, 720.0]), factors)
        apply.call(
            str(width),
            index,
            model * 1100,
            model * 1000,
            azimuth,
            factors,
            2200.0 if width else 0.0,
            0.87 if width else None,
            TIMEZONE,
            np.zeros(96, dtype=bool),
        )
    apply.call(
        "unknown on the first local day",
        index,
        model * 1100,
        model * 1000,
        azimuth,
        np.array([0.6, 1.4, 0.9, 1.1]),
        0.0,
        0.87,
        TIMEZONE,
        np.arange(96) == 3,
    )
    for step in (15, 60):
        stamps = [first + i * step * 60 * US for i in range(24 * 60 // step * 7 + 1)]
        energy = np.cumsum(
            [0.0]
            + [
                (0.05 if i * step // 1440 in (2, 4) else 0.9) * step / 60
                for i in range(len(stamps) - 1)
            ]
        )
        readings = [[t, float(v)] for t, v in zip(stamps, energy)]
        frame = dict(
            index=np.array(stamps[:-1], dtype=np.int64),
            ac_power=np.full(len(stamps) - 1, 1000.0),
            solar_azimuth=np.arange(len(stamps) - 1, dtype=float) % 360,
            irradiance_unknown=np.zeros(len(stamps) - 1, dtype=bool),
        )
        options = dict(
            resolution_minutes=step,
            calibration_enabled=True,
            calibration_days=2,
            calibration_reference_days=8,
        )
        for label, extra, count in (
            ("too short", {}, 2),
            ("partial", {}, max(4, 720 // step)),
            ("all", {}, len(stamps)),
            ("no filter", dict(calibration_outage_filter_enabled=False), len(stamps)),
            (
                "seven local days span 167 hours",
                dict(calibration_outage_filter_enabled=False, calibration_days=7),
                len(stamps),
            ),
            ("no candidates", dict(calibration_min_healthy_days=15), len(stamps)),
            ("global", dict(calibration_azimuth_bin_degrees=0), len(stamps)),
        ):
            fit.call(
                f"{step} {label}",
                {**options, **extra},
                PLANES,
                place,
                frame,
                stamps[-1],
                {"pv_meter": readings[:count]},
                ["pv_meter"],
                None,
            )
        fit.call(
            f"{step} mixed",
            options,
            PLANES,
            place,
            frame,
            stamps[-1],
            {"a": readings, "b": copy.deepcopy(readings[::4])},
            ["a", "b"],
            None,
        )
        fit.call(
            f"{step} snow",
            options,
            PLANES,
            place,
            dict(frame, snow_possible=frame["solar_azimuth"] < 100),
            stamps[-1],
            {"pv_meter": readings},
            ["pv_meter"],
            None,
        )
    # Two low-production days surround a cloudy day. Distinct from the DST
    # window above, these intervals start exactly at local midnight.
    stamps = [_us("2026-01-01T00:00:00+01:00") + i * HOUR_US for i in range(7 * 24 + 1)]
    daily = [1.0, 0.9, 0.1, 0.7, 0.1, 1.1, 0.95]
    energy = np.cumsum([0.0] + [v for v in daily for _ in range(24)])
    fit.call(
        "bridge low days",
        dict(resolution_minutes=60, calibration_enabled=True, calibration_days=7),
        PLANES,
        place,
        dict(
            index=np.array(stamps[:-1], dtype=np.int64),
            ac_power=np.full(168, 1000.0),
            solar_azimuth=np.full(168, 150.0),
            irradiance_unknown=np.zeros(168, dtype=bool),
        ),
        stamps[-1],
        {"pv_meter": [[t, float(v)] for t, v in zip(stamps, energy)]},
        ["pv_meter"],
        None,
    )
    _fit_gap_cases(place, fit)
    for i, obs in enumerate(
        (
            None,
            [[0, 1, 1.0]],
            [[1, 2, 0.01], [3, 4, 0.0]],
            [[0, 2, 2.0], [3, 4, 0.0], [5, 7, 0.2]],
            [[2, 4, 0.0], [4, 5, 1.5], [6, 7, 0.0]],
        )
    ):
        snow.call(
            str(i),
            dict(
                snowfall_cm=np.array([1.0] + [0.0] * 11),
                snow_depth_cm=np.array([2.0] * 5 + [0.0] * 7),
                temp_air=np.linspace(-4, 6, 12),
                poa_global=rng.uniform(0, 500, (2, 12)),
                surface_tilt=np.array([[30.0] * 12, [60.0] * 12]),
                interval_hours=1.0,
                threshold_snowfall=0.5,
                threshold_depth=1.0,
                clear_ac_w=np.full((2, 12), 750.0),
                observations=obs,
                installed_ac_w=2000.0,
                feedback_memory_hours=2.0,
            ),
        )
    return [slots, bins, interp, apply, fit, snow]
