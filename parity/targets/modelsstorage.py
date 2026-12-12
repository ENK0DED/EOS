"""Golden cases of ``akkudoktoreos.devices.models.storage``.

Two kinds of cases, as for the inverter:

- One case per function with labelled calls that hit every branch, on storages that cover
  each kind of parameter set: constant efficiencies, limits by state of charge, efficiency
  curves, a vehicle, no capacity, and parameters that are not valid (an efficiency of 0, a
  table of the wrong length) to record how the functions fail.
- ``*_each`` cases: the function called once per element of arrays of random inputs, on
  storages whose parameters use all bits of a double. ``discharge_each`` and ``charge_each``
  run their calls one after the other on the same state, like the kernel does within a slot.
"""

import math
from dataclasses import replace
from typing import Any

import numpy as np

from akkudoktoreos.devices.models import storage as sto
from parity.case import Case

SEED = 20261215

SLOTS = 6
ROUGH = 6
SWEEP = 40

_CURVE = ((0.0, 0.82), (0.1, 0.93), (0.4, 0.965), (1.0, 0.94))
# np.interp searches from the interval of the point before: on fractions that are not
# ascending the result is that of this search, not of an interpolation.
_UNSORTED_CURVE = ((0.0, 1.0), (0.75, 1.0), (0.25, 0.5), (1.0, 0.5))
_RAMP = tuple(5000.0 * min(1.0, (100 - percent) / 20.0 + 0.1) for percent in range(101))
_FADE = tuple(4000.0 * min(1.0, percent / 15.0) for percent in range(101))

STORAGES = (
    # 0: constant efficiencies, a window of the state of charge
    sto.StorageParams(
        capacity_wh=10000.0,
        initial_soc_pct=50.0,
        min_soc_pct=10.0,
        max_soc_pct=90.0,
        charging_efficiency=0.93,
        discharging_efficiency=0.91,
        max_charge_power_w=5000.0,
        max_discharge_power_w=4000.0,
    ),
    # 1: limits by state of charge, efficiency curves, cost, peak shaving, steps, a floor
    sto.StorageParams(
        capacity_wh=12345.6,
        initial_soc_pct=63.7,
        min_soc_pct=5.0,
        max_soc_pct=97.5,
        charging_efficiency=0.9,
        discharging_efficiency=0.89,
        max_charge_power_w=5000.0,
        max_discharge_power_w=4000.0,
        lcos_per_kwh=0.0325,
        charge_rates=(0.0, 0.25, 0.5, 0.75, 1.0),
        peak_shaving=True,
        charge_power_step_w=300.0,
        charge_power_limit_w_by_soc=_RAMP,
        discharge_power_limit_w_by_soc=_FADE,
        charging_efficiency_curve=_CURVE,
        discharging_efficiency_curve=tuple((x, y - 0.013) for x, y in _CURVE),
        discharge_floor_pct=(20.0, 22.5, 0.0, 99.0),
        full_charge_hold_slots=2,
    ),
    # 2: a vehicle with a window, peak shaving is ignored for it
    sto.StorageParams(
        capacity_wh=60000.0,
        initial_soc_pct=41.0,
        max_soc_pct=80.0,
        charging_efficiency=0.9,
        max_charge_power_w=11000.0,
        max_discharge_power_w=0.0,
        charge_rates=(0.0, 0.375, 0.5, 0.75, 1.0),
        peak_shaving=True,
        is_vehicle=True,
        available=(False, True, True, False, True, True, True, True),
        discharge_floor_pct=(50.0,) * 8,
    ),
    # 3: no capacity and no power
    sto.StorageParams(capacity_wh=0.0, max_charge_power_w=0.0, max_discharge_power_w=0.0),
    # 4: efficiencies of 0 (not valid: division by zero), levels in no order and twice
    sto.StorageParams(
        capacity_wh=8000.0,
        initial_soc_pct=30.0,
        charging_efficiency=0.0,
        discharging_efficiency=0.0,
        charge_rates=(0.5, 0.0, 1.0, 0.5, 1, 0.25, -0.0),
    ),
    # 5: a vehicle with a charge limit by state of charge and an efficiency curve
    sto.StorageParams(
        capacity_wh=45000.0,
        initial_soc_pct=77.0,
        charging_efficiency=0.92,
        max_charge_power_w=7400.0,
        max_discharge_power_w=0.0,
        charge_rates=(1.0, 0.0),
        charge_power_limit_w_by_soc=tuple(
            7400.0 * (1.0 if p < 80 else (100 - p) / 25.0) for p in range(101)
        ),
        charging_efficiency_curve=((0.2, 0.88), (1.0, 0.93)),
        is_vehicle=True,
        available=(True, True),
    ),
    # 6: tables of one value (numpy repeats it) and curves of one point, one level
    sto.StorageParams(
        capacity_wh=5000.0,
        initial_soc_pct=100.0,
        charge_rates=(1.0,),
        charge_power_limit_w_by_soc=(1500.0,),
        discharge_power_limit_w_by_soc=(9000.0,),
        charging_efficiency_curve=((0.5, 0.95),),
        discharging_efficiency_curve=((0.5, 0.9),),
        available=(),
    ),
    # 7: no levels at all, an efficiency of 0 in a curve, a floor on a battery
    sto.StorageParams(
        capacity_wh=7000.0,
        initial_soc_pct=55.0,
        charge_rates=(),
        discharging_efficiency_curve=((0.0, 0.0), (0.5, 0.9), (1.0, 0.0)),
        charging_efficiency_curve=((0.0, 0.0), (0.5, 0.9), (1.0, 0.0)),
        discharge_floor_pct=(60.0,),
    ),
)


def _rough_curve(rng: np.random.Generator, points: int) -> tuple[tuple[float, float], ...]:
    """Return a curve with large steps and values that use all bits of a double."""
    fractions = np.cumsum(rng.uniform(0.02, 0.3, points))
    efficiencies = rng.uniform(0.5, 1.0, points)
    return tuple((float(x), float(y)) for x, y in zip(fractions, efficiencies, strict=True))


def rough_storages(seed: int = SEED + 1, count: int = ROUGH) -> tuple[sto.StorageParams, ...]:
    """Return the storages of the ``*_each`` cases. They are not real storages."""
    rng = np.random.default_rng(seed)
    storages = []
    for number in range(count):
        charge_w = float(rng.uniform(2000.0, 11000.0))
        discharge_w = float(rng.uniform(2000.0, 9000.0))
        curves = number % 3 != 0
        limits = number % 2 == 1
        vehicle = number % 6 == 4
        storages.append(
            sto.StorageParams(
                capacity_wh=float(rng.uniform(4000.0, 30000.0)),
                initial_soc_pct=float(rng.uniform(5.0, 95.0)),
                min_soc_pct=0.0 if vehicle else float(rng.uniform(0.0, 20.0)),
                max_soc_pct=float(rng.uniform(80.0, 100.0)),
                charging_efficiency=float(rng.uniform(0.8, 1.0)),
                discharging_efficiency=float(rng.uniform(0.8, 1.0)),
                max_charge_power_w=charge_w,
                max_discharge_power_w=discharge_w,
                lcos_per_kwh=float(rng.uniform(0.0, 0.08)),
                charge_rates=tuple(
                    float(v) for v in (0.0, *np.sort(rng.uniform(0.05, 1.0, 3 + number % 4)))
                ),
                charge_power_limit_w_by_soc=(
                    tuple(float(v) for v in rng.uniform(0.2, 1.2, 101) * charge_w)
                    if limits
                    else None
                ),
                discharge_power_limit_w_by_soc=(
                    tuple(float(v) for v in rng.uniform(0.2, 1.2, 101) * discharge_w)
                    if limits
                    else None
                ),
                charging_efficiency_curve=_rough_curve(rng, 3 + number % 4) if curves else None,
                discharging_efficiency_curve=_rough_curve(rng, 6 - number % 4) if curves else None,
                is_vehicle=vehicle,
            )
        )
    return tuple(storages)


def _number(value: float) -> str:
    """Return a short text of a value for a label."""
    return repr(float(value))


def dense_curve(curve: tuple[tuple[float, float], ...]) -> np.ndarray:
    """Call ``storage._dense_curve`` (a private function of the reference)."""
    return sto._dense_curve(curve)


def table_entry_storage(tables: np.ndarray, power: int, table: int, index: int) -> float:
    """Call ``storage.table_entry`` for the storage ``2**power``.

    A golden value holds ints of 64 bits with a sign, so the storage is given by its power.
    Before, the function is called with storage 0 on tables of three dimensions: that
    compiles it for signed ints, as every use by the reference does. (A first call of a
    fresh process with a storage of 2**63 compiles it for unsigned ints instead, and returns
    a value.)
    """
    sto.table_entry(np.ones((1, 1, 1)), 0, 0, 0)
    return float(sto.table_entry(tables, 2**power, table, index))


def pack_storages_slots(
    storages: tuple[sto.StorageParams, ...], slot_duration_h: float, power: int, less: int
) -> tuple[np.ndarray, ...]:
    """Call ``storage.pack_storages`` for ``2**power - less`` slots."""
    return sto.pack_storages(storages, slot_duration_h, 2**power - less)


def pack_discharge_floors_slots(
    storages: tuple[sto.StorageParams, ...], power: int, less: int
) -> np.ndarray:
    """Call ``storage.pack_discharge_floors`` for ``2**power - less`` slots."""
    return sto.pack_discharge_floors(storages, 2**power - less)


def table_entry_each(tables: np.ndarray, storage: int, table: int, index: np.ndarray) -> np.ndarray:
    """Call ``storage.table_entry`` for each element of ``index``."""
    return np.array([sto.table_entry(tables, storage, table, int(value)) for value in index])


def discharge_slot_cap_wh_each(
    fields: np.ndarray,
    tables: np.ndarray,
    soc_wh: np.ndarray,
    storage: int,
    slot_duration_h: float,
    scale: float,
) -> np.ndarray:
    """Call ``storage.discharge_slot_cap_wh`` for each element of ``soc_wh``."""
    return np.array(
        [
            sto.discharge_slot_cap_wh(fields, tables, float(value), storage, slot_duration_h, scale)
            for value in soc_wh
        ]
    )


def discharging_efficiency_at_each(
    fields: np.ndarray, tables: np.ndarray, storage: int, slot_raw_wh: np.ndarray, scale: float
) -> np.ndarray:
    """Call ``storage.discharging_efficiency_at`` for each element of ``slot_raw_wh``."""
    return np.array(
        [
            sto.discharging_efficiency_at(fields, tables, storage, float(value), scale)
            for value in slot_raw_wh
        ]
    )


def remaining_discharge_energy_dc_wh_each(
    fields: np.ndarray,
    tables: np.ndarray,
    soc_wh: np.ndarray,
    discharged_raw_wh: np.ndarray,
    storage: int,
    slot_duration_h: float,
    scale: float,
    floor_wh: np.ndarray,
) -> np.ndarray:
    """Call ``storage.remaining_discharge_energy_dc_wh`` for each triple of the arrays."""
    return np.array(
        [
            sto.remaining_discharge_energy_dc_wh(
                fields,
                tables,
                float(soc),
                float(raw),
                storage,
                slot_duration_h,
                scale,
                float(floor),
            )
            for soc, raw, floor in zip(soc_wh, discharged_raw_wh, floor_wh, strict=True)
        ]
    )


def discharge_each(
    fields: np.ndarray,
    tables: np.ndarray,
    soc_wh: float,
    storage: int,
    request_dc_wh: np.ndarray,
    slot_duration_h: float,
    scale: float,
    limit_factor: np.ndarray,
    floor_wh: np.ndarray,
) -> np.ndarray:
    """Call ``storage.discharge`` once per request, one after the other on the same slot state.

    Returns:
        One row per call: delivered energy, losses, state of charge, raw and delivered
        energy of the slot after the call.
    """
    soc = np.zeros(fields.shape[0])
    soc[storage] = soc_wh
    discharged_raw = np.zeros(fields.shape[0])
    discharged_dc = np.zeros(fields.shape[0])
    rows = []
    for request, factor, floor in zip(request_dc_wh, limit_factor, floor_wh, strict=True):
        delivered, losses = sto.discharge(
            fields,
            tables,
            soc,
            discharged_raw,
            discharged_dc,
            storage,
            float(request),
            slot_duration_h,
            scale,
            float(factor),
            float(floor),
        )
        rows.append(
            (delivered, losses, soc[storage], discharged_raw[storage], discharged_dc[storage])
        )
    return np.array(rows)


def charge_each(
    fields: np.ndarray,
    tables: np.ndarray,
    rates: np.ndarray,
    soc_wh: float,
    charge_cap_raw_wh: float,
    storage: int,
    request_wh: np.ndarray,
    factor: np.ndarray,
    by_factor: np.ndarray,
    slot_duration_h: float,
    scale: float,
) -> np.ndarray:
    """Call ``storage.charge`` once per request, one after the other on the same slot state.

    Returns:
        One row per call: stored energy, losses, state of charge, raw and stored energy of
        the slot after the call.
    """
    count = fields.shape[0]
    soc = np.zeros(count)
    soc[storage] = soc_wh
    charged_raw = np.zeros(count)
    charged_stored = np.zeros(count)
    cap = np.full(count, charge_cap_raw_wh)
    rows = []
    for request, level, levelled in zip(request_wh, factor, by_factor, strict=True):
        stored, losses = sto.charge(
            fields,
            tables,
            rates,
            soc,
            charged_raw,
            charged_stored,
            cap,
            storage,
            float(request),
            float(level),
            bool(levelled),
            slot_duration_h,
            scale,
        )
        rows.append((stored, losses, soc[storage], charged_raw[storage], charged_stored[storage]))
    return np.array(rows)


def _pack_case() -> Case:
    case = Case(
        "models/storage/pack_storages",
        sto.pack_storages,
        "No storage, each storage alone and all together, slot durations of an hour, a quarter "
        "and 0, horizons of 0 slots and more, rough storages, and what fails: a limit table of "
        "two values, a curve without points, also behind a storage with several rates of "
        "which one is NaN (the order of its rates does not follow from the values, the error "
        "of the later storage does).",
    )
    case.call("no storage", (), 1.0, SLOTS)
    for index, storage in enumerate(STORAGES):
        case.call(f"storage {index}", (storage,), 1.0, SLOTS)
    case.call("all storages, 1 h", STORAGES, 1.0, SLOTS)
    # The tables of 101 values make a storage large in the file: once more is enough.
    light = tuple(s for s in STORAGES if s.charge_power_limit_w_by_soc is None)
    case.call("storage 1, 0.25 h", (STORAGES[1],), 0.25, SLOTS)
    case.call("storages without tables, 0.25 h", light, 0.25, SLOTS)
    case.call("storages without tables, 0 h", light, 0.0, SLOTS)
    case.call("storages without tables, no slots", light, 0.25, 0)
    case.call("storages without tables, 12 slots", light, 0.25, 12)
    case.call("rough storages", rough_storages()[:3], 0.3141592653589793, 3)
    case.call(
        "a charge limit table of two values",
        (sto.StorageParams(capacity_wh=1000.0, charge_power_limit_w_by_soc=(1.0, 2.0)),),
        1.0,
        SLOTS,
    )
    case.call(
        "a discharge limit table without values",
        (sto.StorageParams(capacity_wh=1000.0, discharge_power_limit_w_by_soc=()),),
        1.0,
        SLOTS,
    )
    case.call(
        "a charging curve without points",
        (sto.StorageParams(capacity_wh=1000.0, charging_efficiency_curve=()),),
        1.0,
        SLOTS,
    )
    case.call(
        "a discharging curve without points",
        (STORAGES[0], sto.StorageParams(capacity_wh=1000.0, discharging_efficiency_curve=())),
        1.0,
        SLOTS,
    )
    # min(limit * hours, rated) of a NaN limit is NaN: Python's min returns its first
    # argument when the comparison with the second is false.
    case.call(
        "a charge limit of NaN",
        (sto.StorageParams(capacity_wh=1000.0, charge_power_limit_w_by_soc=(math.nan,)),),
        1.0,
        SLOTS,
    )
    case.call(
        "a discharge limit table with a NaN",
        (
            sto.StorageParams(
                capacity_wh=1000.0,
                discharge_power_limit_w_by_soc=(*([2000.0] * 50), math.nan, *([9000.0] * 50)),
            ),
        ),
        1.0,
        SLOTS,
    )
    # A single NaN is the one member of its set: no order to depend on.
    case.call(
        "one charge rate, NaN",
        (STORAGES[0], sto.StorageParams(capacity_wh=1000.0, charge_rates=(math.nan,))),
        1.0,
        SLOTS,
    )
    # Several rates of which one is NaN: their order in the result does not follow from the
    # values. An error of a storage behind them does.
    case.call(
        "several rates with a NaN, then a curve without points",
        (
            sto.StorageParams(capacity_wh=1000.0, charge_rates=(math.nan, 1.0)),
            sto.StorageParams(capacity_wh=1000.0, discharging_efficiency_curve=()),
        ),
        1.0,
        SLOTS,
    )
    case.call(
        "several rates with a NaN, then a limit table of two values",
        (
            sto.StorageParams(capacity_wh=1000.0, charge_rates=(0.5, math.nan, 1.0)),
            STORAGES[0],
            sto.StorageParams(capacity_wh=1000.0, charge_power_limit_w_by_soc=(1.0, 2.0)),
        ),
        1.0,
        SLOTS,
    )
    case.call(
        "curves whose fractions are not ascending or NaN",
        (
            sto.StorageParams(
                capacity_wh=1000.0,
                charging_efficiency_curve=_UNSORTED_CURVE,
                discharging_efficiency_curve=((math.nan, 1.0), (1.0, 1.0)),
            ),
        ),
        1.0,
        SLOTS,
    )
    return case


# Steps whose first and last multiple are large Python ints: np.arange chooses the type of
# its array by them (int64, float64 from 2^63 on, Python ints from 2^64 on or below -2^63),
# and its length by the float of their difference. With 1 W of charge power a level is
# its power, and a step of 2^-n W puts a level of 1 at the multiple 2^n.
_HUGE = 1e30
_ULP = 2.0**-52
_WIDE_LEVELS: tuple[tuple[str, dict[str, Any]], ...] = (
    (
        "one multiple, 2^63: an array of floats",
        {"max_charge_power_w": 1.0, "charge_rates": (1.0,), "charge_power_step_w": 2.0**-63},
    ),
    (
        "one multiple, 2^64: an array of Python ints",
        {"max_charge_power_w": 1.0, "charge_rates": (1.0,), "charge_power_step_w": 2.0**-64},
    ),
    (
        "one multiple, 2^200",
        {"max_charge_power_w": 1.0, "charge_rates": (1.0,), "charge_power_step_w": 2.0**-200},
    ),
    (
        # The multiple times the step over the power is not the level again, and at 1e30
        # the next float is far away: the multiple is in the result.
        "one multiple, 9 * 2^200, that is not its level",
        {
            "max_charge_power_w": 3.0,
            "charge_rates": (_HUGE,),
            "charge_power_step_w": _HUGE * 2.0**-200 / 3,
        },
    ),
    (
        "one multiple, -2^64, of a negative step",
        {"max_charge_power_w": 1.0, "charge_rates": (1.0,), "charge_power_step_w": -(2.0**-64)},
    ),
    (
        "one multiple, -5, of a negative step",
        {"charge_rates": (0.4,), "charge_power_step_w": -400.0},
    ),
    (
        "multiples 2^200 ... 2^201: too many",
        {"max_charge_power_w": 1.0, "charge_rates": (0.5, 1.0), "charge_power_step_w": 2.0**-201},
    ),
    (
        "multiples 2^64 ... 2^65: too many",
        {"max_charge_power_w": 1.0, "charge_rates": (0.5, 1.0), "charge_power_step_w": 2.0**-65},
    ),
    (
        "multiples -2^63 ... -2^64: a length of -2^63 + 1 is no element",
        {
            "max_charge_power_w": 1.0,
            "charge_rates": (0.5, 1.0),
            "charge_power_step_w": -(2.0**-64),
        },
    ),
    (
        "a step of -5.4e-20 W: a length below -2^63",
        {"max_charge_power_w": 1.0, "charge_rates": (0.5, 1.0), "charge_power_step_w": -5.4e-20},
    ),
    (
        "multiples 1 ... 2^63: the length 2^63 becomes no element",
        {
            "max_charge_power_w": 1.0,
            "charge_rates": (2.0**-64, 1.0),
            "charge_power_step_w": 2.0**-63,
        },
    ),
    (
        "multiples 2^60 ... 2^61: more bytes than an array can have",
        {"max_charge_power_w": 1.0, "charge_rates": (0.5, 1.0), "charge_power_step_w": 2.0**-61},
    ),
    (
        "an infinite step: the multiple 0 times inf is NaN",
        {"max_charge_power_w": 1.0, "charge_rates": (1.0,), "charge_power_step_w": math.inf},
    ),
    (
        "a step of -inf on five levels",
        {"charge_power_step_w": -math.inf},
    ),
    (
        # The multiple 2e-9 is exactly 1e-9 from the level 1e-9: within the tolerance.
        "a multiple exactly 1e-9 from a level",
        {
            "max_charge_power_w": 1.0,
            "charge_rates": (1e-9, 4e-9),
            "charge_power_step_w": 2e-9,
        },
    ),
    (
        # The multiple 2e-9 is the first level, and 2e-9 from the second: the running
        # minimum of the distances counts, not the last one.
        "a multiple on the first of two levels",
        {
            "max_charge_power_w": 1.0,
            "charge_rates": (2e-9, 4e-9),
            "charge_power_step_w": 2e-9,
        },
    ),
    # Two positive rates beside a NaN: either can be the first of the sorted set. For
    # these steps np.arange refuses both orders in the same way.
    (
        "rates NaN, 0.5 and 1, a step of 2^-65 W: too many multiples in either order",
        {
            "max_charge_power_w": 1.0,
            "charge_rates": (math.nan, 0.5, 1.0),
            "charge_power_step_w": 2.0**-65,
        },
    ),
    (
        "rates NaN, 0.5 and 1, a step of 2^-66 W: too many multiples in either order",
        {
            "max_charge_power_w": 1.0,
            "charge_rates": (math.nan, 0.5, 1.0),
            "charge_power_step_w": 2.0**-66,
        },
    ),
    (
        "rates NaN, 0.5 and 1, a step of -2^-66 W: too many multiples in either order",
        {
            "max_charge_power_w": 1.0,
            "charge_rates": (math.nan, 0.5, 1.0),
            "charge_power_step_w": -(2.0**-66),
        },
    ),
    (
        "rates 1, NaN and 0.5, a step of 2^-65 W: too many multiples in either order",
        {
            "max_charge_power_w": 1.0,
            "charge_rates": (1.0, math.nan, 0.5),
            "charge_power_step_w": 2.0**-65,
        },
    ),
    ("one charge rate, NaN", {"charge_rates": (math.nan,), "charge_power_step_w": 100.0}),
    ("one charge rate, NaN, no step", {"charge_rates": (math.nan,)}),
    ("a charge power of NaN", {"max_charge_power_w": math.nan, "charge_power_step_w": 100.0}),
    ("a charge power of inf", {"max_charge_power_w": math.inf, "charge_power_step_w": 100.0}),
    (
        "an infinite level",
        {"charge_rates": (0.5, math.inf), "charge_power_step_w": 100.0},
    ),
    (
        # 2^24 + 1 multiples, each within 1e-9 of a level: the result is the two levels.
        "16777217 multiples, all of them levels",
        {
            "max_charge_power_w": 1.0,
            "charge_rates": (2.0**-54, (2.0**24 + 1) * 2.0**-54),
            "charge_power_step_w": 2.0**-54,
        },
    ),
    (
        # Levels of 1e30: their multiples are far apart, so every one that is not a level
        # is in the result. 2^53 ... 2^53 + 6 as int64, rounded to floats by the product.
        "multiples 2^53 ... 2^53 + 6 of levels of 1e30",
        {
            "max_charge_power_w": 1.0,
            "charge_rates": (_HUGE, _HUGE * (1 + 3 * _ULP)),
            "charge_power_step_w": _HUGE * 2.0**-53,
        },
    ),
    (
        # int64 start and a stop of 2^63 + 1: an array of floats, all equal to the first.
        "multiples 2^63 - 1024 ... 2^63 of levels of 1e30",
        {
            "max_charge_power_w": 1.0,
            "charge_rates": (_HUGE * (1 - _ULP / 2), _HUGE),
            "charge_power_step_w": _HUGE * 2.0**-63,
        },
    ),
    (
        # An array of floats: start + i * (next - start), and next is start.
        "multiples 2^63 ... 2^63 + 4096 of levels of 1e30",
        {
            "max_charge_power_w": 1.0,
            "charge_rates": (_HUGE, _HUGE * (1 + 2 * _ULP)),
            "charge_power_step_w": _HUGE * 2.0**-63,
        },
    ),
    (
        # Python ints, each rounded to a float (ties to even) by the product: 4095 times
        # the float between the levels.
        "multiples 2^64 ... 2^64 + 8192 of levels of 1e30",
        {
            "max_charge_power_w": 1.0,
            "charge_rates": (_HUGE, _HUGE * (1 + 2 * _ULP)),
            "charge_power_step_w": _HUGE * 2.0**-64,
        },
    ),
    (
        "multiples -2^63 - 2048 ... -2^63 of a negative step: no element",
        {
            "max_charge_power_w": 1.0,
            "charge_rates": (_HUGE, _HUGE * (1 + _ULP)),
            "charge_power_step_w": -_HUGE * 2.0**-63,
        },
    ),
    # Several rates of which one is NaN: the order of the sorted set does not follow from
    # the values, but these errors do not depend on it. With one positive rate it is the
    # first and the last one; a step of 0 or NaN fails for every rate; and of two positive
    # rates both are divided, whichever comes first.
    (
        "a NaN and one positive rate, step 0",
        {"charge_rates": (math.nan, 1.0), "charge_power_step_w": 0.0},
    ),
    (
        "a NaN and one positive rate, step NaN",
        {"charge_rates": (math.nan, 1.0), "charge_power_step_w": math.nan},
    ),
    (
        "a NaN and one positive rate, a tiny step",
        {"charge_rates": (math.nan, 1.0), "charge_power_step_w": 1e-320},
    ),
    (
        "a NaN and two positive rates, step 0",
        {"charge_rates": (0.5, math.nan, 1.0), "charge_power_step_w": 0.0},
    ),
    (
        "a NaN and three positive rates, step NaN",
        {"charge_rates": (0.5, 0.25, math.nan, 1.0), "charge_power_step_w": math.nan},
    ),
    (
        "a NaN and two positive rates, a tiny step",
        {"charge_rates": (math.nan, 0.5, 1.0), "charge_power_step_w": 1e-320},
    ),
    (
        # 0.5 * 5000 / inf is 0, inf * 5000 / inf is NaN: one of the two fails, and it is
        # the first or the last rate.
        "a NaN, a finite and an infinite rate, an infinite step",
        {"charge_rates": (math.nan, 0.5, math.inf), "charge_power_step_w": math.inf},
    ),
)


def _levels_case(rng: np.random.Generator) -> Case:
    case = Case(
        "models/storage/levels_with_steps",
        sto.levels_with_steps,
        "No step, steps between the levels, on the levels (within 1e-9 and just outside), "
        "above the highest level, negative, 0 (division by zero), NaN and tiny (the count is "
        "infinite), no positive level, no charge power, levels in no order, and random steps "
        f"of numpy default_rng({SEED}). Then steps whose multiples are ints beyond 2^53, 2^63 "
        "and 2^64, where numpy changes the type of the array of multiples, lengths that "
        "np.arange refuses or takes for none, an infinite step, a single rate that is NaN, "
        "16777217 multiples that are all levels, and several rates of which one is NaN with "
        "a step that fails whatever the order of the rates is.",
    )
    base = STORAGES[0]

    def storage(**changes: Any) -> sto.StorageParams:
        values = {"capacity_wh": 10000.0, "max_charge_power_w": 5000.0, **changes}
        return sto.StorageParams(**values)

    case.call("no step", base)
    case.call(
        "steps of 300 W on five levels",
        storage(charge_rates=(0.0, 0.25, 0.5, 0.75, 1.0), charge_power_step_w=300.0),
    )
    for step in (500.0, 250.0, 1000.0, 5000.0, 7000.0, 499.9999999999, 500.000001, -100.0, 37.3):
        case.call(f"step {_number(step)} W", storage(charge_power_step_w=step))
    for step in (0.0, -0.0, math.nan, 1e-320, -1e-320):
        case.call(f"step {_number(step)} W fails", storage(charge_power_step_w=step))
    case.call("no charge power", storage(max_charge_power_w=0.0, charge_power_step_w=100.0))
    case.call("negative charge power", storage(max_charge_power_w=-5.0, charge_power_step_w=1.0))
    case.call("no positive level", storage(charge_rates=(0.0, -0.5), charge_power_step_w=100.0))
    case.call("no level", storage(charge_rates=(), charge_power_step_w=100.0))
    case.call(
        "levels in no order and twice",
        storage(charge_rates=(0.5, 0.0, 1.0, 0.5, 1, 0.25, -0.0), charge_power_step_w=600.0),
    )
    case.call(
        "negative zero first",
        storage(charge_rates=(-0.0, 0.0, 0.3, 0.3000000001), charge_power_step_w=None),
    )
    case.call("one level", storage(charge_rates=(0.4,), charge_power_step_w=37.5))
    for number, rough in enumerate(rough_storages()):
        step = float(rng.uniform(40.0, 900.0))
        case.call(
            f"rough storage {number}, step {_number(step)} W",
            storage(
                max_charge_power_w=rough.max_charge_power_w,
                charge_rates=rough.charge_rates,
                charge_power_step_w=step,
            ),
        )
    for label, changes in _WIDE_LEVELS:
        case.call(label, storage(**changes))
    return case


def _dense_case(rng: np.random.Generator) -> Case:
    case = Case(
        "models/storage/dense_curve",
        dense_curve,
        "storage._dense_curve: curves of one and more points, inside and outside of 0 ... 1, a "
        "repeated fraction, no point (fails), and rough curves of numpy "
        f"default_rng({SEED}). Then fractions that are not ascending, NaN or infinite: "
        "np.interp searches each point from the interval of the point before.",
    )
    case.call("typical", _CURVE)
    case.call("one point", ((0.5, 0.9),))
    case.call("two points inside", ((0.2, 0.88), (0.8, 0.93)))
    case.call("points outside", ((-0.5, 0.7), (0.3, 0.9), (1.7, 0.8)))
    case.call("a repeated fraction", ((0.0, 0.8), (0.5, 0.9), (0.5, 0.95), (1.0, 0.96)))
    case.call("points on the grid", ((0.0, 0.5), (0.25, 1.0), (0.5, 0.75), (1.0, 0.875)))
    case.call("no point", ())
    for number in range(8):
        case.call(f"rough curve {number}", _rough_curve(rng, 2 + number))
    case.call("fractions that are not ascending", _UNSORTED_CURVE)
    case.call("descending fractions", ((1.0, 0.5), (0.5, 0.75), (0.0, 1.0)))
    case.call("a first fraction of NaN", ((math.nan, 1.0), (1.0, 1.0)))
    case.call("a fraction of NaN in the middle", ((0.0, 1.0), (math.nan, 0.5), (1.0, 0.5)))
    case.call("an efficiency of NaN", ((0.0, 1.0), (0.5, math.nan), (1.0, 0.5)))
    case.call("infinite fractions", ((-math.inf, 0.6), (0.5, 0.9), (math.inf, 0.7)))
    case.call(
        "six points, not ascending",
        ((0.0, 0.9), (0.6, 0.5), (0.2, 0.7), (0.9, 0.95), (0.4, 0.3), (1.0, 0.8)),
    )
    # On these two curves one percent point has another value when np.interp is called
    # for it alone: its search starts at the interval of the point before.
    case.call(
        "seven points, the search of a point depends on the point before",
        (
            (0.22, 0.63),
            (0.23, 0.87),
            (0.45, 0.54),
            (0.85, 0.53),
            (0.95, 0.68),
            (0.8, 0.97),
            (0.85, 0.55),
        ),
    )
    case.call(
        "eight points, the search of a point depends on the point before",
        (
            (0.3, 0.68),
            (0.1, 0.8),
            (0.3, 0.53),
            (0.6, 0.84),
            (0.2, 0.82),
            (0.8, 0.68),
            (0.1, 0.69),
            (0.8, 0.62),
        ),
    )
    return case


def _floors_case() -> Case:
    case = Case(
        "models/storage/pack_discharge_floors",
        sto.pack_discharge_floors,
        "Storages without floor, with a floor shorter and longer than the horizon, a vehicle "
        "with a floor (ignored), no storage, no slots, rough values.",
    )
    rough = tuple(
        sto.StorageParams(
            capacity_wh=storage.capacity_wh,
            discharge_floor_pct=tuple(storage.capacity_wh / (317.0 + slot) for slot in range(9)),
        )
        for storage in rough_storages()[:3]
    )
    # Without the tables of 101 values, which the function does not read.
    storages = tuple(
        replace(s, charge_power_limit_w_by_soc=None, discharge_power_limit_w_by_soc=None)
        for s in STORAGES
    )
    case.call("no storage", (), SLOTS)
    case.call("all storages", storages, SLOTS)
    case.call("all storages, 2 slots", storages, 2)
    case.call("all storages, no slots", storages, 0)
    case.call("rough floors", rough, 7)
    case.call("rough floors, longer horizon", rough, 12)
    return case


# Numbers of slots at the limits of numpy, as ``(power, less)`` of ``2**power - less``. An
# array of more memory than the machine has (a storage and 2**57 slots: MemoryError) is not
# recorded: where it starts depends on the machine.
_NO_ARRAY = (
    ("2**63 slots: no dimension of numpy", 63, 0),
    ("2**63 - 1 slots: more bytes than 63 bits count", 63, 1),
    ("2**60 slots: more bytes than 63 bits count", 60, 0),
)


def _slots_cases() -> list[Case]:
    packed = Case(
        "models/storage/pack_storages_slots",
        pack_storages_slots,
        "Numbers of slots numpy has no array for, with a storage and without one: 2**63 is "
        "no dimension, and from 2**60 on the floats of a row have more bytes than 63 bits "
        "count, also in an array without rows. Without a storage 2**60 - 1 and 2**57 slots "
        "give arrays without elements.",
    )
    floors = Case(
        "models/storage/pack_discharge_floors_slots",
        pack_discharge_floors_slots,
        "Numbers of slots numpy has no array for, with a storage and without one, as in the "
        "case pack_storages_slots.",
    )
    one = (sto.StorageParams(capacity_wh=1.0),)
    for label, power, less in _NO_ARRAY:
        packed.call(f"a storage, {label}", one, 1.0, power, less)
        packed.call(f"no storage, {label}", (), 1.0, power, less)
        floors.call(f"a storage, {label}", one, power, less)
        floors.call(f"no storage, {label}", (), power, less)
    for label, power, less in (("2**60 - 1 slots", 60, 1), ("2**57 slots", 57, 0)):
        packed.call(f"no storage, {label}: arrays without elements", (), 1.0, power, less)
        floors.call(f"no storage, {label}: an array without elements", (), power, less)
    return [packed, floors]


def _table_entry_storage_case() -> Case:
    case = Case(
        "models/storage/table_entry_storage",
        table_entry_storage,
        "A storage of 2**63 after the function was compiled for signed ints: the int does "
        "not fit, OverflowError. With tables of two dimensions numba compiles the function "
        "again and fails at that, before it converts the int: TypingError.",
    )
    case.call("tables of three dimensions", np.ones((1, 1, 1)), 63, 0, 0)
    case.call("tables of two dimensions", np.ones((1, 1)), 63, 0, 0)
    return case


def _table_entry_case(tables: np.ndarray) -> Case:
    case = Case(
        "models/storage/table_entry_each",
        table_entry_each,
        "Indices below, in and above the table, down to the smallest and up to the largest "
        "64 bit int, for each table of storage 1.",
    )
    index = np.array(
        [-(2**63), -1000, -101, -1, 0, 1, 2, 50, 99, 100, 101, 102, 5000, 2**63 - 1],
        dtype=np.int64,
    )
    for table in range(sto.N_TABLES):
        case.call(f"storage 1, table {table}", tables, 1, table, index)
    return case


def _cap_case(rng: np.random.Generator, fields: np.ndarray, tables: np.ndarray) -> Case:
    case = Case(
        "models/storage/discharge_slot_cap_wh",
        sto.discharge_slot_cap_wh,
        "Without and with a limit by state of charge: states of charge at the steps of the "
        "table, between them, outside, NaN and infinite; slot durations and scales.",
    )
    for storage in (0, 1, 3, 6):
        capacity = STORAGES[storage].capacity_wh
        values = [0.0, 0.5 * capacity or 250.0]
        if storage == 1:
            values += [
                -100.0,
                capacity,
                2.0 * capacity,
                0.004 * capacity,
                0.005 * capacity,
                0.0051 * capacity,
                0.145 * capacity,
                0.995 * capacity,
                math.nan,
                math.inf,
                -math.inf,
                float(rng.uniform(0.0, capacity)),
            ]
        for hours, scale in ((1.0, 1.0), (0.25, 0.37), (0.25, 0.0)):
            for soc_wh in values:
                case.call(
                    f"storage {storage}, {_number(soc_wh)} Wh, {hours} h, scale {scale}",
                    fields,
                    tables,
                    soc_wh,
                    storage,
                    hours,
                    scale,
                )
    return case


def _efficiency_case(fields: np.ndarray, tables: np.ndarray) -> Case:
    case = Case(
        "models/storage/discharging_efficiency_at",
        sto.discharging_efficiency_at,
        "Without curve, and with a curve for slot energies from below 0 to above the rated "
        "energy, NaN, infinite, and scales including 0 (division by zero).",
    )
    for storage in (0, 1, 3, 7):
        rated = STORAGES[storage].max_discharge_power_w
        values = [0.0, 0.3 * rated or 100.0]
        if storage in (1, 7):
            values += [-50.0, 0.004 * rated, 0.005 * rated, 0.5 * rated, rated, 3.0 * rated]
            values += [math.nan, math.inf, -math.inf]
        for scale in (1.0, 0.37, 0.0, -0.0):
            for slot_raw_wh in values:
                case.call(
                    f"storage {storage}, {_number(slot_raw_wh)} Wh, scale {_number(scale)}",
                    fields,
                    tables,
                    storage,
                    slot_raw_wh,
                    scale,
                )
    return case


def _rated_case(fields: np.ndarray, tables: np.ndarray) -> Case:
    case = Case(
        "models/storage/rated_discharge_energy_dc_wh",
        sto.rated_discharge_energy_dc_wh,
        "Every storage (1 h slots) and the rough storages with scales from 0 (division by "
        "zero with a curve) to 1.",
    )
    for storage in range(len(STORAGES)):
        for scale in (1.0, 0.37, 0.0):
            case.call(f"storage {storage}, scale {scale}", fields, tables, storage, scale)
    rough = rough_storages()
    rough_fields, rough_tables, _, _ = sto.pack_storages(rough, 0.25, 1)
    for storage in range(len(rough)):
        for scale in (1.0, 0.6180339887498949):
            case.call(
                f"rough storage {storage}, scale {scale}",
                rough_fields,
                rough_tables,
                storage,
                scale,
            )
    return case


def _remaining_case(fields: np.ndarray, tables: np.ndarray) -> Case:
    case = Case(
        "models/storage/remaining_discharge_energy_dc_wh",
        sto.remaining_discharge_energy_dc_wh,
        "The power or the state of charge limits what is left; a floor below and above the "
        "minimum state of charge and above the state of charge; nothing left; the default "
        "floor; a scale of 0; a discharge power of NaN.",
    )
    for storage in (0, 1, 3, 7):
        params = STORAGES[storage]
        # Storage 3 has neither capacity nor power: the values are then just numbers.
        capacity = params.capacity_wh or 1000.0
        rated = params.max_discharge_power_w or 1000.0
        grid = [
            (0.5 * capacity, 0.0, 0.0),
            (0.5 * capacity, 0.4 * rated, 0.0),
            (0.5 * capacity, 2.0 * rated, 0.0),
            (0.12 * capacity, 0.0, 0.0),
            (0.02 * capacity, 0.0, 0.0),
            (0.5 * capacity, 0.0, 0.3 * capacity),
            (0.5 * capacity, 0.0, 0.49 * capacity),
            (0.5 * capacity, 0.0, 0.7 * capacity),
            (0.5 * capacity, 0.0, -5.0),
            (0.5 * capacity, 0.0, math.nan),
            (math.nan, 0.0, 0.0),
        ]
        for soc_wh, raw_wh, floor_wh in grid:
            for scale in (1.0, 0.37) if storage == 1 else (1.0,):
                case.call(
                    f"storage {storage}, {_number(soc_wh)} Wh, used {_number(raw_wh)}, "
                    f"floor {_number(floor_wh)}, scale {scale}",
                    fields,
                    tables,
                    soc_wh,
                    raw_wh,
                    storage,
                    1.0,
                    scale,
                    floor_wh,
                )
        case.call(
            f"storage {storage}, default floor",
            fields,
            tables,
            0.5 * capacity,
            0.1 * rated,
            storage,
            1.0,
            1.0,
        )
        case.call(
            f"storage {storage}, scale 0", fields, tables, 0.5 * capacity, 0.0, storage, 1.0, 0.0
        )
    # max(cap - used, 0.0) of a NaN cap is NaN: Python's max returns its first argument
    # when the comparison with the second is false.
    unrated = sto.StorageParams(
        capacity_wh=1.0, initial_soc_pct=100.0, max_discharge_power_w=math.nan
    )
    packed = sto.pack_storages((unrated,), 1.0, 1)
    case.call("a discharge power of NaN", packed[0], packed[1], 1.0, 0.0, 0, 1.0, 1.0, 0.0)
    return case


def _discharge_case(fields: np.ndarray, tables: np.ndarray) -> Case:
    case = Case(
        "models/storage/discharge",
        sto.discharge,
        "One discharge per call on fresh slot state: limited by the request, the state of "
        "charge, the floor, the slot power, the plan's ceiling and what was discharged "
        "already; a state of charge at and below the minimum; an efficiency curve with table "
        "indices from negative (they count from the end in compiled code) to above 100; "
        "efficiencies and scales of 0 (division by zero); NaN and negative requests.",
    )
    count = len(STORAGES)

    def call(
        label: str,
        storage: int,
        soc_wh: float,
        already: tuple[float, float],
        request: float,
        *,
        hours: float = 1.0,
        scale: float = 1.0,
        limit: float = 1.0,
        floor: Any = None,
    ) -> None:
        soc = np.full(count, 123.25)
        soc[storage] = soc_wh
        raw = np.full(count, 7.5)
        raw[storage] = already[0]
        delivered = np.full(count, 3.125)
        delivered[storage] = already[1]
        arguments: list[Any] = [fields, tables, soc, raw, delivered, storage, request]
        arguments += [hours, scale, limit]
        if floor is not None:
            arguments.append(floor)
        case.call(f"storage {storage}, {label}", *arguments)

    for storage in (0, 1, 3, 4, 6, 7):
        params = STORAGES[storage]
        capacity = params.capacity_wh
        rated = params.max_discharge_power_w
        half = 0.5 * capacity
        call("small request", storage, half, (0.0, 0.0), 0.1 * rated)
        call("request above the slot power", storage, half, (0.0, 0.0), 3.0 * rated)
        call("request above the state of charge", storage, 0.11 * capacity, (0.0, 0.0), rated)
        call("at the minimum", storage, params.min_soc_pct / 100.0 * capacity, (0.0, 0.0), 500.0)
        call("discharged already", storage, half, (0.3 * rated, 0.25 * rated), 0.5 * rated)
        call(
            "quarter hour, partial slot", storage, half, (10.0, 9.0), rated, hours=0.25, scale=0.37
        )
        if storage not in (0, 1):
            continue  # the other storages differ in their parameters, not in the branches
        call("below the minimum", storage, 0.01 * capacity - 5.0, (0.0, 0.0), 500.0)
        call("floor above the state of charge", storage, half, (0.0, 0.0), 500.0, floor=half + 1.0)
        call(
            "floor below the state of charge", storage, half, (0.0, 0.0), rated, floor=half - 300.0
        )
        call("floor below the minimum", storage, half, (0.0, 0.0), 500.0, floor=1.0)
        call("ceiling of the plan", storage, half, (0.0, 0.0), rated, limit=0.25)
        call("ceiling of 0", storage, half, (0.0, 0.0), rated, limit=0.0)
        call("ceiling above 1", storage, half, (0.0, 0.0), 3.0 * rated, limit=2.5)
        call("slot power used up", storage, half, (1.5 * rated, 1.2 * rated), 0.5 * rated)
        call("no request", storage, half, (0.0, 0.0), 0.0)
        call("NaN state of charge", storage, math.nan, (0.0, 0.0), 500.0)
        call("infinite request", storage, half, (0.0, 0.0), math.inf)
        call("scale 0", storage, half, (0.0, 0.0), 500.0, scale=0.0)
        call("slot duration 0", storage, half, (0.0, 0.0), 500.0, hours=0.0)
        call("NaN ceiling", storage, half, (0.0, 0.0), 500.0, limit=math.nan)
        call("NaN floor", storage, half, (0.0, 0.0), 500.0, floor=math.nan)
    # The request of storage 0 (no curve) may be anything; with a curve it sets the table index.
    call("negative request", 0, 5000.0, (0.0, 0.0), -300.0)
    call("NaN request", 0, 5000.0, (0.0, 0.0), math.nan)
    rated = STORAGES[1].max_discharge_power_w
    half = 0.5 * STORAGES[1].capacity_wh
    for index in (-1, -3, -50, -101):
        # index = int((already + request / 0.89) / scale * 100 / rated + 0.5)
        request = (index - 0.75) * rated / 100.0 * 0.89
        call(f"table index {index}", 1, half, (0.0, 0.0), request)
    call("table index 0 from below", 1, half, (0.0, 0.0), -0.9 * rated / 100.0 * 0.89)
    call("table index above 100", 1, half, (2.5 * rated, 0.0), 100.0)
    call("table index 100", 1, half, (0.999 * rated, 0.0), 100.0)
    return case


def _charge_case(fields: np.ndarray, tables: np.ndarray, rates: np.ndarray) -> Case:
    case = Case(
        "models/storage/charge",
        sto.charge,
        "One charge per call on fresh slot state, with an offered energy and at a level: the "
        "storage takes all, is limited by the slot power, the slot cap, the limit by state of "
        "charge, the maximum state of charge and what was charged already; a battery falls "
        "back to a lower level or takes nothing, a vehicle charges up to full; efficiency "
        "curves with table indices up to above 100; efficiencies and scales of 0 (division by "
        "zero); NaN, negative and infinite requests.",
    )
    count = len(STORAGES)

    def call(
        label: str,
        storage: int,
        soc_wh: float,
        already: tuple[float, float],
        request: float,
        factor: float,
        by_factor: bool,
        *,
        hours: float = 1.0,
        scale: float = 1.0,
        cap: float = math.inf,
    ) -> None:
        soc = np.full(count, 123.25)
        soc[storage] = soc_wh
        raw = np.full(count, 7.5)
        raw[storage] = already[0]
        stored = np.full(count, 3.125)
        stored[storage] = already[1]
        caps = np.full(count, 55.5)
        caps[storage] = cap
        case.call(
            f"storage {storage}, {label}",
            fields,
            tables,
            rates,
            soc,
            raw,
            stored,
            caps,
            storage,
            request,
            factor,
            by_factor,
            hours,
            scale,
        )

    for storage in range(count):
        params = STORAGES[storage]
        capacity = params.capacity_wh
        rated = params.max_charge_power_w
        half = 0.5 * capacity
        full = params.max_soc_pct / 100.0 * capacity
        call("offer taken", storage, half, (0.0, 0.0), 0.1 * rated, 0.0, False)
        call("offer above the room", storage, full - 50.0, (0.0, 0.0), rated, 0.0, False)
        call("level 1, full", storage, full, (0.0, 0.0), 0.0, 1.0, True)
        call(
            "level 0.5, quarter hour, partial slot",
            storage,
            half,
            (10.0, 9.0),
            0.0,
            0.5,
            True,
            hours=0.25,
            scale=0.37,
        )
        for factor in (1.0, 0.5):
            call(f"level {factor}", storage, half, (0.0, 0.0), 0.0, factor, True)
            call(
                f"level {factor}, nearly full",
                storage,
                full - 0.2 * rated,
                (0.0, 0.0),
                0.0,
                factor,
                True,
            )
        if storage not in (0, 1, 2, 5):
            continue  # the other storages differ in their parameters, not in the branches
        call("offer above the slot power", storage, half, (0.0, 0.0), 3.0 * rated, 0.0, False)
        call("offer to a full storage", storage, full, (0.0, 0.0), rated, 0.0, False)
        call("offer above the maximum", storage, full + 400.0, (0.0, 0.0), rated, 0.0, False)
        call("offer with a slot cap", storage, half, (0.0, 0.0), rated, 0.0, False, cap=0.3 * rated)
        call("offer after a charge", storage, half, (0.4 * rated, 0.3 * rated), rated, 0.0, False)
        call("offer, slot power used up", storage, half, (1.5 * rated, 1.0), rated, 0.0, False)
        call("no offer", storage, half, (0.0, 0.0), 0.0, 0.0, False)
        call("offer, the factor does not count", storage, half, (0.0, 0.0), 100.0, 0.5, False)
        for factor in (0.3, 0.0, 1.5):
            call(f"level {factor}", storage, half, (0.0, 0.0), 0.0, factor, True)
            call(
                f"level {factor}, nearly full",
                storage,
                full - 0.2 * rated,
                (0.0, 0.0),
                0.0,
                factor,
                True,
            )
        call("level 1, room for no level", storage, full - 1e-3, (0.0, 0.0), 0.0, 1.0, True)
        call("level 1, the request does not count", storage, half, (0.0, 0.0), 999.0, 1.0, True)
        call("level 1 with a slot cap", storage, half, (0.0, 0.0), 0.0, 1.0, True, cap=0.3 * rated)
        call("level 1 after a charge", storage, half, (0.4 * rated, 0.3 * rated), 0.0, 1.0, True)
        call(
            "offer, quarter hour, partial slot",
            storage,
            half,
            (10.0, 9.0),
            150.0,
            0.0,
            False,
            hours=0.25,
            scale=0.37,
        )
        call("level 1, scale 0", storage, half, (0.0, 0.0), 0.0, 1.0, True, scale=0.0)
        call("offer, scale 0", storage, half, (0.0, 0.0), 100.0, 0.0, False, scale=0.0)
        call("negative offer", storage, half, (0.0, 0.0), -200.0, 0.0, False)
        call("infinite offer", storage, half, (0.0, 0.0), math.inf, 0.0, False)
        call("negative level", storage, half, (0.0, 0.0), 0.0, -0.5, True)
        if storage in (0, 2):
            # With an efficiency curve a NaN energy is a table index outside the table, which
            # compiled code does not check: not recorded.
            call("NaN offer", storage, half, (0.0, 0.0), math.nan, 0.0, False)
            call("NaN level", storage, half, (0.0, 0.0), 0.0, math.nan, True)
            call("NaN level, nearly full", storage, full - 10.0, (0.0, 0.0), 0.0, math.nan, True)
        call("NaN state of charge", storage, math.nan, (0.0, 0.0), 100.0, 0.0, False)
        call("NaN slot cap", storage, half, (0.0, 0.0), 100.0, 0.0, False, cap=math.nan)
        call("negative slot cap", storage, half, (0.0, 0.0), 100.0, 0.0, False, cap=-5.0)
    rated = STORAGES[1].max_charge_power_w
    half = 0.5 * STORAGES[1].capacity_wh
    call("table index above 100", 1, half, (2.5 * rated, 0.0), 100.0, 0.0, False)
    call("table index 100", 1, half, (0.999 * rated, 0.0), 100.0, 0.0, False)
    call("table index -1", 1, half, (-0.0175 * rated, 0.0), 0.0, 0.0, False, cap=0.0)
    call("table index -101", 1, half, (-1.0175 * rated, 0.0), 0.0, 0.0, False, cap=0.0)
    return case


def _each_cases(rng: np.random.Generator) -> list[Case]:
    """Return the cases with random inputs on the rough storages."""
    storages = rough_storages()
    hours = 0.25
    fields, tables, rates, _ = sto.pack_storages(storages, hours, 1)
    note = (
        f"{SWEEP} random inputs per call, of numpy default_rng({SEED}), on {ROUGH} storages "
        "that are not real: parameters, limit tables and curves use all bits of a double."
    )
    cap = Case("models/storage/discharge_slot_cap_wh_each", discharge_slot_cap_wh_each, note)
    efficiency = Case(
        "models/storage/discharging_efficiency_at_each", discharging_efficiency_at_each, note
    )
    remaining = Case(
        "models/storage/remaining_discharge_energy_dc_wh_each",
        remaining_discharge_energy_dc_wh_each,
        note,
    )
    discharge = Case(
        "models/storage/discharge_each",
        discharge_each,
        note + " The calls of one recording run one after the other within one slot.",
    )
    charge = Case(
        "models/storage/charge_each",
        charge_each,
        note + " The calls of one recording run one after the other within one slot.",
    )
    for index, storage in enumerate(storages):
        capacity = storage.capacity_wh
        scale = float(rng.uniform(0.3, 1.0))
        rated_out = storage.max_discharge_power_w * hours * scale
        rated_in = storage.max_charge_power_w * hours * scale
        cap.call(
            f"rough storage {index}",
            fields,
            tables,
            rng.uniform(-0.02 * capacity, 1.02 * capacity, SWEEP),
            index,
            hours,
            scale,
        )
        efficiency.call(
            f"rough storage {index}",
            fields,
            tables,
            index,
            rng.uniform(0.0, 1.1 * rated_out, SWEEP),
            scale,
        )
        remaining.call(
            f"rough storage {index}",
            fields,
            tables,
            rng.uniform(0.0, capacity, SWEEP),
            rng.uniform(0.0, 1.1 * rated_out, SWEEP),
            index,
            hours,
            scale,
            rng.choice(np.array([0.0, 0.3, 0.6]), SWEEP) * capacity,
        )
        for part in range(4):
            # Small requests, so that several fit into the slot before a limit is reached.
            discharge.call(
                f"rough storage {index}, part {part}",
                fields,
                tables,
                float(rng.uniform(0.3, 0.95) * capacity),
                index,
                rng.uniform(0.0, 0.3 * rated_out, SWEEP // 4),
                hours,
                scale,
                rng.choice(np.array([1.0, 1.0, 0.5, 0.25]), SWEEP // 4),
                rng.choice(np.array([0.0, 0.0, 0.25]), SWEEP // 4) * capacity,
            )
            start = float(rng.uniform(0.05, 0.97) * capacity)
            if part == 3:
                # Close to full, so that levels fall back.
                start = float(storage.max_soc_pct / 100.0 * capacity - rng.uniform(0.0, rated_in))
            charge.call(
                f"rough storage {index}, part {part}",
                fields,
                tables,
                rates,
                start,
                float(rng.choice(np.array([math.inf, math.inf, 0.7])) * rated_in),
                index,
                rng.uniform(0.0, 0.3 * rated_in, SWEEP // 4),
                rng.uniform(0.0, 1.0, SWEEP // 4),
                rng.random(SWEEP // 4) < 0.5,
                hours,
                scale,
            )
    return [cap, efficiency, remaining, discharge, charge]


def record() -> list[Case]:
    """Record the cases of the storage model."""
    rng = np.random.default_rng(SEED)
    fields, tables, rates, _ = sto.pack_storages(STORAGES, 1.0, SLOTS)
    return [
        _pack_case(),
        _levels_case(rng),
        _dense_case(rng),
        _floors_case(),
        *_slots_cases(),
        _table_entry_case(tables),
        _table_entry_storage_case(),
        _cap_case(rng, fields, tables),
        _efficiency_case(fields, tables),
        _rated_case(fields, tables),
        _remaining_case(fields, tables),
        _discharge_case(fields, tables),
        _charge_case(fields, tables, rates),
        *_each_cases(rng),
    ]
