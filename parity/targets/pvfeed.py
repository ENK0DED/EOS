"""Golden cases of the PV forecast providers that ask a service (``eos-pvfeed``).

``update_data`` runs ``_update_data`` of a provider of ``akkudoktoreos/prediction``
with the harness of ``parity/feedharness.py``: a fresh instance, the stand-in
configuration of ``setup`` and ``settings`` (``PVForecastCommonSettings``), the answers
of ``fixtures`` for every outgoing request, records ``before`` written first. It returns
the exception (class and text) or ``None``, the records afterwards as columns and the
outgoing requests. ``draws`` are the values ``random.uniform`` of
``pvforecastakkudoktor.py`` returns, one per call; ``environ`` is ``os.environ`` of
``homeassistantaccess.py``.

The answers: ``tests/testdata/pv_forecast_input_1.json`` and
``pv_forecast_input_single_plane.json`` (Akkudoktor), the shapes of the upstream tests
for Forecast.Solar, pvnode, Solcast, VRM and Home Assistant, and variants derived from
them (an error status, no network, an invalid body, missing fields, ``null``, wrong
types, an empty list, a change of the clock, a gap, duplicates, out of order). The
locations are those of the upstream tests.
"""

import copy
import json
from pathlib import Path
from types import SimpleNamespace
from typing import Any, Optional

import numpy as np

from akkudoktoreos.config import homeassistantaccess
from akkudoktoreos.prediction import pvforecastakkudoktor
from akkudoktoreos.prediction.pvforecast import PVForecastCommonSettings
from akkudoktoreos.prediction.pvforecastakkudoktor import PVForecastAkkudoktor
from akkudoktoreos.prediction.pvforecastforecastsolar import PVForecastForecastSolar
from akkudoktoreos.prediction.pvforecasthomeassistant import PVForecastHomeAssistant
from akkudoktoreos.prediction.pvforecastpvnode import PVForecastPVNode
from akkudoktoreos.prediction.pvforecastsolcast import PVForecastSolcast
from akkudoktoreos.prediction.pvforecastvrm import PVForecastVrm
from akkudoktoreos.utils.datetimeutil import to_datetime
from parity import reference
from parity.case import Case
from parity.feedharness import body_array, failing, reply, run_update
from parity.targets.datetimeutil import _context, frozen_process

SEED = 20261228
BERLIN = "Europe/Berlin"
# 2024-10-06T00:00:00+02:00, the first hour of the Akkudoktor answers.
NOW_US = 1_728_165_600_000_000

PV_KEYS = ["pvforecast_dc_power", "pvforecast_ac_power"]
AKKUDOKTOR_KEYS = [
    *PV_KEYS,
    "pvforecastakkudoktor_ac_power_measured",
    "pvforecastakkudoktor_wind_speed_10m",
    "pvforecastakkudoktor_temp_air",
    "pvforecastakkudoktor_ac_power_any",
]

CLASSES: dict[str, type] = {
    "PVForecastAkkudoktor": PVForecastAkkudoktor,
    "PVForecastForecastSolar": PVForecastForecastSolar,
    "PVForecastPVNode": PVForecastPVNode,
    "PVForecastSolcast": PVForecastSolcast,
    "PVForecastVrm": PVForecastVrm,
    "PVForecastHomeAssistant": PVForecastHomeAssistant,
}

AKKUDOKTOR_URL = "https://api.akkudoktor.net/forecast"
FORECAST_SOLAR = "https://api.forecast.solar"
PVNODE = "https://api.pvnode.com/v2/forecast"
SOLCAST = "https://api.solcast.com.au/rooftop_sites"
VRM = "https://vrmapi.victronenergy.com/v2/installations"
HOME_ASSISTANT = "http://homeassistant.local:8123/api/states"


class _Draws:
    """``random`` of ``pvforecastakkudoktor.py``: ``uniform`` returns the draws in order."""

    def __init__(self, draws: list[float]) -> None:
        self.draws = list(draws)

    def uniform(self, a: float, b: float) -> float:
        return self.draws.pop(0)


def update_data(  # noqa: PLR0913
    provider: str,
    ctx: dict[str, Any],
    setup: dict[str, Any],
    settings: dict[str, Any],
    fixtures: list[dict[str, Any]],
    before: list[list[Any]],
    draws: list[float],
    environ: dict[str, str],
) -> dict[str, Any]:
    """``_update_data()`` of the provider ``provider`` (see the module docstring)."""
    cls = CLASSES[provider]
    keys = AKKUDOKTOR_KEYS if provider == "PVForecastAkkudoktor" else PV_KEYS
    patches: list[tuple[Any, dict[str, Any]]] = [
        (pvforecastakkudoktor, {"random": _Draws(draws)}),
        (homeassistantaccess, {"os": SimpleNamespace(environ=dict(environ))}),
    ]
    sections = {"pvforecast": PVForecastCommonSettings(**copy.deepcopy(settings))}
    return run_update(cls, ctx, setup, fixtures, before, keys, sections, patches)


def interval_power(
    ctx: dict[str, Any], setup: dict[str, Any], watts: dict[str, Any], timezone: Any
) -> dict[str, Any]:
    """``PVForecastForecastSolar._interval_power(watts, timezone)``: slots and averages."""
    from parity.datastandin import stand_ins

    with frozen_process(ctx["now"]), _context(ctx), stand_ins({"timezone": setup.get("timezone")}):
        PVForecastForecastSolar.reset_instance()
        try:
            averages = PVForecastForecastSolar()._interval_power(copy.deepcopy(watts), timezone)
        finally:
            PVForecastForecastSolar.reset_instance()
    return {
        "slots": np.array(list(averages), dtype=np.int64),
        "power": np.array(list(averages.values()), dtype=float),
    }


# --------------------------------------------------------------------------------------
# Inputs
# --------------------------------------------------------------------------------------


def _ctx(now: int = NOW_US) -> dict[str, Any]:
    return {"local": BERLIN, "now": now}


def _setup(
    ems_start: Optional[str] = "2024-10-06T00:00:00",
    hours: int = 48,
    timezone: Optional[str] = BERLIN,
    latitude: Optional[float] = 52.52,
    longitude: Optional[float] = 13.405,
    zone: str = BERLIN,
) -> dict[str, Any]:
    return {
        "timezone": timezone,
        "ems_start": None if ems_start is None else [ems_start, zone],
        "latitude": latitude,
        "longitude": longitude,
        "hours": hours,
        "historic_hours": 48,
    }


def _testdata(name: str) -> Any:
    path = Path(reference.source_checkout()) / "tests" / "testdata" / name
    return json.loads(path.read_text(encoding="utf-8"))


AKKUDOKTOR_PLANES = [
    {
        "peakpower": 5.0,
        "surface_azimuth": 170,
        "surface_tilt": 7,
        "userhorizon": [20, 27, 22, 20],
        "inverter_paco": 10000,
    },
    {
        "peakpower": 4.8,
        "surface_azimuth": 90,
        "surface_tilt": 7,
        "userhorizon": [30, 30, 30, 50],
        "inverter_paco": 10000,
    },
    {
        "peakpower": 1.4,
        "surface_azimuth": 140,
        "surface_tilt": 60,
        "userhorizon": [60, 30, 0, 30],
        "inverter_paco": 2000,
    },
    {
        "peakpower": 1.6,
        "surface_azimuth": 185,
        "surface_tilt": 45,
        "userhorizon": [45, 25, 30, 60],
        "inverter_paco": 1400,
    },
]


def _akkudoktor_settings(planes: Any) -> dict[str, Any]:
    return {
        "provider": "PVForecastAkkudoktor",
        "akkudoktor": {"backend": "remote"},
        "planes": copy.deepcopy(planes),
    }


def _restamp(data: dict[str, Any], start_utc_s: int, step_s: int = 3600) -> dict[str, Any]:
    """The answer with new time stamps: one per ``step_s`` from ``start_utc_s``, Berlin time."""
    data = copy.deepcopy(data)
    for plane in data["values"]:
        for i, value in enumerate(plane):
            moment = to_datetime(start_utc_s + i * step_s, in_timezone=BERLIN)
            value["datetime"] = moment.isoformat(timespec="milliseconds")
    return data


def _trim(data: dict[str, Any], count: int) -> dict[str, Any]:
    data = copy.deepcopy(data)
    data["values"] = [plane[:count] for plane in data["values"]]
    return data


def _akkudoktor(  # noqa: PLR0913
    case: Case,
    label: str,
    body: Any,
    planes: Any,
    setup: Optional[dict[str, Any]] = None,
    status: int = 200,
    draws: Optional[list[float]] = None,
    fixtures: Optional[list[dict[str, Any]]] = None,
    before: Optional[list[list[Any]]] = None,
) -> None:
    if fixtures is None:
        text = body if isinstance(body, str) else json.dumps(body)
        fixtures = [reply("GET", AKKUDOKTOR_URL, body_array(text), status)]
    count = len(planes or [])
    case.call(
        label,
        "PVForecastAkkudoktor",
        _ctx(),
        setup or _setup(),
        _akkudoktor_settings(planes),
        fixtures,
        before or [],
        draws if draws is not None else [0.0005] * count,
        {},
    )


def _record_akkudoktor(rng: np.random.Generator) -> Case:  # noqa: PLR0915
    case = Case(
        "pvfeed/akkudoktor/update_data",
        update_data,
        "PVForecastAkkudoktor._update_data (remote backend): one request per plane, "
        "answers of tests/testdata and variants (errors, schema changes, horizon checks, "
        "skipped hours, a change of the clock, gaps, duplicates).",
    )
    full = _testdata("pv_forecast_input_1.json")
    single = _testdata("pv_forecast_input_single_plane.json")
    short = _trim(full, 72)
    one_plane = AKKUDOKTOR_PLANES[:1]
    draws4 = [float(x) for x in rng.uniform(0.0, 0.001, 4)]

    _akkudoktor(case, "four planes, input 1", full, AKKUDOKTOR_PLANES, draws=draws4)
    _akkudoktor(case, "one plane, input 1", full, one_plane)
    _akkudoktor(case, "one plane, single plane answer", single, one_plane)
    _akkudoktor(
        case,
        "one plane, single plane answer, 288 hours",
        single,
        one_plane,
        _setup(hours=288),
    )
    _akkudoktor(
        case,
        "horizon not covered (289 hours)",
        single,
        one_plane,
        _setup(hours=289),
    )
    _akkudoktor(
        case, "start in the middle of a day", short, one_plane, _setup("2024-10-07T13:27:11.5")
    )
    _akkudoktor(case, "start in UTC", short, one_plane, _setup("2024-10-06T05:00:00", zone="UTC"))
    _akkudoktor(case, "timezone mismatch", short, one_plane, _setup(timezone="Europe/Paris"))
    _akkudoktor(case, "timezone None", short, one_plane, _setup(timezone=None))
    _akkudoktor(case, "latitude None", short, one_plane, _setup(latitude=None))
    _akkudoktor(case, "longitude None", short, one_plane, _setup(longitude=None))
    _akkudoktor(
        case,
        "random latitude draws",
        short,
        AKKUDOKTOR_PLANES[:2],
        draws=[float(x) for x in rng.uniform(0.0, 0.001, 2)],
    )
    _akkudoktor(case, "no planes", short, None)
    _akkudoktor(case, "empty planes", short, [])
    plane = dict(AKKUDOKTOR_PLANES[0])
    _akkudoktor(case, "plane without peakpower", short, [{**plane, "peakpower": None}])
    _akkudoktor(case, "plane without inverter_paco", short, [{**plane, "inverter_paco": None}])
    _akkudoktor(
        case,
        "plane without tilt (two-axis tracking)",
        short,
        [{**plane, "trackingtype": 2, "surface_tilt": None}],
    )
    _akkudoktor(
        case,
        "second plane without peakpower",
        short,
        [plane, {**copy.deepcopy(plane), "peakpower": None}],
    )
    _akkudoktor(
        case,
        "user horizon halves and fractions",
        short,
        [{**plane, "userhorizon": [0.5, 1.5, 2.5, -0.5, 10.49, 10.51, 359.99]}],
    )
    _akkudoktor(case, "user horizon empty", short, [{**plane, "userhorizon": []}])
    _akkudoktor(case, "user horizon None", short, [{**plane, "userhorizon": None}])
    _akkudoktor(
        case, "user horizon infinite", short, [{**plane, "userhorizon": [10.0, float("inf")]}]
    )
    _akkudoktor(case, "user horizon NaN", short, [{**plane, "userhorizon": [float("nan")]}])
    _akkudoktor(
        case,
        "rough plane numbers",
        short,
        [
            {
                **plane,
                "peakpower": float(rng.uniform(0.5, 30.0)),
                "surface_azimuth": float(rng.uniform(0.0, 360.0)),
                "surface_tilt": float(rng.uniform(0.0, 90.0)),
                "inverter_paco": int(rng.integers(1000, 100000)),
            }
        ],
    )
    _akkudoktor(case, "status 500", short, one_plane, status=500)
    _akkudoktor(case, "status 404", "<html>not found</html>", one_plane, status=404)
    _akkudoktor(
        case,
        "no network",
        short,
        one_plane,
        fixtures=[failing("GET", AKKUDOKTOR_URL)],
    )
    _akkudoktor(case, "no fixture", short, one_plane, fixtures=[])
    _akkudoktor(case, "body not JSON", "not json", one_plane)
    _akkudoktor(case, "body empty", "", one_plane)
    _akkudoktor(case, "body a list", [], one_plane)
    _akkudoktor(case, "body null", None, one_plane)
    missing_meta = copy.deepcopy(short)
    del missing_meta["meta"]
    _akkudoktor(case, "meta missing", missing_meta, one_plane)
    null_dc = copy.deepcopy(short)
    null_dc["values"][0][3]["dcPower"] = None
    null_dc["values"][1][5]["power"] = "x"
    _akkudoktor(case, "dcPower null and power a string", null_dc, one_plane)
    typed = copy.deepcopy(short)
    typed["meta"]["power"] = "5000"
    typed["meta"]["range"] = "no"
    typed["meta"]["horizontString"] = 5
    _akkudoktor(case, "meta fields of other types", typed, one_plane)
    flat = copy.deepcopy(short)
    flat["meta"]["horizont"] = flat["meta"]["horizont"][0]
    flat["meta"]["horizontString"] = " 20 , 27,22,20 "
    flat["meta"]["power"] = 5000
    _akkudoktor(case, "meta flat horizon and string horizon", flat, one_plane)
    empty_horizon = copy.deepcopy(short)
    empty_horizon["meta"]["horizont"] = []
    _akkudoktor(case, "meta empty horizon", empty_horizon, one_plane)
    extra = copy.deepcopy(short)
    extra["meta"]["unknown"] = 1
    extra["values"][0][0]["more"] = [1, 2]
    _akkudoktor(case, "extra fields", extra, one_plane)
    strings = copy.deepcopy(short)
    strings["values"][0][2]["dcPower"] = "12.5"
    strings["values"][0][2]["temperature"] = True
    strings["values"][0][4]["windspeed_10m"] = 3
    _akkudoktor(case, "values as strings, bools and ints", strings, one_plane)
    no_values = copy.deepcopy(short)
    no_values["values"] = []
    _akkudoktor(case, "values empty", no_values, one_plane, _setup(hours=2))
    empty_plane = copy.deepcopy(short)
    empty_plane["values"] = [[]]
    _akkudoktor(case, "values of an empty plane", empty_plane, one_plane)
    planes_lengths = copy.deepcopy(short)
    planes_lengths["values"][1] = planes_lengths["values"][1][:60]
    _akkudoktor(case, "planes of different lengths", planes_lengths, one_plane)
    weather = _trim(full, 288)
    for i, value in enumerate(weather["values"][0]):
        value["temperature"] = round(float(rng.uniform(-10, 35)), 1) if i % 3 else None
        value["windspeed_10m"] = float(rng.uniform(0, 40))
        value["dcPower"] = float(rng.uniform(0, 5000))
        value["power"] = float(rng.uniform(0, 4800))
    _akkudoktor(case, "rough powers and weather", weather, one_plane, _setup(hours=60))
    dst = _restamp(_trim(full, 96), 1_729_893_600)  # 2024-10-25T22:00Z
    _akkudoktor(case, "change of the clock (autumn)", dst, one_plane, _setup("2024-10-26T00:00:00"))
    spring = _restamp(_trim(full, 96), 1_711_666_800)  # 2024-03-28T23:00Z
    _akkudoktor(
        case, "change of the clock (spring)", spring, one_plane, _setup("2024-03-30T00:00:00")
    )
    gap = copy.deepcopy(short)
    for plane_values in gap["values"]:
        del plane_values[30:33]
    _akkudoktor(case, "gap of three hours", gap, one_plane, _setup(hours=70))
    _akkudoktor(case, "gap of three hours, enough sets", gap, one_plane, _setup(hours=69))
    duplicates = copy.deepcopy(short)
    for plane_values in duplicates["values"]:
        for i in (10, 11, 12):
            plane_values[i]["datetime"] = plane_values[9]["datetime"]
    _akkudoktor(case, "duplicate time stamps", duplicates, one_plane, _setup(hours=72))
    shuffled = copy.deepcopy(short)
    order = rng.permutation(72)
    shuffled["values"] = [[plane_values[i] for i in order] for plane_values in shuffled["values"]]
    _akkudoktor(case, "time stamps out of order", shuffled, one_plane)
    bad_date = copy.deepcopy(short)
    bad_date["values"][0][5]["datetime"] = "garbage"
    _akkudoktor(case, "unparseable time stamp", bad_date, one_plane)
    far = copy.deepcopy(short)
    far["values"][0][-1]["datetime"] = "2030-01-01T00:00:00.000+01:00"
    _akkudoktor(case, "last time stamp far ahead", far, one_plane, _setup(hours=60))
    measured = "pvforecastakkudoktor_ac_power_measured"
    finer = [
        [
            [f"2024-10-0{5 + i // 24}T{i % 24:02d}:{minute:02d}:00", BERLIN],
            {
                **dict.fromkeys(PV_KEYS, 10.0 * i + minute),
                "pvforecastakkudoktor_temp_air": 5.0,
                # A measurement within the forecast, one between the slots of the new one.
                **({measured: 7.0} if minute in (0, 15) else {}),
            },
        ]
        for i in range(22, 28)
        for minute in (0, 15, 30, 45)
    ]
    finer.append([["2024-10-06T04:20:00", BERLIN], {measured: 8.0}])
    _akkudoktor(case, "15 minute forecast stored before", short, one_plane, before=finer)
    _akkudoktor(case, "hourly forecast stored before", short, one_plane, before=finer[::4])
    return case


# --------------------------------------------------------------------------------------
# Forecast.Solar
# --------------------------------------------------------------------------------------


def _solar_body(watts: Any, timezone: Any = BERLIN) -> dict[str, Any]:
    return {
        "result": {"watts": watts, "watt_hours": {}},
        "message": {"code": 0, "type": "success", "info": {"timezone": timezone}},
    }


def _solar_day(day: str, rng: np.random.Generator, peak: float) -> dict[str, float]:
    """Hourly samples of a day with non-aligned sunrise and sunset, zeros at both ends."""
    watts = {f"{day} 07:41:12": 0.0}
    for hour in range(8, 17):
        watts[f"{day} {hour:02d}:00:00"] = round(float(peak * rng.uniform(0.1, 1.0)), 3)
    watts[f"{day} 16:52:40"] = 0.0
    return watts


def _solar(  # noqa: PLR0913
    case: Case,
    label: str,
    bodies: list[Any],
    planes: Optional[list[dict[str, Any]]] = None,
    setup: Optional[dict[str, Any]] = None,
    api_key: Optional[str] = None,
    before: Optional[list[list[Any]]] = None,
    status: int = 200,
    fixtures: Optional[list[dict[str, Any]]] = None,
) -> None:
    planes = (
        planes
        if planes is not None
        else [{"surface_tilt": 30.0, "surface_azimuth": 180.0, "peakpower": 5.0}]
    )
    if fixtures is None:
        fixtures = []
        for plane, body in zip(planes, bodies):
            base = FORECAST_SOLAR if not api_key else f"{FORECAST_SOLAR}/{api_key}"
            url = (
                f"{base}/estimate/52.5/13.4/{float(plane['surface_tilt'])}/"
                f"{float(plane['surface_azimuth']) - 180.0}/{float(plane['peakpower'])}"
            )
            text = body if isinstance(body, str) else json.dumps(body)
            fixtures.append(reply("GET", url, body_array(text), status))
    settings = {
        "provider": "PVForecastForecastSolar",
        "forecastsolar": {"api_key": api_key},
        "planes": planes,
    }
    case.call(
        label,
        "PVForecastForecastSolar",
        _ctx(),
        setup or _setup("2025-01-01T00:00:00", latitude=52.5, longitude=13.4),
        settings,
        fixtures,
        before or [],
        [],
        {},
    )


def _record_forecastsolar(rng: np.random.Generator) -> list[Case]:  # noqa: PLR0915
    case = Case(
        "pvfeed/forecastsolar/update_data",
        update_data,
        "PVForecastForecastSolar._update_data: one estimate per plane, integrated into "
        "15 minute averages, summed over the planes, replacing the stored forecast.",
    )
    day1 = _solar_day("2025-01-01", rng, 1200.0)
    day2 = _solar_day("2025-01-02", rng, 1500.0)
    _solar(case, "one plane, two days", [_solar_body({**day1, **day2})])
    _solar(case, "api key in the path", [_solar_body(day1)], api_key="secret")
    two = [
        {"surface_tilt": 30.0, "surface_azimuth": 90.0, "peakpower": 3.0},
        {"surface_tilt": 25.5, "surface_azimuth": 270.0, "peakpower": 3.25},
    ]
    shifted = {
        k.replace("07:41:12", "08:05:00"): v
        for k, v in _solar_day("2025-01-01", rng, 900.0).items()
    }
    _solar(case, "two planes, other sunrise", [_solar_body(day1), _solar_body(shifted)], two)
    _solar(
        case,
        "two planes, second covers one day",
        [_solar_body({**day1, **day2}), _solar_body(day1)],
        two,
    )
    _solar(
        case,
        "two hourly samples only",
        [_solar_body({"2025-01-01 12:00:00": 1200.0, "2025-01-01 13:00:00": 1500.0})],
    )
    gap = dict(day1)
    del gap["2025-01-01 11:00:00"]
    _solar(case, "gap of two hours", [_solar_body(gap)])
    invalid: dict[str, Any] = dict(day1)
    invalid["2025-01-01 10:00:00"] = -5.0
    invalid["2025-01-01 12:00:00"] = "abc"
    invalid["2025-01-01 13:00:00"] = None
    invalid["2025-01-01 14:00:00"] = "1e3"
    invalid["2025-01-01 15:00:00"] = True
    _solar(case, "negative, text, null, numeric text, bool", [_solar_body(invalid)])
    infinite: dict[str, Any] = dict(day1)
    infinite["2025-01-01 12:00:00"] = "inf"
    infinite["2025-01-01 13:00:00"] = "nan"
    _solar(case, "infinite and NaN text", [_solar_body(infinite)])
    _solar(case, "list power", [_solar_body({**day1, "2025-01-01 12:00:00": [1]})])
    no_zero = {k: v for k, v in day1.items() if v != 0.0}
    _solar(case, "no zero at the ends", [_solar_body(no_zero)])
    offsets = {
        "2025-01-01T11:00:00+00:00": 0.0,
        "2025-01-01T12:00:00Z": 800.0,
        "2025-01-01T13:00:00+0100": 900.0,
        "2025-01-01T13:30:00+01:00": 700.0,
        "2025-01-01 15:00:00": 0.0,
    }
    _solar(case, "explicit offsets", [_solar_body(offsets)])
    unparseable = {**day1, "not a date": 100.0, "2025-01-01": 5.0, "2025-13-01 12:00:00": 1.0}
    _solar(case, "unparseable time stamps", [_solar_body(unparseable)])
    _solar(case, "timezone of the answer UTC", [_solar_body(day1, "UTC")])
    _solar(case, "timezone of the answer null", [_solar_body(day1, None)])
    _solar(case, "timezone of the answer a number", [_solar_body(day1, 2)])
    _solar(case, "timezone of the answer invalid", [_solar_body(day1, "Mars/Base")])
    _solar(case, "info null", [{"result": {"watts": day1}, "message": {"info": None}}])
    _solar(case, "message missing", [{"result": {"watts": day1}}])
    _solar(case, "message a string", [{"result": {"watts": day1}, "message": "x"}])
    _solar(case, "result null", [{"result": None, "message": {"info": {}}}])
    _solar(case, "watts null", [_solar_body(None)])
    _solar(case, "watts empty", [_solar_body({})])
    _solar(case, "watts a list", [_solar_body([1, 2])])
    _solar(case, "watts a string", [_solar_body("abc")])
    _solar(case, "body a list", [[1, 2]])
    _solar(case, "body not JSON", ["<html>"])
    _solar(case, "status 429", [_solar_body(day1)], status=429)
    _solar(case, "status 500, api key", [_solar_body(day1)], api_key="secret", status=500)
    _solar(
        case,
        "no network",
        [],
        fixtures=[failing("GET", f"{FORECAST_SOLAR}/estimate/52.5/13.4/30.0/0.0/5.0")],
    )
    _solar(case, "no fixture", [], fixtures=[])
    _solar(case, "no planes", [], planes=[])
    _solar(
        case,
        "plane without peakpower",
        [],
        planes=[{"surface_tilt": 30.0, "surface_azimuth": 180.0}],
    )
    _solar(
        case,
        "latitude None",
        [_solar_body(day1)],
        setup=_setup("2025-01-01T00:00:00", latitude=None, longitude=13.4),
    )
    autumn = {}
    for stamp in range(1_729_980_000, 1_730_080_000, 1800):  # 2024-10-26T22:00Z on
        moment = to_datetime(stamp, in_timezone=BERLIN)
        autumn[moment.format("YYYY-MM-DD HH:mm:ss")] = round(float(rng.uniform(0, 3000)), 2)
    _solar(
        case,
        "change of the clock, naive stamps (autumn)",
        [_solar_body(autumn)],
        setup=_setup("2024-10-27T00:00:00", latitude=52.5, longitude=13.4),
    )
    spring = {}
    for stamp in range(1_711_839_600, 1_711_926_000, 3600):  # 2024-03-30T23:00Z on
        moment = to_datetime(stamp, in_timezone=BERLIN)
        spring[moment.format("YYYY-MM-DD HH:mm:ss")] = round(float(rng.uniform(0, 3000)), 2)
    spring["2024-03-31 02:30:00"] = 10.0
    _solar(
        case,
        "change of the clock, naive stamps (spring)",
        [_solar_body(spring)],
        setup=_setup("2024-03-31T00:00:00", latitude=52.5, longitude=13.4),
    )
    stored = [
        [["2025-01-01T09:00:00", BERLIN], {"pvforecast_ac_power": 1.0, "pvforecast_dc_power": 1.0}],
        [["2025-01-01T09:15:00", BERLIN], {"pvforecast_ac_power": 2.0}],
        [["2024-12-31T09:00:00", BERLIN], {"pvforecast_ac_power": 3.0}],
        [["2025-01-03T09:00:00", BERLIN], {"pvforecast_ac_power": 4.0}],
    ]
    _solar(case, "aligned forecast stored before", [_solar_body(day1)], before=stored)
    legacy = [*stored, [["2024-12-30T09:07:00", BERLIN], {"pvforecast_ac_power": 5.0}]]
    _solar(case, "legacy non-aligned forecast stored before", [_solar_body(day1)], before=legacy)
    _solar(
        case,
        "only a non-aligned dc value stored",
        [_solar_body(day1)],
        before=[
            [["2024-12-30T09:07:00", BERLIN], {"pvforecast_dc_power": 5.0}],
        ],
    )
    _solar(case, "empty answer keeps the stored", [_solar_body({})], before=stored)

    intervals = Case(
        "pvfeed/forecastsolar/interval_power",
        interval_power,
        "PVForecastForecastSolar._interval_power: 15 minute averages of the piecewise "
        "linear power, for random samples, gaps, invalid values and changes of the clock.",
    )
    setup = {"timezone": BERLIN}
    for i in range(6):
        samples: dict[str, Any] = {}
        start = 1_735_700_000 + int(rng.integers(0, 86400 * 30))
        stamp = start
        for _ in range(int(rng.integers(2, 40))):
            stamp += int(rng.choice([60, 600, 900, 1800, 3599, 3600, 3601, 7200]))
            moment = to_datetime(stamp, in_timezone=BERLIN)
            value: Any = float(rng.uniform(0, 5000))
            if rng.random() < 0.1:
                value = 0.0
            if rng.random() < 0.05:
                value = None
            samples[moment.format("YYYY-MM-DD HH:mm:ss")] = value
        intervals.call(f"random samples {i}", _ctx(), setup, samples, BERLIN)
    intervals.call("one sample", _ctx(), setup, {"2025-01-01 12:00:00": 5.0}, BERLIN)
    intervals.call("empty", _ctx(), setup, {}, BERLIN)
    intervals.call("zone None uses the configuration", _ctx(), setup, day1, None)
    intervals.call("autumn", _ctx(), setup, autumn, BERLIN)
    intervals.call("spring", _ctx(), setup, spring, BERLIN)
    intervals.call("UTC", _ctx(), setup, day1, "UTC")
    intervals.call(
        "zero at both ends only",
        _ctx(),
        setup,
        {"2025-01-01 00:00:00": 0.0, "2025-01-01 23:59:59": 0.0},
        BERLIN,
    )
    return [case, intervals]


# --------------------------------------------------------------------------------------
# pvnode, Solcast, VRM, Home Assistant
# --------------------------------------------------------------------------------------


def _pvnode(  # noqa: PLR0913
    case: Case,
    label: str,
    body: Any,
    site_id: Optional[str] = "test-site-123",
    api_key: str = "dummy-key",
    planes: Optional[list[dict[str, Any]]] = None,
    setup: Optional[dict[str, Any]] = None,
    status: int = 200,
    fixtures: Optional[list[dict[str, Any]]] = None,
    forecast_days: int = 2,
) -> None:
    if fixtures is None:
        text = body if isinstance(body, str) else json.dumps(body)
        if site_id and site_id.strip():
            from urllib.parse import quote

            url, method = f"{PVNODE}/{quote(site_id.strip(), safe='')}", "GET"
        else:
            url, method = f"{PVNODE}/inline", "POST"
        fixtures = [reply(method, url, body_array(text), status)]
    settings = {
        "provider": "PVForecastPVNode",
        "pvnode": {"api_key": api_key, "site_id": site_id, "forecast_days": forecast_days},
        "planes": planes
        if planes is not None
        else [{"surface_tilt": 30.0, "surface_azimuth": 180.0, "peakpower": 5.0}],
    }
    case.call(
        label,
        "PVForecastPVNode",
        _ctx(),
        setup or _setup("2025-01-01T00:00:00", latitude=52.5, longitude=13.4),
        settings,
        fixtures,
        [],
        [],
        {},
    )


def _record_pvnode(rng: np.random.Generator) -> Case:  # noqa: PLR0915
    case = Case(
        "pvfeed/pvnode/update_data",
        update_data,
        "PVForecastPVNode._update_data: saved site (GET) or inline planes (POST), the "
        "canonical and the tolerated shapes of the V2 answer.",
    )
    values = []

    start = to_datetime("2025-01-01T00:00:00", in_timezone=BERLIN)
    for i in range(96 * 2):
        moment = start.add(minutes=15 * i)
        power = None if (i % 96) < 30 or (i % 96) > 70 else float(rng.uniform(0, 4000))
        values.append({"timestamp": moment.format("YYYY-MM-DDTHH:mm:ss"), "pv_power": power})
    body = {"timezone": BERLIN, "values": values}
    _pvnode(case, "saved site, two days", body)
    _pvnode(case, "site id with characters to quote", body, site_id=" a/b c?ä ")
    _pvnode(case, "inline planes", body, site_id=None)
    _pvnode(case, "inline planes, empty site id", body, site_id="  ")
    _pvnode(
        case,
        "inline, some planes incomplete",
        body,
        site_id=None,
        planes=[
            {"surface_tilt": 30.0, "surface_azimuth": 180.0, "peakpower": None},
            {"surface_tilt": 12.5, "surface_azimuth": 95.25, "peakpower": 4.2},
        ],
    )
    _pvnode(
        case,
        "inline, no complete plane",
        body,
        site_id=None,
        planes=[{"surface_tilt": 30.0, "surface_azimuth": 180.0}],
    )
    _pvnode(
        case,
        "inline, latitude None",
        body,
        site_id=None,
        setup=_setup("2025-01-01T00:00:00", latitude=None, longitude=13.4),
    )
    _pvnode(case, "no api key", body, api_key="")
    _pvnode(case, "forecast days 7", body, forecast_days=7)
    _pvnode(case, "status 401", body, status=401)
    _pvnode(case, "no network", body, fixtures=[failing("GET", f"{PVNODE}/test-site-123")])
    _pvnode(case, "body not JSON", "nope")
    _pvnode(case, "body a list of rows", values[:8])
    _pvnode(case, "rows under forecasts", {"forecasts": values[:8]})
    _pvnode(case, "rows under data, timezone a number", {"timezone": 3, "data": values[:8]})
    _pvnode(case, "rows under forecast", {"timezone": "UTC", "forecast": values[:8]})
    _pvnode(case, "values not a list", {"values": {"a": 1}, "data": values[:4]})
    _pvnode(case, "no rows", {"timezone": BERLIN})
    _pvnode(case, "body a string", '"text"')
    tolerated = [
        {"time": "2025-01-01T10:00:00", "power_w": 100.04},
        {"ts": "2025-01-01T10:15:00", "power": "200.06"},
        {"ts_utc": "2025-01-01T09:30:00Z", "watts": 300.05},
        {"datetime": "2025-01-01T10:45:00+01:00", "pv_power": 0},
        {"timestamp": "", "time": "2025-01-01T11:00:00", "pv_power": True},
        {"timestamp": "2025-01-01T11:15:00"},
        {"pv_power": 5.0},
        "not a row",
        {"timestamp": "garbage", "pv_power": 1.0},
        {"timestamp": 12345, "pv_power": 1.0},
        {"timestamp": "2025-01-01", "pv_power": 2.0},
        {"timestamp": "2025-01-01T11:30:00", "pv_power": 0.25},
        {"timestamp": "2025-01-01T11:30:00", "pv_power": 0.35},
        {"timestamp": "2025-01-01T11:45:00", "pv_power": -0.05},
    ]
    _pvnode(case, "tolerated row shapes", {"timezone": BERLIN, "values": tolerated})
    _pvnode(
        case,
        "power not a number",
        {"values": [{"timestamp": "2025-01-01T10:00:00", "pv_power": "x"}]},
    )
    _pvnode(
        case, "power a list", {"values": [{"timestamp": "2025-01-01T10:00:00", "pv_power": [1]}]}
    )
    autumn = []
    for i in range(16):
        moment = to_datetime("2024-10-27T00:00:00", in_timezone=BERLIN).add(minutes=15 * i)
        autumn.append({"timestamp": moment.format("YYYY-MM-DDTHH:mm:ss"), "pv_power": float(i)})
    _pvnode(
        case,
        "change of the clock (autumn)",
        {"timezone": BERLIN, "values": autumn},
        setup=_setup("2024-10-27T00:00:00", latitude=52.5, longitude=13.4),
    )
    return case


def _solcast(  # noqa: PLR0913
    case: Case,
    label: str,
    body: Any,
    api_key: str = "dummy-key",
    site_id: str = "site-abc",
    status: int = 200,
    fixtures: Optional[list[dict[str, Any]]] = None,
) -> None:
    if fixtures is None:
        from urllib.parse import quote

        text = body if isinstance(body, str) else json.dumps(body)
        url = f"{SOLCAST}/{quote(site_id, safe='')}/forecasts"
        fixtures = [reply("GET", url, body_array(text), status)]
    settings = {
        "provider": "PVForecastSolcast",
        "solcast": {"api_key": api_key, "site_id": site_id},
    }
    case.call(
        label,
        "PVForecastSolcast",
        _ctx(),
        _setup("2025-01-01T00:00:00", latitude=52.5, longitude=13.4),
        settings,
        fixtures,
        [],
        [],
        {},
    )


def _record_solcast(rng: np.random.Generator) -> list[Case]:
    case = Case(
        "pvfeed/solcast/update_data",
        update_data,
        "PVForecastSolcast._update_data: rooftop site forecasts, kW to W, the time stamp "
        "moved to the start of the period.",
    )

    forecasts = []
    end = to_datetime("2025-01-01T00:30:00", in_timezone="UTC")
    for i in range(144):
        moment = end.add(minutes=30 * i)
        forecasts.append(
            {
                "pv_estimate": float(rng.uniform(0, 4.5)) if 14 < i % 48 < 34 else 0.0,
                "pv_estimate10": 0.0,
                "period_end": moment.format("YYYY-MM-DDTHH:mm:ss") + ".0000000Z",
                "period": "PT30M",
            }
        )
    _solcast(case, "three days of half hours", {"forecasts": forecasts})
    _solcast(
        case, "site id with characters to quote", {"forecasts": forecasts[:4]}, site_id="a b/c"
    )
    _solcast(case, "no api key", {"forecasts": []}, api_key="")
    _solcast(case, "no site id", {"forecasts": []}, site_id="")
    _solcast(case, "status 403", {"forecasts": []}, status=403)
    _solcast(case, "no network", {}, fixtures=[failing("GET", f"{SOLCAST}/site-abc/forecasts")])
    _solcast(case, "body not JSON", "<html>")
    _solcast(case, "body a list", [1, 2])
    _solcast(case, "forecasts missing", {"other": 1})
    _solcast(case, "forecasts null", {"forecasts": None})
    _solcast(case, "forecasts without usable row", {"forecasts": [{"pv_estimate": 1.0}]})
    variants = [
        {"pv_estimate": 1.2, "period_end": "2025-01-01T12:30:00.0000000Z", "period": "PT30M"},
        {"pv_estimate_period": 0.5, "period_end": "2025-01-01T13:00:00Z", "period": "PT1H"},
        {"pv_estimate": None, "period_end": "2025-01-01T13:30:00Z"},
        {"pv_estimate": 0.7, "period_end": None},
        {"pv_estimate": 0.8, "period_end": "garbage"},
        {"pv_estimate": 0.9, "period_end": "2025-01-01T14:00:00+01:00", "period": "PT1H30M"},
        {"pv_estimate": "1.1", "period_end": "2025-01-01T15:00:00Z", "period": "PT5M"},
        {"pv_estimate": True, "period_end": "2025-01-01T16:00:00Z", "period": "P1D"},
        {"pv_estimate": 0.123456, "period_end": "2025-01-01T17:00:00Z", "period": "PT"},
        {"pv_estimate": 2, "period_end": "2025-01-01T18:00:00Z", "period": "PT15M\n"},
        {"pv_estimate": 0.3, "period_end": 1735754400, "period": "PT30M"},
        {"pv_estimate": 0.4, "period_end": "2025-01-01T19:00:00Z", "period": 30},
        "not a row",
        {"pv_estimate": 0.6, "period_end": "2025-01-01T12:30:00Z", "period": "PT30M"},
    ]
    _solcast(case, "row variants", {"forecasts": variants})
    _solcast(
        case,
        "estimate not a number",
        {"forecasts": [*forecasts[:2], {**forecasts[2], "pv_estimate": "x"}]},
    )
    minutes = Case(
        "pvfeed/solcast/period_minutes",
        PVForecastSolcast._period_minutes,
        "PVForecastSolcast._period_minutes of the ISO 8601 periods Solcast sends and others.",
    )
    for period in [
        "PT30M",
        "PT1H",
        "PT1H30M",
        "PT5M",
        "PT0M",
        "PT",
        "",
        None,
        "P1D",
        "PT30S",
        "pt30m",
        "PT30M\n",
        "PT30M\n\n",
        " PT30M",
        "PT030M",
        "PT٣٠M",
        "PT99999999999H",
    ]:
        minutes.call(repr(period), period)
    return [case, minutes]


def _vrm(
    case: Case,
    label: str,
    body: Any,
    setup: Optional[dict[str, Any]] = None,
    status: int = 200,
    fixtures: Optional[list[dict[str, Any]]] = None,
) -> None:
    if fixtures is None:
        text = body if isinstance(body, str) else json.dumps(body)
        fixtures = [reply("GET", f"{VRM}/12345/stats", body_array(text), status)]
    settings = {"provider": "PVForecastVrm", "vrm": {"token": "dummy-token", "site_id": 12345}}
    case.call(
        label,
        "PVForecastVrm",
        _ctx(),
        setup or _setup("2025-01-01T10:20:00", hours=48),
        settings,
        fixtures,
        [],
        [],
        {},
    )


def vrm_body(rng: np.random.Generator, key: str, start_ms: int, count: int) -> dict[str, Any]:
    """A VRM stats answer with ``count`` hourly values of ``key`` from ``start_ms``."""
    values = [[start_ms + i * 3_600_000, float(rng.uniform(0, 5000))] for i in range(count)]
    other = "vrm_consumption_fc" if key == "solar_yield_forecast" else "solar_yield_forecast"
    return {
        "success": True,
        "records": {key: values, other: []},
        "totals": {key: 1.0},
    }


def vrm_variants(case_call: Any, key: str, rng: np.random.Generator) -> None:
    """The schema variants of the VRM answer shared by the PV and load cases."""
    good = vrm_body(rng, key, 1_735_686_000_000, 60)
    case_call("sixty hours", good)
    case_call("status 401", good, status=401)
    case_call("no network", good, fixtures=[failing("GET", f"{VRM}/12345/stats")])
    case_call("body not JSON", "<html>")
    case_call("records missing", {"success": True, "totals": {}})
    case_call("success a string", {**good, "success": "yes"})
    case_call("totals a list", {**good, "totals": []})
    bad = copy.deepcopy(good)
    bad["records"][key][3] = [1, 2, 3]
    bad["records"][key][4] = ["x", 1.0]
    bad["records"][key][5] = [1.5e12, 1.0]
    bad["records"][key][6] = [1735707600000.5, 1.0]
    bad["records"][key][7] = [1735711200000, None]
    case_call("rows of other shapes", bad)
    texts = copy.deepcopy(good)
    texts["records"][key][0] = ["1735686000000", "12.345"]
    texts["records"][key][1] = [1735689600000, True]
    texts["records"][key][2] = [1735693200000.0, 7]
    case_call("rows as strings, bools and floats", texts)
    empty = copy.deepcopy(good)
    empty["records"][key] = []
    case_call("no rows", empty)
    halves = copy.deepcopy(good)
    halves["records"][key] = [
        [1_735_686_000_000 + i * 900_000, v]
        for i, v in enumerate([0.005, 0.015, 0.025, 1.005, 2.675, -0.005, 1e16, 123.456])
    ]
    case_call("rounding halves, quarter hours", halves)
    autumn = vrm_body(rng, key, 1_729_980_000_000, 30)
    case_call("change of the clock (autumn)", autumn, setup=_setup("2024-10-27T00:00:00"))
    unordered = copy.deepcopy(good)
    unordered["records"][key] = list(reversed(unordered["records"][key][:10]))
    unordered["records"][key].append(unordered["records"][key][0])
    case_call("out of order and repeated", unordered)
    case_call("start in UTC", good, setup=_setup("2025-01-01T23:59:59", zone="UTC", hours=24))


def _record_vrm(rng: np.random.Generator) -> Case:
    case = Case(
        "pvfeed/vrm/update_data",
        update_data,
        "PVForecastVrm._update_data: the solar yield forecast of the VRM stats answer, DC "
        "rounded to 2 digits and AC = round(DC * 0.96, 2).",
    )

    def call(label: str, body: Any, **kwargs: Any) -> None:
        _vrm(case, label, body, **kwargs)

    vrm_variants(call, "solar_yield_forecast", rng)
    return case


def _home_assistant(  # noqa: PLR0913
    case: Case,
    label: str,
    body: Any,
    settings: Optional[dict[str, Any]] = None,
    environ: Optional[dict[str, str]] = None,
    before: Optional[list[list[Any]]] = None,
    status: int = 200,
    fixtures: Optional[list[dict[str, Any]]] = None,
    setup: Optional[dict[str, Any]] = None,
) -> None:
    settings = {
        "entity_id": "sensor.pv1_power_now",
        "base_url": "http://homeassistant.local:8123",
        "token": "dummy-token",
        **(settings or {}),
    }
    if fixtures is None:
        text = body if isinstance(body, str) else json.dumps(body)
        base = (
            (settings["base_url"] or "").rstrip("/") + "/api"
            if settings["base_url"]
            else ("http://supervisor/core/api")
        )
        fixtures = [
            reply("GET", f"{base}/states/{settings['entity_id']}", body_array(text), status)
        ]
    case.call(
        label,
        "PVForecastHomeAssistant",
        _ctx(),
        setup or _setup("2026-08-18T05:10:00", hours=24),
        {"provider": "PVForecastHomeAssistant", "homeassistant": settings},
        fixtures,
        before or [],
        [],
        environ or {},
    )


def _record_home_assistant(rng: np.random.Generator) -> Case:  # noqa: PLR0915
    case = Case(
        "pvfeed/homeassistant/update_data",
        update_data,
        "PVForecastHomeAssistant._update_data: the forecast list of an entity attribute "
        "of the Home Assistant REST API, kW or W, the active window cleared first.",
    )

    forecast: list[dict[str, Any]] = []
    start = to_datetime("2026-08-18T06:00:00", in_timezone=BERLIN)
    for i in range(64):
        moment = start.add(minutes=15 * i)
        forecast.append({"datetime": moment.isoformat(), "watts": float(rng.uniform(0, 4000))})
    state = {
        "entity_id": "sensor.pv1_power_now",
        "state": "1234",
        "attributes": {"forecast": forecast, "unit_of_measurement": "W"},
    }
    before = [
        [["2026-08-18T04:00:00", BERLIN], {"pvforecast_ac_power": 11.0}],
        [
            ["2026-08-18T05:30:00", BERLIN],
            {"pvforecast_ac_power": 12.0, "pvforecast_dc_power": 2.0},
        ],
        [["2026-08-19T05:10:00", BERLIN], {"pvforecast_ac_power": 13.0}],
        [["2026-08-19T06:00:00", BERLIN], {"pvforecast_ac_power": 14.0}],
    ]
    _home_assistant(case, "sixteen hours of quarters", state, before=before)
    _home_assistant(
        case,
        "kW, other keys and attribute",
        {
            "attributes": {
                "pv": [{"t": f["datetime"], "v": f["watts"] / 1000} for f in forecast[:8]]
            }
        },
        settings={"attribute": "pv", "datetime_key": "t", "value_key": "v", "value_unit": "kW"},
    )
    _home_assistant(
        case,
        "supervisor with token",
        state,
        settings={"base_url": None, "token": None},
        environ={"SUPERVISOR_TOKEN": "supervisor-token"},
    )
    _home_assistant(
        case,
        "supervisor without token",
        state,
        settings={"base_url": None, "token": "ignored"},
        environ={},
    )
    _home_assistant(case, "base url without token", state, settings={"token": None})
    _home_assistant(
        case,
        "base url with slashes",
        state,
        settings={"base_url": "http://homeassistant.local:8123//"},
    )
    _home_assistant(case, "status 401", state, status=401)
    _home_assistant(
        case,
        "no network",
        state,
        fixtures=[failing("GET", f"{HOME_ASSISTANT}/sensor.pv1_power_now")],
    )
    _home_assistant(case, "body not JSON", "<html>")
    _home_assistant(case, "body a list", [1])
    _home_assistant(case, "no attributes", {"state": "1"})
    _home_assistant(case, "attributes a list", {"attributes": [1]})
    _home_assistant(case, "attribute missing", {"attributes": {}})
    _home_assistant(case, "attribute empty", {"attributes": {"forecast": []}})
    _home_assistant(case, "attribute a number", {"attributes": {"forecast": 5}})
    _home_assistant(case, "attribute a string", {"attributes": {"forecast": "abc"}})
    _home_assistant(case, "attribute a dict", {"attributes": {"forecast": {"a": 1}}})
    malformed = [
        {"datetime": "2026-08-18T06:00:00+02:00", "watts": 1.005},
        {"datetime": "2026-08-18T06:15:00+02:00"},
        {"watts": 3.0},
        {"datetime": "garbage", "watts": 4.0},
        {"datetime": "2026-08-18T06:30:00", "watts": "5.125"},
        {"datetime": "2026-08-18T06:45:00+02:00", "watts": "x"},
        {"datetime": "2026-08-18T07:00:00+02:00", "watts": None},
        {"datetime": 1787032800, "watts": True},
        {"datetime": 1787033700.5, "watts": [1]},
        {"datetime": [1], "watts": 6.0},
        {"datetime": None, "watts": 7.0},
        "not an entry",
        3,
        {"datetime": "2026-08-18T08:00:00+02:00", "watts": -2.675},
    ]
    _home_assistant(case, "malformed entries", {"attributes": {"forecast": malformed}})
    _home_assistant(
        case,
        "no usable entry",
        {"attributes": {"forecast": [{"datetime": "x", "watts": 1.0}]}},
    )
    _home_assistant(
        case,
        "value too large for a float",
        {"attributes": {"forecast": [{"datetime": "2026-08-18T06:00:00+02:00", "watts": "1e400"}]}},
    )
    autumn = []
    start = to_datetime("2026-10-25T00:00:00", in_timezone=BERLIN)
    for i in range(20):
        moment = start.add(minutes=15 * i)
        autumn.append({"datetime": moment.isoformat(), "watts": float(i)})
    _home_assistant(
        case,
        "change of the clock (autumn)",
        {"attributes": {"forecast": autumn}},
        setup=_setup("2026-10-25T00:30:00", hours=4),
        before=[[["2026-10-25T03:30:00", BERLIN], {"pvforecast_ac_power": 9.0}]],
    )
    _home_assistant(
        case,
        "no start of the energy management",
        state,
        setup=_setup(None, hours=24),
    )
    _home_assistant(
        case,
        "zero hours",
        state,
        setup=_setup("2026-08-18T05:10:00", hours=0),
        before=before,
    )
    _home_assistant(
        case,
        "hourly after quarters",
        {"attributes": {"forecast": forecast[::4]}},
        before=[
            [["2026-08-18T04:00:00", BERLIN], {"pvforecast_ac_power": 11.0}],
            [["2026-08-18T04:45:00", BERLIN], {"pvforecast_ac_power": 12.0}],
            [["2026-08-19T06:00:00", BERLIN], {"pvforecast_ac_power": 13.0}],
            [["2026-08-19T06:15:00", BERLIN], {"pvforecast_dc_power": 14.0}],
        ],
    )
    return case


def report_ac_power_and_measurement(ctx: dict[str, Any], rows: list[list[Any]]) -> str:
    """Format legacy report rows with the current provider, including a zero reading."""
    import asyncio

    from parity.datastandin import stand_ins

    with frozen_process(ctx["now"]), _context(ctx), stand_ins({"timezone": BERLIN}):
        PVForecastAkkudoktor.reset_instance()
        provider = PVForecastAkkudoktor()
        try:
            for stamp, dc, ac, measured in rows:
                asyncio.run(
                    provider.update_value(
                        to_datetime(stamp, in_timezone=BERLIN),
                        {
                            "pvforecast_dc_power": dc,
                            "pvforecast_ac_power": ac,
                            "pvforecastakkudoktor_ac_power_measured": measured,
                        },
                    )
                )
            return provider.report_ac_power_and_measurement()
        finally:
            PVForecastAkkudoktor.reset_instance()


def _report() -> Case:
    case = Case(
        "pvfeed/akkudoktor/report_ac_power_and_measurement",
        report_ac_power_and_measurement,
        "AC measurement overrides and current formatting of legacy report values.",
    )
    path = Path(reference.source_checkout()) / "tests/testdata/pv_forecast_result_1.txt"
    rows = []
    for line in path.read_text(encoding="utf-8").splitlines()[:24]:
        stamp, dc, ac, measured, _ = [s.split(": ", 1)[1] for s in line.split(", ")]
        rows.append([stamp, *[None if v == "None" else float(v) for v in (dc, ac, measured)]])
    rows[12][3] = 0.0
    rows[13][3] = 123.456
    case.call("first day", _ctx(), rows)
    return case


def record() -> list[Case]:
    """The cases of the PV forecast providers."""
    rng = np.random.default_rng(SEED)
    return [
        _report(),
        _record_akkudoktor(rng),
        *_record_forecastsolar(rng),
        _record_pvnode(rng),
        *_record_solcast(rng),
        _record_vrm(rng),
        _record_home_assistant(rng),
    ]
