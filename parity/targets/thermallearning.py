"""Golden cases of ``akkudoktoreos/thermal/thermallearning.py``.

Samples are passed as tables: ``key``, the times ``us`` in microseconds since the epoch, the
``values`` with a ``present`` mask (``None`` where it is false), the ``status`` as an index of
``STATUS`` and the ``zone`` of the date-times, ``(EPOCH + timedelta(microseconds=us))
.astimezone(zone)``. Results of samples are tables of their ``stamps``, ``values`` (NaN for
``None``) and ``status``. ``now`` and ``start`` are encoded date-times; the keyword arguments
with defaults go in ``options`` (left out: the default).

The histories are simulated with the reference's own RC2 transition over days at 15-minute
(or one-minute) steps, then given gaps, duplicate timestamps with other values, invalid
statuses and shuffled order.
"""

import datetime
import zoneinfo
from typing import Any

import numpy as np

from akkudoktoreos.measurement.quality import MeasurementSample, SampleQuality
from akkudoktoreos.thermal import thermallearning as tl
from akkudoktoreos.thermal.thermalmodels import ThermalBuildingRC2Parameters, ThermalRC2Parameters
from parity.case import Case
from parity.pydantictimecodec import decode, decode_zone, encode, encode_zone, instance_outcome
from parity.targets.datetimeutil import _bundled_zone_data, _frozen_clock

STATUS = ("measured", "estimated", "invalid", "unavailable")
EPOCH = datetime.datetime(1970, 1, 1, tzinfo=datetime.timezone.utc)
# 2024-01-15T00:00:00Z, the start of the simulated histories.
T0 = 1_705_276_800
US = 1_000_000

MODELS: dict[str, type[ThermalRC2Parameters] | type[ThermalBuildingRC2Parameters]] = {
    "ThermalRC2Parameters": ThermalRC2Parameters,
    "ThermalBuildingRC2Parameters": ThermalBuildingRC2Parameters,
}


def _model(data: dict[str, Any]) -> Any:
    fields = {key: value for key, value in data.items() if key != "class"}
    return MODELS[data["class"]].model_validate(fields)


def _quality(status: int, reset: bool, generation: int) -> SampleQuality:
    """The quality of a table row.

    ``reset`` and ``generation`` (``meter-<n>``) are given only where the row sets them, so
    that the instance records which fields were given.
    """
    data: dict[str, Any] = {"status": STATUS[status]}
    if reset:
        data["reset"] = True
    if generation:
        data["generation"] = f"meter-{generation}"
    return SampleQuality.model_validate(data)


def _samples(table: dict[str, Any] | None) -> list[MeasurementSample] | None:
    """The samples of a table; its ``reset`` and ``generation`` columns are optional."""
    if table is None:
        return None
    zone = decode_zone(table["zone"])
    n = len(table["us"])
    reset = table.get("reset", np.zeros(n, dtype=bool))
    generation = table.get("generation", np.zeros(n, dtype=np.int64))
    return [
        MeasurementSample(
            date_time=(EPOCH + datetime.timedelta(microseconds=int(us))).astimezone(zone),
            key=table["key"],
            value=float(value) if present else None,
            quality=_quality(int(status), bool(flag), int(meter)),
        )
        for us, value, present, status, flag, meter in zip(
            table["us"], table["values"], table["present"], table["status"], reset, generation
        )
    ]


def _table_of(rows: list[MeasurementSample]) -> list[Any]:
    """The whole samples: each encoded instance, with its key, zone, fold and quality."""
    return [encode(row) for row in rows]


def _times(grid: dict[str, Any]) -> list[datetime.datetime]:
    zone = decode_zone(grid["zone"])
    return [
        (EPOCH + datetime.timedelta(microseconds=int(us))).astimezone(zone) for us in grid["us"]
    ]


def measured_samples(samples: dict[str, Any], now: Any) -> list[Any]:
    """``measured_samples`` of a table at the encoded ``now``."""
    return _table_of(tl.measured_samples(_samples(samples) or [], decode(now, {})))


def latest_measurement(samples: dict[str, Any], now: Any, maximum_age_seconds: Any) -> list[Any]:
    """``latest_measurement``: the table of the one sample.

    A lease beyond 64 bits arrives as its decimal digits.
    """
    sample = tl.latest_measurement(
        _samples(samples) or [], decode(now, {}), _big_int(maximum_age_seconds)
    )
    return _table_of([sample])


def sample_values(samples: dict[str, Any], times: dict[str, Any], max_age_seconds: Any) -> Any:
    """``sample_values`` on a time grid; a lease beyond 64 bits arrives as its digits."""
    return tl.sample_values(_samples(samples) or [], _times(times), _big_int(max_age_seconds))


def rc2_transition(model: dict[str, Any], seconds: Any) -> Any:
    """``rc2_transition`` of a validated model."""
    return tl.rc2_transition(_model(model), seconds)


def rc2_transition_sweep(
    room_loss_per_hour: np.ndarray,
    room_mass_exchange_per_hour: np.ndarray,
    mass_capacity_ratio: np.ndarray,
    gain_kelvin_per_kwh: np.ndarray,
    seconds: np.ndarray,
    model_class: str,
) -> np.ndarray:
    """``rc2_transition`` per element, the models of class ``model_class``."""
    gain = "electric" if model_class == "ThermalRC2Parameters" else "heat"
    out = np.zeros((len(seconds), 4, 4))
    for i in range(len(seconds)):
        model = MODELS[model_class].model_validate(
            {
                "room_loss_per_hour": float(room_loss_per_hour[i]),
                "room_mass_exchange_per_hour": float(room_mass_exchange_per_hour[i]),
                "mass_capacity_ratio": float(mass_capacity_ratio[i]),
                f"{gain}_gain_kelvin_per_kwh": float(gain_kelvin_per_kwh[i]),
            }
        )
        out[i] = tl.rc2_transition(model, float(seconds[i]))
    return out


def estimate_thermal_state(
    model: dict[str, Any],
    room: dict[str, Any],
    outdoor: dict[str, Any],
    power: dict[str, Any],
    now: Any,
    start: Any,
    max_age_seconds: int,
    minimum_history_hours: int,
    options: dict[str, Any],
) -> dict[str, Any]:
    """``estimate_thermal_state``: the state's outcome and the diagnostics.

    An int beyond 64 bits arrives as its decimal digits, in an option as in the lease and
    the history hours.
    """
    keywords = {key: _big_int(value) for key, value in options.items()}
    if "model_input_history" in keywords:
        keywords["model_input_history"] = _samples(keywords["model_input_history"])
    state, diagnostics = tl.estimate_thermal_state(
        _model(model),
        _samples(room) or [],
        _samples(outdoor) or [],
        _samples(power) or [],
        now=decode(now, {}),
        start=decode(start, {}),
        max_age_seconds=_big_int(max_age_seconds),
        minimum_history_hours=_big_int(minimum_history_hours),
        **keywords,
    )
    return {"state": instance_outcome(state), "diagnostics": diagnostics}


def fit_room_model(
    times: dict[str, Any],
    room_c: np.ndarray,
    outdoor_c: np.ndarray,
    input_w: np.ndarray,
    options: dict[str, Any],
) -> dict[str, Any]:
    """``fit_room_model``: NaN in the arrays is passed as ``None``."""

    def values(array: np.ndarray) -> list[float | None]:
        return [None if np.isnan(value) else float(value) for value in array]

    result = tl.fit_room_model(
        _times(times), values(room_c), values(outdoor_c), values(input_w), **options
    )
    return instance_outcome(result)


def annual_heat_loss_prior(
    delivered_space_heat_kwh: Any,
    outdoor_temperatures_c: np.ndarray | list[Any],
    heating_limit_c: Any,
    options: dict[str, Any],
) -> float:
    """``annual_heat_loss_prior`` of the outdoor temperatures as a list.

    An array gives Python floats (float64) or ints (int64), a list its own mix of ints and
    floats. An int beyond 64 bits arrives as its decimal digits, which the case files
    cannot hold as a number.
    """
    if isinstance(outdoor_temperatures_c, np.ndarray):
        readings = outdoor_temperatures_c.tolist()
    else:
        readings = [_big_int(value) for value in outdoor_temperatures_c]
    return tl.annual_heat_loss_prior(
        _big_int(delivered_space_heat_kwh),
        readings,
        heating_limit_c=_big_int(heating_limit_c),
        **options,
    )


def _big_int(value: Any) -> Any:
    """The int of decimal digits, any other value unchanged."""
    return int(value) if isinstance(value, str) else value


def annual_heat_loss_prior_sweep(
    delivered_space_heat_kwh: np.ndarray,
    heating_limit_c: np.ndarray,
    outdoor_temperatures_c: np.ndarray,
    interval_seconds: int,
) -> np.ndarray:
    """``annual_heat_loss_prior`` per amount and heating limit, one weather year."""
    weather = [float(value) for value in outdoor_temperatures_c]
    out = np.zeros(len(delivered_space_heat_kwh))
    for i in range(len(out)):
        out[i] = tl.annual_heat_loss_prior(
            float(delivered_space_heat_kwh[i]),
            weather,
            heating_limit_c=float(heating_limit_c[i]),
            interval_seconds=interval_seconds,
        )
    return out


# --------------------------------------------------------------------------------------
# Histories
# --------------------------------------------------------------------------------------

ELECTRIC = {"class": "ThermalRC2Parameters", "room_loss_per_hour": 0.08,
            "room_mass_exchange_per_hour": 0.45, "mass_capacity_ratio": 5.5,
            "electric_gain_kelvin_per_kwh": 1.6}  # fmt: skip
BUILDING = {"class": "ThermalBuildingRC2Parameters", "room_loss_per_hour": 0.11,
            "room_mass_exchange_per_hour": 0.3, "mass_capacity_ratio": 3.75,
            "heat_gain_kelvin_per_kwh": 0.55}  # fmt: skip


def _table(key: str, us: np.ndarray, values: np.ndarray, zone: Any, *,
           present: np.ndarray | None = None, status: np.ndarray | None = None) -> dict[str, Any]:  # fmt: skip
    n = len(us)
    present_mask = np.ones(n, dtype=bool) if present is None else present
    status_codes = np.zeros(n, dtype=np.int64) if status is None else status
    return {
        "key": key,
        "us": np.array(us, dtype=np.int64),
        "values": np.array(values, dtype=np.float64),
        "present": np.array(present_mask, dtype=bool),
        "status": np.array(status_codes, dtype=np.int64),
        "zone": encode_zone(zone),
    }


def _simulate(seed: int, hours: float, step: int, model: dict[str, Any]) -> dict[str, np.ndarray]:
    """Room, outdoor and power on a grid of ``step`` seconds from ``T0``."""
    rng = np.random.default_rng(seed)
    n = int(hours * 3600 // step) + 1
    t = np.arange(n) * step
    outdoor = 3.0 + 6.0 * np.sin(2 * np.pi * (t / 86400 - 0.3)) + rng.normal(0.0, 0.25, n)
    blocks = rng.random(n * step // 3600 + 2) < 0.45
    level = rng.uniform(700.0, 2600.0, len(blocks))
    power = np.where(blocks[t // 3600], level[t // 3600], 0.0) + rng.uniform(0.0, 3.0, n)
    transition = tl.rc2_transition(_model(model), float(step))
    room, mass = np.zeros(n), np.zeros(n)
    state = np.array([20.5, 20.0])
    for i in range(n):
        room[i], mass[i] = state
        state = transition[:2, :2] @ state + transition[:2, 2] * power[i] + transition[:2, 3] * outdoor[i]  # fmt: skip
    return {"us": (T0 + t) * US, "room": room, "outdoor": outdoor, "power": power}


def _perturb(seed: int, table: dict[str, Any], *, gaps: tuple[tuple[int, int], ...] = (),
             duplicates: int = 0, invalid: int = 0, shuffle: bool = False) -> dict[str, Any]:  # fmt: skip
    """Return the table with gaps, duplicates, invalid samples and shuffled order.

    Gaps are index ranges dropped; duplicates repeat timestamps with other values and other
    metadata (a reset and a generation); invalid samples get another status, half of them
    without a value.
    """
    rng = np.random.default_rng(seed)
    size = len(table["us"])
    keep = np.ones(size, dtype=bool)
    for begin, length in gaps:
        keep[begin : begin + length] = False
    full = {"reset": np.zeros(size, dtype=bool), "generation": np.zeros(size, dtype=np.int64),
            **table}  # fmt: skip
    names = ("us", "values", "present", "status", "reset", "generation")
    columns = {key: np.asarray(full[key])[keep] for key in names}
    n = len(columns["us"])
    if duplicates:
        picks = rng.choice(n - 2, duplicates, replace=False)
        for key in columns:
            columns[key] = np.concatenate([columns[key], columns[key][picks]])
        columns["values"][n:] += rng.normal(0.0, 0.2, duplicates)
        columns["reset"][n:] = ~columns["reset"][n:]
        columns["generation"][n:] += np.arange(1, duplicates + 1)
    if invalid:
        picks = rng.choice(n - 3, invalid, replace=False)
        columns["status"][picks] = rng.integers(1, 4, invalid)
        columns["present"][picks[: invalid // 2]] = False
    if shuffle:
        order = rng.permutation(len(columns["us"]))
        columns = {key: value[order] for key, value in columns.items()}
    return {**table, **columns}


def _history(seed: int, hours: float, step: int, zone: Any, *, model: dict[str, Any] = ELECTRIC,
             room_round: int | None = 2) -> dict[str, dict[str, Any]]:  # fmt: skip
    sim = _simulate(seed, hours, step, model)
    room = sim["room"] if room_round is None else np.round(sim["room"], room_round)
    return {
        "room": _table("room", sim["us"], room, zone),
        "outdoor": _table("outdoor", sim["us"], np.round(sim["outdoor"], 1), zone),
        "power": _table("power", sim["us"], sim["power"], zone),
    }


def _dt(seconds: float, zone: Any) -> Any:
    """The encoded date-time ``seconds`` after ``T0`` in ``zone``."""
    us = round(seconds * US)
    return encode((EPOCH + datetime.timedelta(microseconds=T0 * US + us)).astimezone(zone))


# --------------------------------------------------------------------------------------
# Cases
# --------------------------------------------------------------------------------------


def _sample_cases(utc: Any, berlin: Any) -> list[Case]:
    hist = _history(11, 6, 900, berlin)["room"]
    messy = _perturb(12, hist, gaps=((5, 3),), duplicates=4, invalid=4, shuffle=True)
    same = _table("room", np.array([T0 * US] * 3), np.array([1.0, 2.0, 3.0]), utc)
    zeros = _table("room", np.array([0, 0, -1]), np.array([1.0, 2.0, 3.0]), utc)
    sparse = _table("room", np.array([T0 * US, (T0 + 10) * US, (T0 + 20) * US]),
                    np.array([20.0, 0.0, 21.0]), utc, present=np.array([True, False, True]),
                    status=np.array([0, 3, 1]))  # fmt: skip
    empty = _table("room", np.zeros(0, dtype=np.int64), np.zeros(0), utc)
    end = 6 * 3600.0
    naive = encode(datetime.datetime(2024, 1, 15, 6))
    measured = Case(
        "thermallearning/measured_samples",
        measured_samples,
        "The causal samples at or before now: the last of each timestamp, sorted.",
    )
    for label, table in (("clean", hist), ("messy", messy), ("same stamp", same),
                         ("epoch", zeros), ("sparse", sparse), ("empty", empty)):  # fmt: skip
        for at, now in (("end", _dt(end, utc)), ("middle", _dt(end / 2 + 0.5, berlin)),
                        ("before", _dt(-1.0, utc))):  # fmt: skip
            measured.call(f"{label} {at}", table, now)
    measured.call("naive now", hist, naive)
    # Another key, and the repeated hour of the Berlin autumn change: 00:30 and 01:30 UTC
    # are both 02:30 local, folds 0 and 1.
    fall = [datetime.datetime(2024, 10, 27, hour, 30, tzinfo=utc) for hour in (0, 1)]
    office = _table("office", np.array([round(t.timestamp()) * US for t in fall]),
                    np.array([20.0, 21.0]), berlin)  # fmt: skip
    measured.call("office across the autumn fold", office, encode(fall[-1]))
    latest = Case(
        "thermallearning/latest_measurement",
        latest_measurement,
        "The newest sample if it is a fresh measured value.",
    )
    for label, table in (("clean", hist), ("messy", messy), ("same stamp", same),
                         ("sparse", sparse), ("empty", empty)):  # fmt: skip
        for age in (0, 899, 900, 3600):
            latest.call(f"{label} {age}", table, _dt(end + 900, utc), age)
    latest.call("exact age", hist, _dt(end + 900, utc), 900)
    latest.call("microsecond over", hist, _dt(end + 900.000001, utc), 900)
    latest.call("sparse invalid newest", sparse, _dt(20.0, utc), 60)
    latest.call("naive now", hist, naive, 900)
    # Leases beyond 64 bits, which Python compares exactly.
    for label, age in (("2**63", 2**63), ("10**30", 10**30), ("-10**30", -(10**30)),
                       ("-2**63 - 1", -(2**63) - 1)):  # fmt: skip
        latest.call(f"lease {label}", hist, _dt(end + 900, utc), str(age))
    values = Case(
        "thermallearning/sample_values",
        sample_values,
        "Held measured values on a grid, with leases, invalid samples and gaps.",
    )
    grid = {"us": np.arange(-1800, int(end) + 1800, 60, dtype=np.int64) * US + T0 * US,
            "zone": encode_zone(berlin)}  # fmt: skip
    for label, table in (("clean", hist), ("messy", messy), ("sparse", sparse),
                         ("empty", empty)):  # fmt: skip
        for lease in (1, 600, 900, 1200):
            values.call(f"{label} {lease}", table, grid, lease)
    values.call("no times", hist, {"us": np.zeros(0, dtype=np.int64), "zone": encode_zone(utc)},
                900)  # fmt: skip
    values.call("zero lease", hist, grid, 0)
    values.call("negative lease", hist, grid, -5)
    for label, age in (("2**63", 2**63), ("10**30", 10**30), ("-10**30", -(10**30))):
        values.call(f"lease {label}", hist, grid, str(age))
    values.call("unsorted grid", messy, {"us": grid["us"][::-7].copy(), "zone": grid["zone"]},
                900)  # fmt: skip
    return [measured, latest, values]


def _transition_case() -> list[Case]:
    case = Case(
        "thermallearning/rc2_transition",
        rc2_transition,
        "The exact RC2 transition of both model classes, and the refused durations.",
    )
    for model in (ELECTRIC, BUILDING):
        for seconds in (0.0, 0.25, 60.0, 300, 900.0, 3600.0, 86400.0 * 7, 1e7):
            case.call(f"{model['class']} {seconds!r}", model, seconds)
    for label, seconds in (("negative", -1.0), ("negative zero", -0.0), ("nan", float("nan")),
                           ("inf", float("inf")), ("bool", True)):  # fmt: skip
        case.call(label, ELECTRIC, seconds)
    sweep = Case(
        "thermallearning/rc2_transition_sweep",
        rc2_transition_sweep,
        "rc2_transition over seeded full-mantissa rates and durations.",
    )
    rng = np.random.default_rng(31415)
    size = 256
    rates = {
        "room_loss_per_hour": np.exp(rng.uniform(np.log(0.002), np.log(1.0), size)),
        "room_mass_exchange_per_hour": np.exp(rng.uniform(np.log(0.005), np.log(5.0), size)),
        "mass_capacity_ratio": np.exp(rng.uniform(np.log(0.2), np.log(40.0), size)),
        "gain_kelvin_per_kwh": np.exp(rng.uniform(np.log(0.02), np.log(30.0), size)),
    }
    durations = rng.uniform(0.0, 4.0 * 3600.0, size)
    durations[:3] = (0.0, 60.0, 300.0)
    swept = (*rates, "seconds")
    for model_class in MODELS:
        sweep.sweep(model_class, swept, *rates.values(), durations, model_class)
    return [case, sweep]


def _state_case(utc: Any, berlin: Any) -> Case:
    case = Case(
        "thermallearning/estimate_thermal_state",
        estimate_thermal_state,
        "The causal latent-mass filter and the projection to the plan start over simulated "
        "15-minute and one-minute histories with gaps, duplicates and shuffled entries, the "
        "room observation window, the model input override and history, and every refusal.",
    )
    hours = 72.0
    h = _history(21, hours, 900, berlin)
    end = hours * 3600
    now, start = _dt(end + 30, utc), _dt(end + 330, berlin)

    def call(label: str, hist: dict[str, Any], *, model: dict[str, Any] = ELECTRIC,
             now: Any = now, start: Any = start, age: Any = 1200, hours: Any = 24,
             **options: Any) -> None:  # fmt: skip
        case.call(label, model, hist["room"], hist["outdoor"], hist["power"], now, start, age,
                  hours, options)  # fmt: skip

    call("clean", h)
    call("clean building", h, model=BUILDING)
    call("start at now", h, start=_dt(end + 30, utc))
    call("start at lead limit", h, start=_dt(end + 930, utc))
    call("start past lead limit", h, start=_dt(end + 930.000001, utc))
    call("start before now", h, start=_dt(end + 29, utc))
    call("full gain", h, power_to_model_input=3.2, negative_idle_tolerance_w=5.0)
    for label, options in (
        ("zero gain", {"power_to_model_input": 0.0}),
        ("nan gain", {"power_to_model_input": float("nan")}),
        ("negative tolerance", {"negative_idle_tolerance_w": -1.0}),
        ("positive minimum", {"min_model_input_w": 1.0}),
        ("inf minimum", {"min_model_input_w": float("-inf")}),
        ("nan override", {"model_input_power_w": float("nan")}),
        ("override below minimum", {"model_input_power_w": -30000.5}),
        ("override below own minimum", {"model_input_power_w": -1500.4,
                                        "min_model_input_w": -1200.0}),
        ("override", {"model_input_power_w": 1800.0}),
        ("negative override", {"model_input_power_w": -2500.0}),
        ("zero minimum", {"model_input_power_w": 0.0, "min_model_input_w": 0.0}),
        ("zero window", {"room_observation_window_seconds": 0}),
        ("negative window", {"room_observation_window_seconds": -60}),
        ("window 3600", {"room_observation_window_seconds": 3600}),
        ("window 1800", {"room_observation_window_seconds": 1800}),
        ("window 900", {"room_observation_window_seconds": 900}),
        ("window 300", {"room_observation_window_seconds": 300}),
        ("window 3600 override", {"room_observation_window_seconds": 3600,
                                  "model_input_power_w": 900.0}),
    ):  # fmt: skip
        call(label, h, **options)
    for label, age, need in (("lease 900", 900, 24), ("lease 3600", 3600, 24),
                             ("all history", 1200, 72), ("too long history", 1200, 73),
                             ("no history needed", 1200, 0)):  # fmt: skip
        call(label, h, age=age, hours=need)
    messy = {
        "room": _perturb(22, h["room"], gaps=((40, 4),), duplicates=9, invalid=6, shuffle=True),
        "outdoor": _perturb(23, h["outdoor"], duplicates=5, shuffle=True),
        "power": _perturb(24, h["power"], gaps=((100, 1),), duplicates=7, invalid=4,
                          shuffle=True),
    }  # fmt: skip
    call("messy", messy)
    call("messy window", messy, room_observation_window_seconds=3600)
    gap = {**h, "room": _perturb(25, h["room"], gaps=((60, 12),), shuffle=True)}
    call("restart after gap", gap)
    call("restart after gap too short", gap, hours=48)
    late_gap = {**h, "room": _perturb(26, h["room"], gaps=((270, 12),))}
    call("long gap near the end", late_gap)
    sparse = {**h, "room": _perturb(27, h["room"], gaps=tuple((i, 1) for i in range(5, 280, 3)))}
    call("room coverage below ninety percent", sparse, age=1000)
    call("room coverage at a long lease", sparse, age=1799)
    stale = {**h, "power": _perturb(28, h["power"], gaps=((len(h["power"]["us"]) - 3, 3),))}
    call("stale power", stale)
    invalid_room = {**h, "room": {**h["room"], "status": h["room"]["status"].copy()}}
    invalid_room["room"]["status"][-1] = 2
    call("newest room invalid", invalid_room)
    negative = {**h, "power": {**h["power"], "values": h["power"]["values"].copy()}}
    negative["power"]["values"][-1] = -4.0
    call("negative power", negative)
    call("negative power tolerated", negative, negative_idle_tolerance_w=4.0)
    call("negative power tolerated window", negative, negative_idle_tolerance_w=4.0,
         room_observation_window_seconds=1800)  # fmt: skip
    # Ints beyond 2**53, which Python compares exactly: float(2**53 + 3) is 2**53 + 4.
    huge = {**h, "power": {**h["power"], "values": h["power"]["values"].copy()}}
    huge["power"]["values"][-1] = -float(2**53 + 4)
    call("int tolerance beyond 2**53", huge, negative_idle_tolerance_w=2**53 + 3)
    call("float tolerance beyond 2**53", huge, negative_idle_tolerance_w=float(2**53 + 3))
    call("int override beyond 2**53", h, model_input_power_w=-(2**53 + 5),
         min_model_input_w=-float(2**53 + 4))  # fmt: skip
    call("int minimum beyond 2**53", h, model_input_power_w=-float(2**53 + 4),
         min_model_input_w=-(2**53 + 3))  # fmt: skip
    call("int minimum", h, min_model_input_w=-30000)
    # Ints beyond 64 bits in the three options, as digits: math.isfinite takes 10**30 and
    # raises OverflowError for 10**400.
    for name in ("negative_idle_tolerance_w", "model_input_power_w", "min_model_input_w"):
        for label, value in (("10**30", 10**30), ("10**400", 10**400)):
            digits: dict[str, Any] = {name: str(value)}
            call(f"int {name} {label}", h, **digits)
    # The gain is checked before the tolerance converts: a zero gain refuses first.
    for label, value in (("10**400", 10**400), ("-10**400", -(10**400))):
        call(f"zero gain, tolerance {label}", h, power_to_model_input=0.0,
             negative_idle_tolerance_w=str(value))  # fmt: skip
    # The minimum is compared with each value of the model input history exactly:
    # -float(2**53 + 4) lies below the int -(2**53 + 3), whose float it is.
    short = _history(21, 1, 900, utc)
    heat = {**_history(29, 1, 900, utc)["power"], "key": "heat"}
    heat["values"][:] = -float(2**53 + 4)
    for kind, lower in (("int", -(2**53 + 3)), ("float", -float(2**53 + 3))):
        call(f"thermal history below {kind} minimum -(2**53 + 3)", short,
             now=_dt(3600 + 30, utc), start=_dt(3600 + 330, utc), hours=1,
             model_input_history=heat, min_model_input_w=lower)  # fmt: skip
    call("float window", h, room_observation_window_seconds=1800.5)
    # Leases and history lengths beyond 64 bits.
    call("lease 2**63", h, age=str(2**63))
    call("lease 10**30", h, age=str(10**30))
    call("negative lease beyond 64 bits", h, age=str(-(10**30)))
    call("history 10**30 hours", h, hours=str(10**30))
    call("history -10**30 hours", h, hours=str(-(10**30)))
    history = _perturb(29, {**h["power"], "key": "heat", "zone": encode_zone(berlin),
                            "values": h["power"]["values"] * 3.1 - 900.0}, shuffle=True)  # fmt: skip
    call("thermal history", h, model=BUILDING, model_input_history=history)
    call("thermal history with override", h, model=BUILDING, model_input_power_w=500.0,
         model_input_history=history)  # fmt: skip
    call("thermal history below minimum", h, model=BUILDING, model_input_history=history,
         min_model_input_w=-850.0)  # fmt: skip
    call("thermal history stale", h, model=BUILDING,
         model_input_history=_perturb(30, history, gaps=((0, len(history["us"]) - 4),)))  # fmt: skip
    call("thermal history empty", h, model=BUILDING,
         model_input_history=_table("heat", np.zeros(0, dtype=np.int64), np.zeros(0), utc))  # fmt: skip
    empty = _table("room", np.zeros(0, dtype=np.int64), np.zeros(0), utc)
    call("no room", {**h, "room": empty})
    call("no outdoor", {**h, "outdoor": empty})
    call("naive now", h, now=encode(datetime.datetime(2024, 1, 18, 0, 0, 30)),
         start=encode(datetime.datetime(2024, 1, 18, 0, 5, 30)))  # fmt: skip
    # One-minute room sensor with jitter, 15-minute power and outdoor.
    minute = _history(41, 30, 60, utc, room_round=None)
    jitter = np.random.default_rng(42).integers(-20, 20, len(minute["room"]["us"])) * US
    minute["room"] = {**minute["room"], "us": minute["room"]["us"] + jitter}
    slow = _history(41, 30, 900, utc)
    one = {"room": minute["room"], "outdoor": slow["outdoor"], "power": slow["power"]}
    end1 = 30 * 3600
    for label, window in (("one minute", None), ("one minute window 600", 600),
                          ("one minute window 3600", 3600)):  # fmt: skip
        windowed: dict[str, Any] = (
            {} if window is None else {"room_observation_window_seconds": window}
        )
        call(label, one, now=_dt(end1 + 5, utc), start=_dt(end1 + 605, utc), age=1200, **windowed)
    # Values bunched at the end of the window: three measured values, coverage below 80 %.
    us = minute["room"]["us"]
    bunched = {**minute, "room": _perturb(43, minute["room"], gaps=((len(us) - 31, 28),))}
    call("window coverage below eighty percent", bunched, now=_dt(end1 + 5, utc),
         start=_dt(end1 + 65, utc), age=300, room_observation_window_seconds=3600)  # fmt: skip
    # Power missing in the window before the newest power sample.
    holes = {**h, "power": _perturb(44, h["power"], gaps=((len(h["power"]["us"]) - 4, 2),))}
    call("projection inputs missing in window", holes, age=1000,
         room_observation_window_seconds=3600)  # fmt: skip
    return case


def _fit_case(utc: Any, berlin: Any) -> Case:
    case = Case(
        "thermallearning/fit_room_model",
        fit_room_model,
        "The bounded soft-L1 RC2 fit on five-minute grids of simulated rooms, with missing "
        "and negative values, the held-out admission bound, and every refusal.",
    )
    rng = np.random.default_rng(777)

    def grid(n: int, zone: Any, step: int = 300) -> dict[str, Any]:
        return {"us": (T0 + np.arange(n) * step) * US, "zone": encode_zone(zone)}

    for label, model, hours, noise in (("electric", ELECTRIC, 72, 0.02),
                                       ("thermal", BUILDING, 48, 0.0),
                                       ("noisy", ELECTRIC, 96, 0.08)):  # fmt: skip
        sim = _simulate(int(rng.integers(1 << 30)), hours, 300, model)
        n = len(sim["us"])
        room = sim["room"] + rng.normal(0.0, noise, n) if noise else sim["room"]
        basis = {"input_basis": "thermal"} if model is BUILDING else {}
        zone = berlin if label == "thermal" else utc
        case.call(label, grid(n, zone), room, sim["outdoor"], sim["power"], basis)
        if label == "electric":
            holes = room.copy()
            holes[rng.choice(n, 25, replace=False)] = np.nan
            power = sim["power"].copy()
            power[rng.choice(n, 10, replace=False)] = -5.0
            outdoor = sim["outdoor"].copy()
            outdoor[rng.choice(n, 5, replace=False)] = np.nan
            case.call("gaps", grid(n, utc), holes, outdoor, power, {})
            case.call("default basis named", grid(n, utc), room, sim["outdoor"], sim["power"],
                      {"input_basis": "electric"})  # fmt: skip
            case.call("unknown basis", grid(n, utc), room, sim["outdoor"], sim["power"],
                      {"input_basis": "gas"})  # fmt: skip
            short = slice(0, 287)
            case.call("too short", grid(287, utc), room[short], sim["outdoor"][short],
                      sim["power"][short], {})  # fmt: skip
            case.call("misaligned", grid(n, utc), room[:-1], sim["outdoor"], sim["power"], {})
            step = grid(n, utc)
            step["us"] = step["us"].copy()
            step["us"][100:] += US
            case.call("broken grid", step, room, sim["outdoor"], sim["power"], {})
            case.call("constant power", grid(n, utc), room, sim["outdoor"],
                      np.full(n, 1000.0), {})  # fmt: skip
            case.call("random room", grid(n, utc), rng.uniform(15.0, 25.0, n), sim["outdoor"],
                      sim["power"], {})  # fmt: skip
            sparse = room.copy()
            sparse[::5] = np.nan
            case.call("no full windows", grid(n, utc), sparse, sim["outdoor"], sim["power"], {})
    # The gates on one day of zeros with power pulses in the training part: a standard
    # deviation of exactly 50 W (100 W pulses) passes the power gate, 99 W pulses fail it
    # and 0 W fails the variation gate. One room value of 11.25 at index 282 makes the
    # held-out score exactly 0.75 K, the bound that still passes; its neighbours pass and
    # fail.
    for height in (0.0, 99.0, 100.0, 101.0):
        for last in (11.249999999999998, 11.25, 11.250000000000002):
            gated = np.zeros(288)
            gated[282] = last
            pulses = np.zeros(288)
            pulses[1:192:2] = height
            case.call(f"gates {height:g} W, held-out {last!r}", grid(288, berlin), gated,
                      np.zeros(288), pulses, {})  # fmt: skip
    # Near 20 °C every error is a multiple of 2**-48 and its sum is exact in any order;
    # shifted to 0 °C (the model is linear in the outdoor temperature) the order counts.
    sim = _simulate(999, 72, 300, ELECTRIC)
    n = len(sim["us"])
    room = sim["room"] - 20.5 + rng.normal(0.0, 0.02, n)
    case.call("shifted to zero", grid(n, utc), room, sim["outdoor"] - 20.5, sim["power"], {})
    # More seeded rooms of other lengths: each held-out mean is a new pairwise sum.
    for k, hours in enumerate((36, 44, 60, 84, 100, 120, 130, 150)):
        model = BUILDING if k % 2 else ELECTRIC
        sim = _simulate(1000 + k, hours, 300, model)
        n = len(sim["us"])
        room = sim["room"] + rng.normal(0.0, 0.01 + 0.01 * k, n)
        basis = {"input_basis": "thermal"} if model is BUILDING else {}
        case.call(f"seed {k} {hours} hours", grid(n, utc), room, sim["outdoor"], sim["power"],
                  basis)  # fmt: skip
    return case


def _prior_cases() -> list[Case]:
    rng = np.random.default_rng(2718)
    hourly = 8.0 + 9.0 * np.sin(2 * np.pi * (np.arange(8760) / 8760 - 0.3))
    hourly = hourly + rng.normal(0.0, 3.0, 8760)
    leap = np.concatenate([hourly, hourly[:24]])
    quarter = np.repeat(hourly, 4) + rng.normal(0.0, 0.5, 35040)
    case = Case(
        "thermallearning/annual_heat_loss_prior",
        annual_heat_loss_prior,
        "W/K from a declared space heat and one complete weather year, and the refusals.",
    )
    for label, delivered, weather, limit, options in (
        ("hourly", 12000.0, hourly, 15.0, {}),
        ("leap year", 12000, leap, 15, {}),
        ("quarter hours", 9500.5, quarter, 14.5, {"interval_seconds": 900}),
        ("daily", 9500.5, hourly[:365], 16.0, {"interval_seconds": 86400}),
        ("one value", 9500.5, hourly[:1], 16.0, {"interval_seconds": 31536000}),
        ("zero heat", 0.0, hourly, 15.0, {}),
        ("nan heat", float("nan"), hourly, 15.0, {}),
        ("inf limit", 12000.0, hourly, float("inf"), {}),
        ("zero interval", 12000.0, hourly, 15.0, {"interval_seconds": 0}),
        ("short year", 12000.0, hourly[:-1], 15.0, {}),
        ("wrong interval", 12000.0, hourly, 15.0, {"interval_seconds": 900}),
        ("nan weather", 12000.0, np.where(np.arange(8760) == 77, np.nan, hourly), 15.0, {}),
        ("warm year", 12000.0, hourly + 40.0, 15.0, {}),
        ("limit at the minimum", 12000.0, hourly, float(hourly.min()), {}),
    ):  # fmt: skip
        case.call(label, delivered, weather, limit, options)
    # Int amounts: Python multiplies by 1000 exactly and rounds the product once.
    year = {"interval_seconds": 31536000}
    for amount in (2**53 + 1, 2**53 + 5, 2**55 + 3, 2**60 + 125, 10**18 + 69,
                   900000000000000001, 2**63 - 1, True):  # fmt: skip
        case.call(f"int {amount}", amount, np.array([0.0]), 1.0, year)
    for label, amount_arg, limit_arg in (
        ("int beyond 64 bits", str(10**30 + 7), 1.0),
        ("int limit", 12000, 2**53 + 1),
        ("negative int beyond 64 bits", str(-(10**30)), 1.0),
        ("product beyond the float range", str(10**306), 1.0),
        ("int beyond the float range", str(10**400), 1.0),
        ("int limit beyond the float range", 12000, str(10**400)),
        ("nan before the int limit", float("nan"), str(10**400)),
        ("negative int limit beyond the float range", 12000, str(-(10**400))),
    ):
        case.call(label, amount_arg, np.array([0.0]), limit_arg, year)
    # Int readings and an int limit: Python subtracts the ints, multiplies by the int
    # interval and divides by 3600 as ints, each step exact until the one rounding.
    for label, reading, limit_arg in (
        ("int reading 2**53, int limit 2**53 + 1", 2**53, 2**53 + 1),
        ("int reading 2**53, int limit 2**53 + 3", 2**53, 2**53 + 3),
        ("int reading -2**53 - 2, int limit -2**53 - 1", -(2**53) - 2, -(2**53) - 1),
        ("int reading 0, int limit 2**53 + 1", 0, 2**53 + 1),
        ("int reading 0, int limit 2**53 + 3", 0, 2**53 + 3),
        ("int reading 0, int limit 10**306", 0, str(10**306)),
    ):
        case.call(label, 1, np.array([reading], dtype=np.int64), limit_arg, year)
    # At 1200 s the int term (2**60 + 32) * 1200 / 3600 is no int: one rounding of the
    # exact quotient differs from float(product) / 3600.
    third = np.full(26280, 2**60 + 32, dtype=np.int64)
    third[0] = 0
    case.call("int readings at 1200 s, one 2**60 + 32 below the limit", 1, third, 2**60 + 32,
              {"interval_seconds": 1200})  # fmt: skip
    half = {"interval_seconds": 15768000}
    for label, readings, limit_arg in (
        ("mixed readings, int limit", [0, 0.5], 2**53 + 1),
        ("mixed readings", [3, 2.5], 15),
        ("int reading, float limit", [7, 1.5], 15.5),
        ("int reading beyond 64 bits", [str(-(10**30)), 1.0], 15),
        ("int reading beyond the float range", [0, str(10**400)], 15),
        ("int readings above the limit", [20, 21], 15),
    ):
        case.call(label, 1, readings, limit_arg, half)
    sweep = Case(
        "thermallearning/annual_heat_loss_prior_sweep",
        annual_heat_loss_prior_sweep,
        "annual_heat_loss_prior over seeded full-mantissa amounts and heating limits.",
    )
    size = 128
    swept = ("delivered_space_heat_kwh", "heating_limit_c")
    sweep.sweep("hourly", swept, rng.uniform(500.0, 40000.0, size), rng.uniform(5.0, 22.0, size),
                hourly, 3600)  # fmt: skip
    sweep.sweep("quarter hours", swept, rng.uniform(500.0, 40000.0, size),
                rng.uniform(5.0, 22.0, size), quarter, 900)  # fmt: skip
    return [case, sweep]


def record() -> list[Case]:
    """Record the cases of the room-state estimate and the RC2 fit."""
    with _bundled_zone_data(), _frozen_clock():
        utc, berlin = datetime.timezone.utc, zoneinfo.ZoneInfo("Europe/Berlin")
        return [
            *_sample_cases(utc, berlin),
            *_transition_case(),
            _state_case(utc, berlin),
            _fit_case(utc, berlin),
            *_prior_cases(),
        ]
