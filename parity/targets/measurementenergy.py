"""Golden cases of ``akkudoktoreos/measurement/energy.py``.

Values with dates cross in the form of ``parity/pydantictimecodec.py``. A sample history
is either such a list of ``(date-time, value)`` pairs or a table ``{"us": int64 POSIX
microseconds, "value": float64, "none": bool}`` whose rows are ``datetime.datetime`` in
``datetime.timezone.utc`` (``EPOCH + timedelta(microseconds=us)``) with the value, or
``None`` where ``none`` is set. A quality table ``{"us", "status" (index into
``STATUSES``), "reset", "generation"}`` is the dict ``{us / 10**6: SampleQuality(...)}``.
A channel is the dict of its fields, built with ``MeasurementChannelSettings.model_construct``
(the conversion reads the fields and never validates them). The intervals are returned as
columns: POSIX microseconds of every date-time, ``0.0`` and a mark for ``None``, and the
distinct ``[class, zone]`` forms of all date-times.
"""

import datetime
import enum
import zoneinfo
from typing import Any

import numpy as np
import pendulum

from akkudoktoreos.measurement import energy as en
from akkudoktoreos.measurement.measurement import MeasurementChannelSettings
from akkudoktoreos.measurement.quality import SampleQuality
from akkudoktoreos.utils.datetimeutil import to_datetime
from parity.case import Case
from parity.pydantictimecodec import decode, encode

UTC = datetime.timezone.utc
EPOCH = datetime.datetime(1970, 1, 1, tzinfo=UTC)
BERLIN = zoneinfo.ZoneInfo("Europe/Berlin")
US = 1_000_000
STATUSES: tuple[Any, ...] = ("measured", "estimated", "invalid", "unavailable")
# 2024-10-25 22:00 UTC: two days before the end of daylight saving time in Berlin.
T_FALL = 1729893600
# 2024-03-29 23:00 UTC: two days before its start.
T_SPRING = 1711753200


class Level(enum.IntEnum):
    """An int enum: ``isinstance(Level.HIGH, int)`` holds."""

    HIGH = 7


# --------------------------------------------------------------------------------------
# Wrappers
# --------------------------------------------------------------------------------------


def valid_reading(value: Any, quality: Any) -> Any:
    """``valid_reading`` of an encoded value and the fields of a quality (or ``None``)."""
    reading = Level.HIGH if value == ["enum", "Level", "HIGH"] else decode(value, {})
    return en.valid_reading(reading, None if quality is None else SampleQuality(**quality))


def valid_reading_each(values: np.ndarray, statuses: np.ndarray) -> dict[str, Any]:
    """``valid_reading`` per float; a status of -1 is no quality, else an index of STATUSES."""
    result, none = np.zeros(len(values)), np.zeros(len(values), dtype=bool)
    for i, (value, status) in enumerate(zip(values, statuses)):
        quality = None if status < 0 else SampleQuality(status=STATUSES[status])
        reading = en.valid_reading(float(value), quality)
        if reading is None:
            none[i] = True
        else:
            result[i] = reading
    return {"value": result, "none": none}


def hourly_energy_to_meter_readings(hours: Any) -> Any:
    """``hourly_energy_to_meter_readings`` of encoded pairs, its result encoded."""
    return encode(en.hourly_energy_to_meter_readings(decode(hours, {})))


def _us(value: datetime.datetime) -> int:
    return (value - EPOCH) // datetime.timedelta(microseconds=1)


def _samples(samples: Any) -> list[tuple[Any, Any]]:
    if isinstance(samples, list):
        return decode(samples, {})
    return [
        (EPOCH + datetime.timedelta(microseconds=int(us)), None if none else float(value))
        for us, value, none in zip(samples["us"], samples["value"], samples["none"])
    ]


def _quality(table: Any) -> Any:
    if table is None:
        return None
    return {
        int(us) / US: SampleQuality(status=STATUSES[status], reset=bool(reset), generation=gen)
        for us, status, reset, gen in zip(
            table["us"], table["status"], table["reset"], table["generation"]
        )
    }


def _columns(intervals: list[en.EnergyInterval]) -> dict[str, Any]:
    forms: list[Any] = []

    def us(value: datetime.datetime) -> int:
        code = encode(value)
        form = [code[1], code[4]]
        if form not in forms:
            forms.append(form)
        return _us(value)

    def number(value: Any) -> float:
        return 0.0 if value is None else value

    return {
        "start_us": np.array([us(i.start) for i in intervals], dtype=np.int64),
        "end_us": np.array([us(i.end) for i in intervals], dtype=np.int64),
        "energy_wh": np.array([number(i.energy_wh) for i in intervals]),
        "energy_none": np.array([i.energy_wh is None for i in intervals], dtype=bool),
        "observed_energy_wh": np.array([number(i.observed_energy_wh) for i in intervals]),
        "observed_none": np.array([i.observed_energy_wh is None for i in intervals], dtype=bool),
        "coverage_seconds": np.array([i.coverage_seconds for i in intervals]),
        "status": [i.coverage_status for i in intervals],
        "methods": [",".join(i.methods) for i in intervals],
        "flags": [",".join(i.flags) for i in intervals],
        "ranges": [[us(t) for pair in i.coverage_ranges for t in pair] for i in intervals],
        "forms": forms,
    }


def energy_intervals(
    samples: Any,
    channel: Any,
    start: Any,
    end: Any,
    interval_seconds: Any,
    quality: Any,
    overlapping: Any = (),
) -> dict[str, Any]:
    """``energy_intervals`` of a history, a channel and a window, as columns."""
    intervals = en.energy_intervals(
        _samples(samples),
        MeasurementChannelSettings.model_construct(**decode(channel, {})),
        decode(start, {}),
        decode(end, {}),
        decode(interval_seconds, {}),
        _quality(quality),
        frozenset(overlapping),
    )
    return _columns(intervals)


def overlapping_readings(timestamps: Any, channel: Any) -> list[float]:
    """``overlapping_readings`` of a channel, sorted."""
    return sorted(
        en.overlapping_readings(
            timestamps, MeasurementChannelSettings.model_construct(**decode(channel, {}))
        )
    )


# --------------------------------------------------------------------------------------
# Inputs
# --------------------------------------------------------------------------------------


def _dt(seconds: float, zone: Any = UTC) -> Any:
    """The encoded ``datetime`` at a POSIX time (whole microseconds) in a zone."""
    return encode((EPOCH + datetime.timedelta(microseconds=round(seconds * US))).astimezone(zone))


def _pdt(seconds: float, zone: str = "Europe/Berlin") -> Any:
    """The encoded pendulum ``DateTime`` at a POSIX time in a zone."""
    instant = EPOCH + datetime.timedelta(microseconds=round(seconds * US))
    return encode(pendulum.instance(instant).in_timezone(zone))


def _table(us: Any, value: Any, none: Any = None) -> dict[str, Any]:
    return {
        "us": np.asarray(us, dtype=np.int64),
        "value": np.asarray(value, dtype=np.float64),
        "none": np.zeros(len(us), dtype=bool) if none is None else np.asarray(none, dtype=bool),
    }


def _pairs(*pairs: tuple[Any, Any]) -> Any:
    return encode([tuple(pair) for pair in pairs])


def _qtable(rows: list[tuple[int, int, bool, Any]]) -> dict[str, Any]:
    return {
        "us": np.array([r[0] for r in rows], dtype=np.int64),
        "status": np.array([r[1] for r in rows], dtype=np.int64),
        "reset": np.array([r[2] for r in rows], dtype=bool),
        "generation": [r[3] for r in rows],
    }


def _gaps(rng: np.random.Generator, n: int, count: int, longest: int) -> np.ndarray:
    keep = np.ones(n, dtype=bool)
    for _ in range(count):
        first = int(rng.integers(1, n - longest - 1))
        keep[first : first + int(rng.integers(2, longest))] = False
    return keep


def _power(seed: int, t0: int, hours: float, step: int, kilo: bool = False) -> dict[str, Any]:
    """A jittered power history with gaps, nulls, NaN and infinities."""
    rng = np.random.default_rng(seed)
    n = int(hours * 3600 // step)
    us = (t0 + np.arange(n) * step) * US + rng.integers(-step * US // 4, step * US // 4, n)
    keep = _gaps(rng, n, 4, 40)
    us = us[keep]
    value = rng.uniform(-200.0, 4200.0, len(us)) / (1000.0 if kilo else 1.0)
    value[rng.random(len(us)) < 0.002] = np.nan
    value[rng.random(len(us)) < 0.001] = np.inf
    none = rng.random(len(us)) < 0.003
    return _table(us, value, none)


def _meter(seed: int, t0: int, hours: float, step: int) -> dict[str, Any]:
    """A cumulative kWh meter with jitter, gaps, nulls, two resets and a decrease."""
    rng = np.random.default_rng(seed)
    n = int(hours * 3600 // step)
    us = (t0 + np.arange(n) * step) * US + rng.integers(-step * US // 5, step * US // 5, n)
    value = 12345.0 + np.cumsum(rng.exponential(0.04, n))
    value[n // 3 :] -= value[n // 3] - 0.002  # a reset to almost zero
    value[2 * n // 3] -= 0.5  # one reading below its predecessor
    keep = _gaps(rng, n, 3, 30)
    us, value = us[keep], value[keep]
    none = rng.random(len(us)) < 0.003
    value[rng.random(len(us)) < 0.002] = np.nan
    return _table(us, value, none)


def _intervals(seed: int, t0: int, hours: float, step: int) -> dict[str, Any]:
    """Interval energies [Wh] on a grid of ``step`` with gaps and nulls."""
    rng = np.random.default_rng(seed)
    n = int(hours * 3600 // step)
    us = (t0 + np.arange(n) * step) * US
    keep = _gaps(rng, n, 4, 12)
    us = us[keep]
    value = rng.uniform(0.0, 600.0, len(us))
    none = rng.random(len(us)) < 0.03
    return _table(us, value, none)


def _qualities(seed: int, table: dict[str, Any], generations: bool = False) -> dict[str, Any]:
    """Qualities for some samples of a table, and two keys of no sample."""
    rng = np.random.default_rng(seed)
    rows = []
    us = table["us"]
    half = len(us) // 2
    marked = rng.random(len(us)) < 0.02
    for index in range(len(us)):
        if not (marked[index] or generations):
            continue
        status = int(rng.integers(0, 4)) if marked[index] else 0
        reset = bool(marked[index] and rng.random() < 0.1)
        generation = ("meter-a" if index < half else "meter-b") if generations else None
        rows.append((int(us[index]), status, reset, generation))
    rows += [(int(us[0]) + 1, 2, False, None), (int(us[-1]) + 7, 3, True, None)]
    return _qtable(rows)


POWER_HOLD = {"quantity": "power", "unit": "W", "integration_method": "hold",
              "max_gap_seconds": 300}  # fmt: skip
POWER_LINEAR = {**POWER_HOLD, "integration_method": "linear"}
POWER_KW = {**POWER_LINEAR, "unit": "kW"}
METER = {"quantity": "cumulative_energy", "unit": "kWh", "max_gap_seconds": 900}
METER_WH = {"quantity": "cumulative_energy", "unit": "Wh"}
INTERVAL_START = {"quantity": "interval_energy", "unit": "Wh", "interval_seconds": 900,
                  "timestamp_reference": "start"}  # fmt: skip
INTERVAL_END = {**INTERVAL_START, "timestamp_reference": "end"}


# --------------------------------------------------------------------------------------
# Cases
# --------------------------------------------------------------------------------------


def _valid_reading_case() -> Case:
    case = Case(
        "measurement/energy/valid_reading",
        valid_reading,
        "Raw readings of every kind (None, bools, ints near and beyond the floats, an int "
        "enum, floats with their specials, text, a list) with no quality and each status.",
    )
    values: list[tuple[str, Any]] = [
        ("None", None), ("True", True), ("False", False), ("0", 0), ("-5", -5),
        ("2**53 + 1", 2**53 + 1), ("2**63 - 1", 2**63 - 1), ("-2**63", -(2**63)),
        ("2**70", encode(2**70)), ("-2**1023 * 3", encode(-(2**1023) * 3)),
        ("2**1024 - 2**970", encode(2**1024 - 2**970)),
        ("2**1024 - 2**970 - 1", encode(2**1024 - 2**970 - 1)),
        ("10**400", encode(10**400)), ("1.5", 1.5), ("-0.0", -0.0), ("nan", float("nan")),
        ("inf", float("inf")), ("-inf", float("-inf")), ("5e-324", 5e-324),
        ("text", "1.0"), ("list", encode([1.0])), ("enum", ["enum", "Level", "HIGH"]),
    ]  # fmt: skip
    qualities: list[tuple[str, Any]] = [("no quality", None)] + [
        (status, {"status": status}) for status in STATUSES
    ]
    for label, value in values:
        for quality_label, quality in qualities:
            case.call(f"{label}, {quality_label}", value, quality)
    case.call("1.5, measured reset", 1.5, {"reset": True, "generation": "g"})
    return case


def _valid_reading_each_case() -> Case:
    case = Case(
        "measurement/energy/valid_reading_each",
        valid_reading_each,
        "Full-mantissa floats with NaN, infinities and zeros, each with no quality or a status.",
    )
    rng = np.random.default_rng(101)
    values = rng.standard_normal(512) * 10.0 ** rng.integers(-300, 300, 512)
    values[::17] = np.nan
    values[5::23] = np.inf
    values[7::29] = -np.inf
    values[11::31] = -0.0
    statuses = rng.integers(-1, 4, 512)
    case.sweep("seeded floats", ("values", "statuses"), values, statuses)
    return case


def _hourly_case() -> Case:
    case = Case(
        "measurement/energy/hourly_energy_to_meter_readings",
        hourly_energy_to_meter_readings,
        "Hours of every date-time class and zone, shuffled, given twice, across both changes "
        "of the clock in Berlin, naive in the UTC process, at the end of year 9999.",
    )
    rng = np.random.default_rng(202)

    def hours(t0: int, count: int, make: Any) -> list[tuple[Any, float]]:
        return [(make(t0 + 3600 * i), float(e)) for i, e in enumerate(rng.uniform(0, 3, count))]

    def pydantic(seconds: int) -> Any:
        return to_datetime(EPOCH + datetime.timedelta(seconds=seconds), in_timezone="Europe/Berlin")

    def stdlib(seconds: int) -> Any:
        return (EPOCH + datetime.timedelta(seconds=seconds)).astimezone(BERLIN)

    def pend(seconds: int) -> Any:
        return pendulum.from_timestamp(seconds, tz="Europe/Berlin")

    case.call("empty", encode([]))
    fall = hours(T_FALL, 50, pydantic)
    case.call("pydantic, fall back", encode(fall))
    spring = hours(T_SPRING, 50, pydantic)
    case.call("pydantic, spring forward", encode(spring))
    shuffled = list(fall)
    rng.shuffle(shuffled)
    case.call("pydantic, shuffled", encode(shuffled))
    twice = fall[:10] + [(fall[3][0], 99.0), (stdlib(T_FALL + 3 * 3600), 7.0)] + fall[10:20]
    case.call("hour given twice, last value and date", encode(twice))
    case.call("stdlib Berlin, fall back (wall clock)", encode(hours(T_FALL, 40, stdlib)))
    case.call("stdlib Berlin, spring forward", encode(hours(T_SPRING, 40, stdlib)))
    case.call("pendulum Berlin, fall back", encode(hours(T_FALL, 40, pend)))
    case.call(
        "stdlib UTC, half hours",
        encode(hours(T_FALL + 1800, 6, lambda s: EPOCH + datetime.timedelta(seconds=s))),
    )
    naive = [(datetime.datetime(2024, 10, 27, h), 0.25 * h) for h in (3, 1, 2)]
    case.call("naive, local time UTC", encode(naive))
    specials = [(pydantic(T_FALL + 3600 * i), e) for i, e in
                enumerate((0.1, float("nan"), 0.2, float("inf"), -0.0, 1e308, 1e308))]  # fmt: skip
    case.call("special energies", encode(specials))
    last = datetime.datetime(9999, 12, 31, 22, tzinfo=UTC)
    case.call("end of year 9999", encode([(last, 1.0), (last + datetime.timedelta(hours=1), 2.0)]))
    case.call("before 1970", encode(hours(-7200, 4, pydantic)))
    return case


def _overlapping_case() -> Case:
    case = Case(
        "measurement/energy/overlapping_readings",
        overlapping_readings,
        "Readings less than the duration of a source interval apart, with fractions of a "
        "second, runs of them, and the channels without source intervals.",
    )
    t = 1_700_000_000.0
    mixed = [t, t + 900, t + 1500, t + 1800, t + 2700, t + 3599.999999, t + 4500, t + 9000]
    for label, channel in (
        ("start", INTERVAL_START), ("end", INTERVAL_END),
        ("300 s", {**INTERVAL_START, "interval_seconds": 300}),
        ("2**70 s", {**INTERVAL_START, "interval_seconds": 2**70}),
        ("0 s", {**INTERVAL_START, "interval_seconds": 0}),
        ("no duration", {**INTERVAL_START, "interval_seconds": None}),
        ("meter", {**METER_WH, "interval_seconds": 900}), ("power", POWER_HOLD),
    ):  # fmt: skip
        case.call(label, mixed, encode(channel))
    case.call("none", [], encode(INTERVAL_START))
    case.call("one", [t], encode(INTERVAL_START))
    return case


def _energy_case() -> Case:  # noqa: PLR0915
    case = Case(
        "measurement/energy/energy_intervals",
        energy_intervals,
        "Every branch with small histories, then realistic power, meter and interval "
        "histories over several days with gaps, nulls, resets and invalid samples across "
        "the changes of the clock in Berlin.",
    )
    t = 1_700_000_000
    w0, w1 = _dt(t), _dt(t + 3600)
    small = _pairs(*((EPOCH + datetime.timedelta(seconds=t + s), v) for s, v in
                     ((-60, 100.0), (0, 200.0), (120, 300.0), (600, 400.0), (900, 500.0),
                      (1800, None), (2400, 700.0), (3700, 800.0))))  # fmt: skip

    def call(label: str, samples: Any, channel: Any, start: Any = w0, end: Any = w1,
             interval: Any = 900, quality: Any = None, **more: Any) -> None:  # fmt: skip
        case.call(label, samples, encode(channel), start, end, encode(interval), quality, **more)

    # Refusals, in the order the reference checks them.
    for quantity, unit in (("temperature", "degC"), ("presence", "1")):
        call(f"{quantity} channel", small, {"quantity": quantity, "unit": unit})
    naive = encode(datetime.datetime(2023, 11, 14, 22, 13, 20))
    call("naive start", small, POWER_HOLD, start=naive)
    call("naive end", small, POWER_HOLD, end=naive)
    call("naive start and end of the past", small, POWER_HOLD, start=naive, end=w0)
    call("end equals start", small, POWER_HOLD, end=w0)
    call("end before start", small, POWER_HOLD, start=w1, end=w0)
    call("end before start, naive sample", _pairs((datetime.datetime(2023, 1, 1), 1.0)),
         POWER_HOLD, start=w1, end=w0)  # fmt: skip
    call("interval 0", small, POWER_HOLD, interval=0)
    call("interval -900", small, POWER_HOLD, interval=-900)
    call("interval 2**70", small, POWER_HOLD, interval=2**70)
    call("interval 10**400", small, POWER_HOLD, interval=10**400)
    call("interval 10**400, no samples", encode([]), POWER_HOLD, interval=10**400)
    call("naive sample", _pairs((datetime.datetime(2023, 1, 1), 1.0)), POWER_HOLD)
    dup = EPOCH + datetime.timedelta(seconds=t + 60)
    call("duplicate times", _pairs((dup, 1.0), (dup, 2.0)), POWER_HOLD)
    call("duplicate instants in two zones", _pairs((dup, 1.0), (dup.astimezone(BERLIN), 2.0)),
         POWER_HOLD)  # fmt: skip
    call("interval energy without duration, no samples", encode([]),
         {"quantity": "interval_energy", "unit": "Wh", "timestamp_reference": "start"})  # fmt: skip
    call("overlapping source intervals", small, INTERVAL_START)
    call("overlapping source intervals, end reference", small, INTERVAL_END)

    # Small histories, every channel.
    call("no samples", encode([]), POWER_HOLD)
    call("one sample", _pairs((dup, 1.0)), POWER_HOLD)
    for label, channel in (
        ("power hold", POWER_HOLD), ("power linear", POWER_LINEAR), ("power kW", POWER_KW),
        ("power without method", {"quantity": "power", "unit": "W", "max_gap_seconds": 300}),
        ("power without gap", {"quantity": "power", "unit": "W", "integration_method": "hold"}),
        ("power gap 2**70", {**POWER_LINEAR, "max_gap_seconds": 2**70}),
        ("power gap 600", {**POWER_LINEAR, "max_gap_seconds": 600}),
        ("meter kWh", {**METER, "max_gap_seconds": 600}), ("meter Wh", METER_WH),
    ):  # fmt: skip
        call(label, small, channel)
        call(f"{label}, 7 s", small, channel, end=_dt(t + 1000), interval=7)
        call(f"{label}, odd window", small, channel, start=_dt(t + 0.123457), end=_dt(t + 3599.9),
             interval=600)  # fmt: skip
    grid = _pairs(*((EPOCH + datetime.timedelta(seconds=t + s), v) for s, v in
                    ((0, 100.0), (900, 250.5), (1800, None), (2700, 75.25), (4500, 10.0))))  # fmt: skip
    for label, channel in (("interval start", INTERVAL_START), ("interval end", INTERVAL_END),
                           ("interval kWh", {**INTERVAL_START, "unit": "kWh"}),
                           ("interval 300 s", {**INTERVAL_END, "interval_seconds": 300})):  # fmt: skip
        call(label, grid, channel)
        call(f"{label}, 600 s", grid, channel, interval=600)
        call(f"{label}, 3600 s from a quarter", grid, channel, start=_dt(t + 450),
             end=_dt(t + 5400), interval=3600)  # fmt: skip
    call("interval duration 0", grid, {**INTERVAL_START, "interval_seconds": 0})
    call(
        "interval duration 0, nulls", _pairs((dup, None)), {**INTERVAL_START, "interval_seconds": 0}
    )
    call("interval duration -900", grid, {**INTERVAL_START, "interval_seconds": -900})
    call("interval duration 10**400", grid, {**INTERVAL_START, "interval_seconds": 10**400})
    call("interval duration 2**70", grid, {**INTERVAL_END, "interval_seconds": 2**70})
    call("interval without reference", grid, {**INTERVAL_START, "timestamp_reference": None})

    # Gaps at the bound: exactly max_gap_seconds apart, and one microsecond more.
    at = [EPOCH + datetime.timedelta(seconds=t + s) for s in (0, 300, 600)]
    call("gap at the bound", _pairs((at[0], 1.0), (at[1], 2.0), (at[2], 3.0)), POWER_LINEAR)
    over = at[1] + datetime.timedelta(microseconds=1)
    call("gap one microsecond over", _pairs((at[0], 1.0), (over, 2.0), (at[2], 3.0)), POWER_LINEAR)

    # Coverage missing by a few microseconds: complete only below 1e-6 seconds.
    steady = _table((t + np.arange(5) * 300) * US, [500.0, 510.0, 520.0, 530.0, 540.0])
    for missing in (1, 2, 3, 11):
        call(f"coverage {missing} us short", steady, POWER_LINEAR, start=_dt(t - missing / US),
             end=_dt(t + 1200), interval=600)  # fmt: skip
    # Near the epoch a slot of one microsecond is 1e-6 exactly: no coverage misses it by
    # exactly the bound, which is not below it.
    call("one empty microsecond at the epoch", _table([], []), POWER_LINEAR, start=_dt(0),
         end=_dt(1 / US), interval=600)  # fmt: skip
    # Interval energy on a grid off whole seconds: `time - d + d` misses `time` by an ulp.
    for offset in (123457, 987651, 500001):
        for reference in ("end", "start"):
            off = _table((t + np.arange(12) * 300) * US + offset, 10.0 + np.arange(12) * 0.37)
            call(f"interval grid {offset} us off, {reference} reference", off,
                 {**INTERVAL_START, "interval_seconds": 300, "timestamp_reference": reference},
                 start=_dt(t), end=_dt(t + 3300), interval=900)  # fmt: skip
    for label, base in (("near the epoch", 0), ("near 2**31 s", 2**31 - 1500)):
        for reference in ("end", "start"):
            off = _table((base + np.arange(12) * 300) * US + 123457, 10.0 + np.arange(12) * 0.37)
            call(f"interval grid {label}, {reference} reference", off,
                 {**INTERVAL_START, "interval_seconds": 300, "timestamp_reference": reference},
                 start=_dt(base), end=_dt(base + 3300), interval=900)  # fmt: skip
    # `_date` merges two ranges whose floats differ by less than a microsecond.
    for us, duration, window in ((394889710, 300, (0, 1200)), (-763219382, 3600, (-5000, 3000))):
        call(f"sub-microsecond gap at {us} us, {duration} s", _table(
             np.array([us, us + duration * US]), [1.0, 2.0]),
             {**INTERVAL_END, "interval_seconds": duration}, start=_dt(window[0]),
             end=_dt(window[1]), interval=window[1] - window[0])  # fmt: skip
    tight = _table(np.array([t * US, (t + 900) * US - 1]), [5.0, 6.0])
    call("source intervals one microsecond overlapping", tight, INTERVAL_START)
    call("source intervals touching", _table(np.array([t, t + 900]) * US, [5.0, 6.0]), INTERVAL_END)

    # Overlapping source intervals are left out in full, by the times given too.
    five = np.arange(-1, 6) * 900 + np.array([0, 0, 0, -300, 0, 0, 0])
    some = _table((t + five) * US, 10.0 + np.arange(7) * 0.37, [i == 3 for i in range(7)])
    given = [t - 900.0, t + 3600.0, t + 1.0]
    for label, channel in (("start", INTERVAL_START), ("end", INTERVAL_END)):
        for window in (900, 600, 3600):
            call(f"one reading out of place, {label}, {window} s", some, channel, interval=window)
        call(f"overlaps of the caller, {label}", some, channel, end=_dt(t + 5400),
             quality=_qtable([(t * US, 1, False, None), ((t + 1500) * US, 2, False, None)]),
             overlapping=given)  # fmt: skip
    call("overlaps of the caller, power", steady, POWER_LINEAR, overlapping=[float(t)])

    # Readings of every kind and qualities with resets and generations.
    kinds = _pairs(*((EPOCH + datetime.timedelta(seconds=t + 300 * i), v) for i, v in
                     enumerate((100, 2**70, True, "1.0", float("nan"), 250.0, float("inf"),
                                -0.0, 2**53 + 1, 1e308, -1e308, 300.0, 400.0))))  # fmt: skip
    for label, channel in (("power", POWER_LINEAR), ("meter", METER_WH)):
        call(f"readings of every kind, {label}", kinds, channel, end=_dt(t + 3900), interval=300)
    big = _pairs((EPOCH + datetime.timedelta(seconds=t), 10**400), (dup, 1.0))
    call("reading 10**400", big, POWER_HOLD)
    meter = _table((t + np.arange(13) * 300) * US,
                   [1.0, 2.0, 3.0, 2.5, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0])  # fmt: skip
    rows = [((t + 300 * i) * US, s, r, g) for i, s, r, g in
            ((1, 1, False, None), (4, 2, False, None), (5, 0, True, None), (7, 0, False, "x"),
             (8, 0, False, "x"), (9, 3, False, "x"), (10, 0, False, "y"))]  # fmt: skip
    for label, channel in (("meter", METER_WH), ("power linear", POWER_LINEAR),
                           ("power hold", POWER_HOLD),
                           ("interval", {**INTERVAL_END, "interval_seconds": 300})):  # fmt: skip
        call(f"qualities, {label}", meter, channel, end=_dt(t + 3900), interval=300,
             quality=_qtable(rows))  # fmt: skip
        call(f"qualities, {label}, empty dict", meter, channel, end=_dt(t + 3900), interval=600,
             quality=_qtable([]))  # fmt: skip
    call("before 1970", _table(np.arange(-5, 6) * 700 * US, np.arange(11) * 1.5), METER_WH,
         start=_dt(-3000.5), end=_dt(3000.25), interval=900)  # fmt: skip
    huge = _table((t + np.arange(4) * 60) * US, [1e308, -1e308, 1e308, 0.0])
    call("powers beyond the floats", huge, {**METER_WH, "unit": "kWh"}, interval=60)

    # Windows given in a zone at the changes of the clock: the instants count.
    hour = _table((T_FALL + 86400 + np.arange(-2, 40) * 300) * US, np.full(42, 1000.0))
    fold0 = encode(datetime.datetime(2024, 10, 27, 2, 30, tzinfo=BERLIN))
    fold1 = encode(datetime.datetime(2024, 10, 27, 2, 30, tzinfo=BERLIN, fold=1))
    call("window from fold 0 to fold 1", hour, POWER_LINEAR, fold0, fold1, 600)
    call("window from fold 1 to fold 0", hour, POWER_LINEAR, fold1, fold0, 600)
    gap = encode(datetime.datetime(2024, 3, 31, 2, 30, tzinfo=BERLIN))
    spring_hour = _table((T_SPRING + 86400 + np.arange(-2, 40) * 300) * US, np.full(42, 1.5))
    call("window to a time in the gap", spring_hour, {**METER_WH, "unit": "kWh"},
         encode(datetime.datetime(2024, 3, 31, 1, 0, tzinfo=BERLIN)), gap, 900)  # fmt: skip

    # Realistic histories across the changes of the clock.
    fall0, fall1 = _pdt(T_FALL + 3600), _pdt(T_FALL + 3600 + 3 * 86400)
    spring0, spring1 = _pdt(T_SPRING + 1800), _pdt(T_SPRING + 1800 + 3 * 86400)
    power = _power(301, T_FALL, 76, 60)
    call("power history, fall back", power, POWER_LINEAR, fall0, fall1,
         quality=_qualities(302, power))  # fmt: skip
    call("power history, fall back, hold, hours", power, {**POWER_HOLD, "max_gap_seconds": 120},
         fall0, fall1, 3600, _qualities(303, power))  # fmt: skip
    power_kw = _power(304, T_SPRING, 76, 97, kilo=True)
    call("power history kW, spring forward", power_kw, POWER_KW, spring0, spring1, 1800,
         _qualities(305, power_kw))  # fmt: skip
    meter = _meter(306, T_FALL, 76, 120)
    call(
        "meter history, fall back", meter, METER, fall0, fall1, quality=_qualities(307, meter, True)
    )
    call("meter history, spring forward window", _meter(308, T_SPRING, 76, 113), METER_WH,
         spring0, spring1, 1800)  # fmt: skip
    grid = _intervals(309, T_FALL, 76, 900)
    call("interval history, fall back", grid, INTERVAL_START, fall0, fall1, 3600,
         _qualities(310, grid))  # fmt: skip
    call("interval history, end reference, 7 minutes", _intervals(311, T_SPRING, 76, 300),
         {**INTERVAL_END, "interval_seconds": 300}, spring0, spring1, 420)  # fmt: skip
    return case


def record() -> list[Case]:
    """Record the cases of ``measurement/energy.py``."""
    return [_valid_reading_case(), _valid_reading_each_case(), _hourly_case(), _overlapping_case(),
            _energy_case()]  # fmt: skip
