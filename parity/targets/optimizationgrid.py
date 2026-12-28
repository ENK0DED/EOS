"""Golden cases of ``akkudoktoreos.optimization.request.grid`` and ``optimization.forecast``.

The functions take date-times: the wrappers take the descriptors of
``parity.targets.datetimeutil`` and run in its context (frozen clock, bundled zone data,
pendulum's local zone of the call, ``ctx``). A grid is given as ``{"sizes": ..., "start":
..., "observation": ...}`` and built with ``build_time_grid``; a recorded grid is the dict of
its fields and properties with the date-times as descriptors.

A raw forecast series is a list of ``[nanoseconds since the epoch, value]`` records (``None``
for a record without value) or ``None`` for a key the store does not know (``KeyError``). The
wrapper builds the ``pd.Series`` the store returns, with its index in Europe/Berlin.
"""

from typing import Any, Optional

import numpy as np
import pandas as pd

from akkudoktoreos.optimization import forecast as fc
from akkudoktoreos.optimization.request import grid as gr
from akkudoktoreos.utils.datetimeutil import to_duration
from parity.case import Case
from parity.targets import datetimeutil as dtu_target
from parity.targets.datetimeutil import _ctx, _dt, _tz, decode, encode

SEED = 20261213
NAN = float("nan")
INF = float("inf")

BERLIN = _tz("Europe/Berlin")
NEW_YORK = _tz("America/New_York")
LORD_HOWE = _tz("Australia/Lord_Howe")
UTC = _tz("UTC")
CTX = _ctx("Europe/Berlin")


def sizes(
    interval: int = 3600, horizon: int = 24, tail: int = 48, prediction: Optional[int] = 48
) -> dict[str, Any]:
    """The configured sizes of a grid."""
    return {
        "interval_seconds": interval,
        "horizon_hours": horizon,
        "tail_horizon_hours": tail,
        "prediction_hours": prediction,
    }


def make_grid(grid: dict[str, Any]) -> gr.TimeGrid:
    """Build the grid of a grid descriptor (in the context of the call)."""
    return gr.build_time_grid(
        **grid["sizes"], start=decode(grid["start"]), observation=decode(grid["observation"])
    )


def grid_summary(grid: gr.TimeGrid) -> dict[str, Any]:
    """The fields and properties of a grid, date-times as descriptors."""
    return {
        "interval_seconds": grid.interval_seconds,
        "start": encode(grid.start),
        "observation": encode(grid.observation),
        "origin": encode(grid.origin),
        "first": grid.first,
        "control_slots": grid.control_slots,
        "requested_tail_slots": grid.requested_tail_slots,
        "prediction_hours": grid.prediction_hours,
        "configured_tail_slots": grid.configured_tail_slots,
        "slot_duration_h": grid.slot_duration_h,
        "slots_per_hour": grid.slots_per_hour,
        "first_slot_fraction": grid.first_slot_fraction,
    }


def build_time_grid(
    ctx: dict[str, Any], sizes: dict[str, Any], start: Any, observation: Any
) -> dict[str, Any]:
    """``build_time_grid(**sizes, start=..., observation=...)`` as its summary."""
    with dtu_target._context(ctx):
        return grid_summary(
            gr.build_time_grid(**sizes, start=decode(start), observation=decode(observation))
        )


def slot_of(
    ctx: dict[str, Any], grid: dict[str, Any], moments: list[Any], round_up: bool
) -> list[int]:
    """``grid.slot_of(moment, round_up=...)`` of each moment."""
    with dtu_target._context(ctx):
        built = make_grid(grid)
        return [built.slot_of(decode(moment), round_up=round_up) for moment in moments]


def slot_start(ctx: dict[str, Any], grid: dict[str, Any], slots: list[int]) -> list[Any]:
    """``grid.slot_start(slot)`` of each slot."""
    with dtu_target._context(ctx):
        built = make_grid(grid)
        return [encode(built.slot_start(slot)) for slot in slots]


class _Store:
    """The prediction container of a call: one raw series, counted updates."""

    def __init__(self, records: Optional[list[list[Any]]]) -> None:
        self.records = records
        self.updates = 0

    async def update_data(self) -> None:
        self.updates += 1

    async def key_to_raw_series(self, key: str, dropna: bool = True) -> pd.Series:
        if self.records is None:
            raise KeyError(key)
        index = pd.to_datetime([ns for ns, _ in self.records], utc=True).tz_convert("Europe/Berlin")
        return pd.Series([value for _, value in self.records], index=index, dtype=object)


def _run(coroutine: Any) -> Any:
    try:
        coroutine.send(None)
    except StopIteration as done:
        return done.value
    raise RuntimeError("the coroutine did not finish at once")


def bounded_forecast_array(
    ctx: dict[str, Any],
    records: Optional[list[list[Any]]],
    start: Any,
    end: Any,
    seconds: int,
) -> np.ndarray:
    """``bounded_forecast_array`` of a store holding ``records``."""
    with dtu_target._context(ctx):
        return _run(
            fc.bounded_forecast_array(
                _Store(records),
                key="pvforecast_ac_power",
                start_datetime=decode(start),
                end_datetime=decode(end),
                interval=to_duration(seconds),
            )
        )


def read_series(
    ctx: dict[str, Any],
    grid: dict[str, Any],
    energy: bool,
    supplied: Optional[list[float]],
    records: Optional[list[list[Any]]],
) -> dict[str, Any]:
    """``read_series`` of a store holding ``records``; the updates of the store counted."""
    with dtu_target._context(ctx):
        store = _Store(records)
        values = _run(
            gr.read_series(
                store,
                make_grid(grid),
                "loadforecast_power_w",
                energy=energy,
                supplied=supplied,
            )
        )
        return {"values": values, "updates": store.updates}


def finite_prefix(values: np.ndarray, start: int, limit: int, nonnegative: bool) -> int:
    """``finite_prefix(values, start, limit, nonnegative=...)``."""
    return gr.finite_prefix(values, start, limit, nonnegative=nonnegative)


def validity_seconds(stamps: list[float], record_stamps: list[float]) -> np.ndarray:
    """``forecast.validity_seconds`` of time stamps [s]."""
    return fc.validity_seconds(np.asarray(stamps, dtype=float), np.asarray(record_stamps, float))


def forecast_coverage(
    ctx: dict[str, Any],
    grid: dict[str, Any],
    pv: np.ndarray,
    load: np.ndarray,
    prices: np.ndarray,
    tariffs: np.ndarray,
) -> Optional[dict[str, Any]]:
    """The class, message and coverage of the error ``slice_forecasts`` raises, None for none."""
    with dtu_target._context(ctx):
        try:
            gr.slice_forecasts(
                make_grid(grid), *(np.array(values) for values in (pv, load, prices, tariffs))
            )
        except fc.ForecastCoverageError as error:
            return {
                "type": type(error).__name__,
                "is_value_error": isinstance(error, ValueError),
                "message": str(error),
                "control": vars(error.coverage.control),
                "tail": vars(error.coverage.tail),
            }
        return None


def slice_forecasts(
    ctx: dict[str, Any],
    grid: dict[str, Any],
    pv: np.ndarray,
    load: np.ndarray,
    prices: np.ndarray,
    tariffs: np.ndarray,
) -> Any:
    """``slice_forecasts`` on the grid of copies of the series; the ``Forecasts`` as recorded.

    The copies keep the series of the result apart from the arguments (``np.asarray`` of a
    float array is the array itself), as for the lists a request gives.
    """
    with dtu_target._context(ctx):
        return gr.slice_forecasts(
            make_grid(grid), *(np.array(values) for values in (pv, load, prices, tariffs))
        )


# ---------------------------------------------------------------- inputs

HOURLY = {
    "sizes": sizes(),
    "start": _dt((2026, 9, 16, 10, 0, 0), BERLIN),
    "observation": _dt((2026, 9, 16, 10, 20, 30, 250000), BERLIN),
}
QUARTER = {
    "sizes": sizes(900, 24, 24, 48),
    "start": _dt((2026, 9, 16, 10, 45, 0), BERLIN),
    "observation": _dt((2026, 9, 16, 10, 52, 0), BERLIN),
}
SPRING = {
    "sizes": sizes(900, 12, 12, 48),
    "start": _dt((2026, 3, 29, 3, 15, 0), BERLIN),
    "observation": _dt((2026, 3, 29, 3, 15, 0), BERLIN),
}
FALL = {
    "sizes": sizes(3600, 24, 0, 30),
    "start": _dt((2026, 10, 25, 5, 0, 0), BERLIN),
    "observation": _dt((2026, 10, 25, 5, 59, 59), BERLIN),
}


def _ns(moment: Any) -> int:
    """Nanoseconds since the epoch of a date-time descriptor."""
    return int(decode(moment).timestamp()) * 1_000_000_000


def _records(
    start: Any, step: int, values: list[Any], skip: tuple[int, ...] = ()
) -> list[list[Any]]:
    first = _ns(start)
    return [
        [first + index * step * 1_000_000_000, value]
        for index, value in enumerate(values)
        if index not in skip
    ]


def record() -> list[Case]:
    """Record the cases of the grid and the forecast reader."""
    rng = np.random.default_rng(SEED)
    dtu_target._check_versions()
    with dtu_target._bundled_zone_data(), dtu_target._frozen_clock():
        return _cases(rng)


def _cases(rng: np.random.Generator) -> list[Case]:
    grids = Case(
        "optimization/grid/build_time_grid",
        build_time_grid,
        "Hourly and 15-minute grids: run time inside slot 0, on its start, before it and "
        "after it; days with a change of the clock (spring, fall) in Berlin, New York and "
        "Lord Howe (30 minutes); a prediction shorter than the horizon (no tail), a tail "
        "longer than the budget; every refusal (interval, prediction, horizon).",
    )
    for name, grid in (
        ("hourly", HOURLY),
        ("quarter", QUARTER),
        ("spring", SPRING),
        ("fall", FALL),
    ):
        grids.call(name, CTX, grid["sizes"], grid["start"], grid["observation"])
    start = HOURLY["start"]
    grids.call("on the start", CTX, sizes(), start, start)
    grids.call("before the start", CTX, sizes(), start, _dt((2026, 9, 16, 9, 59, 0), BERLIN))
    grids.call("after slot 0", CTX, sizes(), start, _dt((2026, 9, 16, 11, 0, 0), BERLIN))
    grids.call(
        "just before slot 1", CTX, sizes(), start, _dt((2026, 9, 16, 10, 59, 59, 999999), BERLIN)
    )
    grids.call("observation in UTC", CTX, sizes(), start, _dt((2026, 9, 16, 8, 30, 0), UTC))
    grids.call(
        "new york fall",
        _ctx("America/New_York"),
        sizes(900, 6, 48, 24),
        _dt((2026, 11, 1, 1, 30, 0), NEW_YORK, fold=1),
        _dt((2026, 11, 1, 1, 31, 0), NEW_YORK, fold=1),
    )
    grids.call(
        "lord howe spring",
        _ctx("Australia/Lord_Howe"),
        sizes(900, 4, 2, 6),
        _dt((2026, 10, 4, 3, 0, 0), LORD_HOWE),
        _dt((2026, 10, 4, 3, 7, 30), LORD_HOWE),
    )
    grids.call(
        "utc",
        _ctx("UTC"),
        sizes(3600, 48, 0, 72),
        _dt((2026, 1, 1, 0, 0, 0), UTC),
        _dt((2026, 1, 1, 0, 0, 0), UTC),
    )
    grids.call("no tail budget", CTX, sizes(3600, 24, 48, 12), start, start)
    grids.call("tail equal to the budget", CTX, sizes(900, 24, 24, 48), start, start)
    grids.call("tail zero", CTX, sizes(3600, 24, 0, 48), start, start)
    for interval in (1800, 0, 60, -900):
        grids.call(f"interval {interval}", CTX, sizes(interval), start, start)
    for prediction in (None, 0, -3):
        grids.call(f"prediction {prediction}", CTX, sizes(prediction=prediction), start, start)
    grids.call("horizon 0", CTX, sizes(horizon=0), start, start)
    grids.call("horizon negative", CTX, sizes(horizon=-2), start, start)

    slot_of_case = Case(
        "optimization/grid/slot_of",
        slot_of,
        "slot_of of moments on, near (a microsecond and 1e-9 s) and between slot boundaries, "
        "before slot 0, in other zones, over a change of the clock, rounded down and up.",
    )
    moments = [
        _dt((2026, 9, 16, 10, 0, 0), BERLIN),
        _dt((2026, 9, 16, 10, 59, 59, 999999), BERLIN),
        _dt((2026, 9, 16, 11, 0, 0, 1), BERLIN),
        _dt((2026, 9, 16, 9, 30, 0), BERLIN),
        _dt((2026, 9, 15, 10, 0, 0), BERLIN),
        _dt((2026, 9, 17, 9, 15, 0), BERLIN),
        _dt((2026, 9, 16, 9, 0, 0), UTC),
        _dt((2026, 9, 16, 3, 30, 0), NEW_YORK),
        _dt((2026, 10, 25, 2, 30, 0), BERLIN, fold=1),
    ]
    for round_up in (False, True):
        slot_of_case.call(f"hourly round_up={round_up}", CTX, HOURLY, moments, round_up)
        slot_of_case.call(f"quarter round_up={round_up}", CTX, QUARTER, moments, round_up)
        slot_of_case.call(
            f"fall round_up={round_up}",
            CTX,
            FALL,
            [
                _dt((2026, 10, 25, 2, 30, 0), BERLIN),
                _dt((2026, 10, 25, 2, 30, 0), BERLIN, fold=1),
                _dt((2026, 10, 25, 6, 0, 0), BERLIN),
                _dt((2026, 10, 26, 0, 0, 0), BERLIN),
            ],
            round_up,
        )

    starts = Case(
        "optimization/grid/slot_start",
        slot_start,
        "slot_start over a day with and without a change of the clock, negative slots.",
    )
    starts.call("hourly", CTX, HOURLY, [0, 1, 13, 14, 47, -1, -11])
    starts.call("spring quarter", CTX, SPRING, [0, 1, 4, 47, 96, -12])
    starts.call("fall", CTX, FALL, [0, 1, 18, 19, 20, 23])

    arrays = Case(
        "optimization/grid/bounded_forecast_array",
        bounded_forecast_array,
        "Stored interval averages on hourly and 15-minute grids: hourly and 15-minute "
        "sources, a source of 30 minutes on an hourly grid, a cadence of 10 minutes, "
        "irregular times, a gap, NaN and None values, "
        "text that is no number, a repeated time, unsorted times, a single record (valid "
        "one hour), the end of the forecast, an empty series and an unknown key, a day with a "
        "change of the clock, bounds that are refused, random values; a source that changes "
        "its time grid from 15 minutes to an hour and back, a single longer distance (a gap), "
        "records without a value between the values, a series without any value.",
    )
    day = _dt((2026, 9, 16, 0, 0, 0), BERLIN)
    noon = _dt((2026, 9, 16, 12, 0, 0), BERLIN)
    six = _dt((2026, 9, 16, 6, 0, 0), BERLIN)
    hourly_values = [float(v) for v in rng.uniform(0.0, 5000.0, 30)]
    arrays.call(
        "hourly source, hourly grid", CTX, _records(day, 3600, hourly_values), day, noon, 3600
    )
    arrays.call(
        "hourly source, quarter grid", CTX, _records(day, 3600, hourly_values), day, noon, 900
    )
    quarter_values = [float(v) for v in rng.uniform(0.0, 5000.0, 60)]
    arrays.call(
        "quarter source, hourly grid", CTX, _records(day, 900, quarter_values), day, noon, 3600
    )
    arrays.call(
        "quarter source, quarter grid", CTX, _records(day, 900, quarter_values), day, six, 900
    )
    arrays.call("half hour source", CTX, _records(day, 1800, quarter_values), day, noon, 3600)
    arrays.call("ten minutes", CTX, _records(day, 600, quarter_values), day, six, 900)
    irregular = _records(day, 900, quarter_values[:40], skip=(5, 6, 7, 21))
    arrays.call("gap", CTX, irregular, day, noon, 3600)
    arrays.call("gap quarter", CTX, irregular, day, six, 900)
    shifted = [[ns + 7 * 60 * 1_000_000_000, v] for ns, v in _records(day, 3600, hourly_values)]
    arrays.call("source times off the grid", CTX, shifted, day, noon, 3600)
    missing: list[Any] = list(hourly_values)
    missing[3] = NAN
    missing[4] = None
    missing[7] = "x"
    missing[8] = "12.5"
    arrays.call("nan, none and text", CTX, _records(day, 3600, missing), day, noon, 3600)
    arrays.call("nan, none and text, quarter", CTX, _records(day, 3600, missing), day, noon, 900)
    repeated = _records(day, 3600, hourly_values[:10])
    repeated.insert(4, [repeated[3][0], 1.0e6])
    arrays.call("repeated time", CTX, repeated, day, noon, 3600)
    arrays.call(
        "unsorted", CTX, list(reversed(_records(day, 3600, hourly_values[:14]))), day, noon, 3600
    )
    arrays.call("single record", CTX, _records(six, 3600, [100.0]), day, noon, 3600)
    arrays.call("single record, quarter", CTX, _records(six, 3600, [100.0]), day, noon, 900)
    arrays.call("ends early", CTX, _records(day, 3600, hourly_values[:5]), day, noon, 3600)
    arrays.call("starts late", CTX, _records(six, 3600, hourly_values), day, noon, 3600)
    arrays.call("empty", CTX, [], day, noon, 3600)
    arrays.call("unknown key", CTX, None, day, noon, 3600)
    fall_day = _dt((2026, 10, 25, 0, 0, 0), BERLIN)
    fall_end = _dt((2026, 10, 26, 0, 0, 0), BERLIN)
    arrays.call(
        "fall day", CTX, _records(fall_day, 3600, hourly_values[:26]), fall_day, fall_end, 3600
    )
    arrays.call(
        "fall day quarter",
        CTX,
        _records(fall_day, 900, quarter_values * 2),
        fall_day,
        fall_end,
        900,
    )
    arrays.call("end before start", CTX, [], noon, day, 3600)
    arrays.call("end equal to start", CTX, [], noon, noon, 3600)
    arrays.call("no whole slots", CTX, [], day, _dt((2026, 9, 16, 12, 30, 0), BERLIN), 3600)
    arrays.call("interval zero", CTX, [], day, noon, 0)
    for index in range(6):
        step = int(rng.choice([300, 600, 900, 1800, 3600]))
        count = int(rng.integers(5, 80))
        values = [float(v) for v in rng.uniform(-100.0, 9000.0, count)]
        skip = tuple(int(v) for v in rng.integers(0, count, int(rng.integers(0, 4))))
        arrays.call(
            f"random {index}",
            CTX,
            _records(day, step, values, skip),
            day,
            noon,
            int(rng.choice([900, 3600])),
        )

    # 15 minutes for three hours, then hourly: the hour counts once four distances confirm it.
    changing = _records(day, 900, quarter_values[:12]) + _records(
        _dt((2026, 9, 16, 3, 0, 0), BERLIN), 3600, hourly_values[:9]
    )
    arrays.call("grid change to hourly", CTX, changing, day, noon, 900)
    arrays.call("grid change to hourly, hourly grid", CTX, changing, day, noon, 3600)
    back = _records(day, 3600, hourly_values[:6]) + _records(six, 900, quarter_values[:24])
    arrays.call("grid change to quarter", CTX, back, day, noon, 900)
    # One hour is missing in a 15-minute source: three distances do not confirm an hour.
    one_gap = _records(day, 900, quarter_values[:48], skip=(9, 10, 11))
    arrays.call("single longer distance", CTX, one_gap, day, noon, 900)
    short_change = _records(day, 900, quarter_values[:8]) + _records(
        _dt((2026, 9, 16, 2, 0, 0), BERLIN), 3600, hourly_values[:3]
    )
    arrays.call("grid change at the end, not confirmed", CTX, short_change, day, noon, 900)
    # Records without a value: of another key or a missing value.
    sparse: list[Any] = list(hourly_values[:12])
    for index in (1, 2, 3, 6):
        sparse[index] = None
    arrays.call("records without value", CTX, _records(day, 3600, sparse), day, noon, 900)
    arrays.call("records without value, hourly", CTX, _records(day, 3600, sparse), day, noon, 3600)
    marked: list[Any] = [None] * 24
    for index in range(0, 24, 4):
        marked[index] = hourly_values[index]
    arrays.call("hourly values in quarter records", CTX, _records(day, 900, marked), day, six, 900)
    arrays.call("no value at all", CTX, _records(day, 3600, [None, NAN, "x"]), day, noon, 3600)
    arrays.call(
        "value after records without value",
        CTX,
        _records(day, 900, [None, None, 5.0, None, 7.0]),
        day,
        six,
        900,
    )
    fraction = [[ns + 250_000_000, v] for ns, v in _records(day, 900, quarter_values[:30])]
    arrays.call("times with a fraction of a second", CTX, fraction, day, six, 900)

    validity = Case(
        "optimization/grid/validity_seconds",
        validity_seconds,
        "validity_seconds of time stamps: a regular grid, one stamp, a change of the time grid "
        "confirmed by four distances and one not confirmed, a gap, a shorter distance, more "
        "than an hour, records without a value after the first value, distances within the "
        "tolerance of a millisecond.",
    )
    regular = [float(v) for v in range(0, 7200, 900)]
    validity.call("regular", regular, regular)
    validity.call("one stamp", [100.0], [100.0])
    validity.call("one stamp, a record after it", [100.0], [100.0, 400.0])
    validity.call("two stamps", [0.0, 600.0], [0.0, 600.0])
    validity.call("two hours apart", [0.0, 7200.0, 14400.0], [0.0, 7200.0, 14400.0])
    to_hours = [0.0, 900.0, 1800.0, 2700.0, 6300.0, 9900.0, 13500.0, 17100.0, 20700.0]
    validity.call("to hours, confirmed", to_hours, to_hours)
    validity.call("to hours, three distances", to_hours[:7], to_hours[:7])
    validity.call("to hours, four distances", to_hours[:8], to_hours[:8])
    gap = [0.0, 900.0, 1800.0, 5400.0, 6300.0, 7200.0, 8100.0, 9000.0]
    validity.call("gap", gap, gap)
    validity.call("to quarters", [0.0, 3600.0, 7200.0, 8100.0, 9000.0], [0.0, 3600.0, 7200.0])
    validity.call(
        "record after the first value", [0.0, 3600.0, 7200.0], [0.0, 900.0, 3600.0, 7200.0]
    )
    validity.call("records before the first value", [1800.0, 3600.0], [0.0, 900.0, 1800.0, 3600.0])
    validity.call("within the tolerance", [0.0, 900.0, 1800.0009, 2700.0], [0.0])
    validity.call("beyond the tolerance", [0.0, 900.0, 1800.002, 2700.0], [0.0])
    validity.call("first distances longer than an hour", [0.0, 5000.0, 10000.0], [0.0])
    for index in range(6):
        steps = rng.choice([300.0, 900.0, 900.0, 3600.0, 5400.0], int(rng.integers(1, 14)))
        stamps = [float(v) for v in np.concatenate(([0.0], np.cumsum(steps)))]
        extra = [float(v) for v in rng.uniform(0.0, stamps[-1], int(rng.integers(0, 4)))]
        validity.call(f"random {index}", stamps, sorted({*stamps, *extra}))

    prefix = Case(
        "optimization/grid/finite_prefix",
        finite_prefix,
        "finite_prefix: NaN and infinities at the start, inside and at the end, limits beyond "
        "the length, a start beyond the limit and beyond the length; with nonnegative also "
        "values below zero (a negative zero counts as zero).",
    )
    prefix_values = np.array([1.0, 2.0, NAN, 4.0, INF, 6.0, -INF, 8.0])
    for start_index, limit in (
        (0, 8),
        (0, 2),
        (3, 8),
        (3, 4),
        (5, 100),
        (7, 8),
        (9, 20),
        (6, 3),
        (0, 0),
        (2, 2),
    ):
        prefix.call(f"start {start_index} limit {limit}", prefix_values, start_index, limit, False)
    prefix.call("all finite", np.arange(5, dtype=float), 1, 10, False)
    prefix.call("empty", np.zeros(0), 0, 5, False)
    signed = np.array([1.0, 0.0, -0.0, 3.0, -1e-300, 5.0, NAN, -2.0])
    for start_index, limit in ((0, 8), (0, 4), (5, 8), (4, 8), (7, 8), (2, 3)):
        for nonnegative in (False, True):
            prefix.call(
                f"signed, start {start_index} limit {limit}, nonnegative {nonnegative}",
                signed,
                start_index,
                limit,
                nonnegative,
            )

    reads = Case(
        "optimization/grid/read_series",
        read_series,
        "read_series: supplied values (not read, no update), read power converted to energy "
        "per slot, read prices, no update of the providers, an unknown key, a quarter grid.",
    )
    load_records = _records(day, 3600, [float(v) for v in rng.uniform(100.0, 900.0, 60)])
    reads.call("supplied", CTX, HOURLY, True, [1.0, 2.5, NAN], load_records)
    reads.call("read energy", CTX, HOURLY, True, None, load_records)
    reads.call("read prices", CTX, HOURLY, False, None, load_records)
    reads.call("read energy quarter", CTX, QUARTER, True, None, load_records)
    reads.call("unknown key", CTX, HOURLY, True, None, None)

    sliced = Case(
        "optimization/grid/slice_forecasts",
        slice_forecasts,
        "slice_forecasts: complete series, a tail cut by one series (and by several: their "
        "order in tail_limited_by), series of different lengths, NaN, infinity and a gap in "
        "the control horizon of each series (the first invalid interval and the count), "
        "negative PV and load (in the tail they end it), empty series, too short series, a "
        "quarter grid over a change of the clock.",
    )
    coverage = Case(
        "optimization/grid/forecast_coverage",
        forecast_coverage,
        "The ForecastCoverageError of slice_forecasts with its coverage of the control horizon "
        "and of the requested tail (valid slots of each series, counted on the series as "
        "given, not cut to the common length); None where slice_forecasts raises nothing.",
    )

    def both(label: str, *arguments: Any) -> None:
        sliced.call(label, *arguments)
        coverage.call(label, *arguments)

    length = 72
    pv = rng.uniform(0.0, 4000.0, length)
    load = rng.uniform(200.0, 1500.0, length)
    prices = rng.uniform(0.0001, 0.0004, length)
    tariffs = rng.uniform(0.0, 0.0001, length)
    both("complete", CTX, HOURLY, pv, load, prices, tariffs)

    def changed(values: np.ndarray, index: int, value: float) -> np.ndarray:
        copy = values.copy()
        copy[index] = value
        return copy

    both("tail cut by load", CTX, HOURLY, pv, changed(load, 50, NAN), prices, tariffs)
    both(
        "tail cut by prices and pv",
        CTX,
        HOURLY,
        changed(pv, 60, NAN),
        load,
        changed(prices, 45, INF),
        tariffs,
    )
    both("short tariffs", CTX, HOURLY, pv, load, prices, tariffs[:40])
    both("tail none", CTX, HOURLY, pv, load, prices, tariffs[:34])
    for name, index in (("pv", 0), ("load", 1), ("prices", 2), ("tariffs", 3)):
        series = [pv, load, prices, tariffs]
        series[index] = changed(changed(series[index], 12, NAN), 20, -INF)
        both(f"invalid {name} in the control horizon", CTX, HOURLY, *series)
    both("nan in slot 0", CTX, HOURLY, changed(pv, 10, NAN), load, prices, tariffs)
    both("nan before slot 0", CTX, HOURLY, changed(pv, 9, NAN), load, prices, tariffs)
    both("negative pv", CTX, HOURLY, changed(pv, 15, -0.5), load, prices, tariffs)
    both("negative load", CTX, HOURLY, pv, changed(load, 33, -1.0), prices, tariffs)
    both("negative zero load", CTX, HOURLY, pv, changed(load, 33, -0.0), prices, tariffs)
    both("negative pv in the tail", CTX, HOURLY, changed(pv, 40, -5.0), load, prices, tariffs)
    both("negative price", CTX, HOURLY, pv, load, changed(prices, 12, -0.0002), tariffs)
    both("empty", CTX, HOURLY, np.zeros(0), load, prices, tariffs)
    both("too short", CTX, HOURLY, pv[:30], load, prices, tariffs)
    quarter_length = 192
    spring = [rng.uniform(0.0, 1000.0, quarter_length) for _ in range(2)] + [
        rng.uniform(0.0001, 0.0004, quarter_length) for _ in range(2)
    ]
    both("spring quarter", CTX, SPRING, *spring)
    both("fall", CTX, FALL, *(values[:30] for values in (pv, load, prices, tariffs)))
    both("negative load in the tail", CTX, HOURLY, pv, changed(load, 44, -1.0), prices, tariffs)
    both(
        "negative pv and price in the tail",
        CTX,
        HOURLY,
        changed(pv, 52, -1e-9),
        load,
        changed(prices, 40, -0.0001),
        tariffs,
    )
    # Valid slots of the longer series behind the end of the shortest one count as coverage.
    both("too short pv, nan in load", CTX, HOURLY, pv[:20], changed(load, 30, NAN), prices, tariffs)
    both("empty prices", CTX, HOURLY, pv, load, np.zeros(0), tariffs[:50])
    both(
        "negative pv and nan tariff in the control horizon",
        CTX,
        HOURLY,
        changed(pv, 15, -0.5),
        load,
        prices,
        changed(changed(tariffs, 22, NAN), 60, NAN),
    )
    both(
        "negative load only, short tail series",
        CTX,
        HOURLY,
        pv[:50],
        changed(changed(load, 11, -3.0), 45, -3.0),
        prices[:36],
        tariffs,
    )
    return [grids, slot_of_case, starts, arrays, validity, prefix, reads, sliced, coverage]
