"""Golden cases of ``akkudoktoreos.optimization.terminalvalue``.

- ``interpolate``: the compiled interpolation, labelled calls and a sweep over random
  points per curve; ``value``: ``ValueCurve.value``.
- ``trailing_window``: windows that fit, are short, empty, of a negative length, of None.
- ``build_continuation_curve``: every branch, ties of prices, the export step with an even and
  an odd number of positive tariffs, random windows.
- ``combine_batteries``: one battery, several with equal and different curves, tables and
  levels, capacities of 0, no battery, an inverter missing; standby powers and reference load
  fractions weighted by inverter power, peak shaving of all or of some.
- ``highest_soc_wh``: batteries that start above, at and below their ceiling.
"""

from dataclasses import replace

import numpy as np

from akkudoktoreos.devices.models.inverter import InverterParams
from akkudoktoreos.devices.models.storage import StorageParams
from akkudoktoreos.optimization import terminalvalue as tv
from parity.case import Case

SEED = 20270101
SWEEP = 300
NAN = float("nan")
INF = float("inf")


def interpolate_each(
    xp: np.ndarray, fp: np.ndarray, x: np.ndarray, clamp_at_zero: bool
) -> np.ndarray:
    """Call ``interpolate`` once per ``x``."""
    return np.array([tv.interpolate(xp, fp, float(v), clamp_at_zero) for v in x])


def value(energy_wh: np.ndarray, value_eur: np.ndarray, clamp_at_zero: bool, x: float) -> float:
    """Call ``ValueCurve.value`` of a curve with the given points."""
    return tv.ValueCurve(
        energy_wh=energy_wh, value_eur=value_eur, clamp_at_zero=clamp_at_zero
    ).value(x)


def _interpolate_cases(rng: np.random.Generator) -> list[Case]:
    labelled = Case(
        "objective/terminalvalue/interpolate",
        tv.interpolate,
        "interpolate: no points, the clamp at 0 and -0.0, at and outside the ends, at knots, "
        "repeated points, NaN.",
    )
    xp = np.array([0.0, 1000.0, 2500.0, 2500.0, 6000.0])
    fp = np.array([0.0, 0.31, 0.6, 0.7, 0.9])
    labelled.call("no points", np.zeros(0), np.zeros(0), 5.0, False)
    for x in (-1.0, 0.0, -0.0, 1e-300, 1000.0, 1700.0, 2500.0, 5999.0, 6000.0, 7000.0, NAN):
        for clamp in (True, False):
            labelled.call(f"x {x!r}, clamp {clamp}", xp, fp, x, clamp)
    labelled.call("one point", np.array([5.0]), np.array([2.0]), 3.0, False)
    labelled.call("a NaN point", np.array([0.0, NAN, 4.0]), np.array([1.0, 2.0, 3.0]), 2.0, False)
    labelled.call(
        "descending points", np.array([4.0, 2.0, 0.0]), np.array([1.0, 2.0, 3.0]), 1.0, False
    )
    swept = Case(
        "objective/terminalvalue/interpolate_each",
        interpolate_each,
        f"interpolate over {SWEEP} random values per random curve, with and without clamp.",
    )
    for points in (2, 3, 7, 20):
        x_points = np.sort(rng.uniform(-200.0, 9000.0, points))
        f_points = rng.uniform(-1.0, 3.0, points)
        for clamp in (True, False):
            swept.sweep(
                f"{points} points, clamp {clamp}",
                ("x",),
                x_points,
                f_points,
                rng.uniform(-500.0, 9500.0, SWEEP),
                clamp,
            )
    curve = Case(
        "objective/terminalvalue/value",
        value,
        "ValueCurve.value: an empty curve, with and without clamp.",
    )
    curve.call("empty", np.zeros(0), np.zeros(0), True, 3.0)
    curve.call("clamp", xp, fp, True, -3.0)
    curve.call("no clamp", xp, fp, False, -3.0)
    curve.call("inside", xp, fp, False, 1234.5678)
    return [labelled, swept, curve]


def _window_case(rng: np.random.Generator) -> Case:
    case = Case(
        "objective/terminalvalue/trailing_window",
        tv.trailing_window,
        "trailing_window: a window that fits, longer than the data, an end behind the data, "
        "no values, a window of 0 and of a negative length, None. The result is a view of "
        "the values (aliases).",
    )
    values = rng.uniform(0.0, 900.0, 30)
    case.call("fits", values, 30, 12)
    case.call("longer than the data", values, 30, 96)
    case.call("end behind the data", values, 40, 12)
    case.call("end inside", values, 20, 6)
    case.call("window 0", values, 20, 0)
    case.call("negative window", values, 20, -5)
    case.call("end 0", values, 0, 5)
    case.call("no values", np.zeros(0), 10, 5)
    case.call("None", None, 10, 5)
    return case


def _continuation_case(rng: np.random.Generator) -> Case:
    case = Case(
        "objective/terminalvalue/build_continuation_curve",
        tv.build_continuation_curve,
        "build_continuation_curve: an empty window, no energy, residual load only, the "
        "battery fills before the residual load ends, equal prices (stable order), prices "
        "below the storage cost, the export step with an even and odd number of positive "
        "tariffs, capped by the export bandwidth, NaN inputs, random windows.",
    )

    def window(slots: int) -> dict[str, np.ndarray]:
        return {
            "prices_per_wh": rng.uniform(-0.05e-3, 0.5e-3, slots),
            "load_wh": rng.uniform(100.0, 900.0, slots),
            "pv_wh": rng.uniform(0.0, 1500.0, slots) * (rng.random(slots) < 0.5),
            "feed_in_per_wh": rng.uniform(-0.02e-3, 0.1e-3, slots),
        }

    base = window(12)
    case.call("empty window", **window(0), max_energy_wh=5000.0)
    case.call("no energy", **base, max_energy_wh=0.0)
    case.call("NaN energy", **base, max_energy_wh=NAN)
    case.call("residual only", **base, max_energy_wh=1e9)
    case.call("battery fills", **base, max_energy_wh=1234.5)
    case.call("storage cost", **base, max_energy_wh=1e9, lcos_per_kwh=0.2, dc_to_ac_efficiency=0.9)
    case.call(
        "export allowed, 11 positive tariffs", **base, max_energy_wh=1e9, grid_export_allowed=True
    )
    odd = dict(base)
    odd["feed_in_per_wh"] = np.where(np.arange(12) == 3, 0.07e-3, base["feed_in_per_wh"])
    case.call(
        "export allowed, 12 positive tariffs", **odd, max_energy_wh=1e9, grid_export_allowed=True
    )
    case.call(
        "export capped",
        **base,
        max_energy_wh=1e9,
        grid_export_allowed=True,
        max_export_wh_per_slot=123.4,
    )
    case.call(
        "export capped at 0",
        **base,
        max_energy_wh=1e9,
        grid_export_allowed=True,
        max_export_wh_per_slot=0.0,
    )
    case.call("export after a full battery", **base, max_energy_wh=500.0, grid_export_allowed=True)
    case.call(
        "no positive tariff",
        **{**base, "feed_in_per_wh": -np.abs(base["feed_in_per_wh"])},
        max_energy_wh=1e9,
        grid_export_allowed=True,
    )
    case.call(
        "equal prices",
        prices_per_wh=np.array([0.2, 0.3, 0.2, 0.3, 0.2]),
        load_wh=np.array([100.0, 200.0, 300.0, 400.0, 500.0]),
        pv_wh=np.zeros(5),
        feed_in_per_wh=np.zeros(5),
        max_energy_wh=750.0,
    )
    case.call(
        "series of different lengths",
        prices_per_wh=base["prices_per_wh"][:5],
        load_wh=base["load_wh"],
        pv_wh=base["pv_wh"][:8],
        feed_in_per_wh=base["feed_in_per_wh"][:3],
        max_energy_wh=1e9,
        grid_export_allowed=True,
    )
    case.call(
        "NaN inputs",
        prices_per_wh=np.array([0.3, NAN, 0.2, 0.1]),
        load_wh=np.array([100.0, 200.0, NAN, 400.0]),
        pv_wh=np.array([0.0, 0.0, 0.0, -0.0]),
        feed_in_per_wh=np.array([NAN, 0.1, INF, 0.2]),
        max_energy_wh=1e9,
        dc_to_ac_efficiency=NAN,
        grid_export_allowed=True,
    )
    case.call(
        "large and small energies",
        prices_per_wh=np.array([0.3, 0.2, 0.1]),
        load_wh=np.array([1e16, 1.0, 1.0]),
        pv_wh=np.zeros(3),
        feed_in_per_wh=np.full(3, 0.05),
        max_energy_wh=1e17,
        grid_export_allowed=True,
    )
    case.call(
        "a median that rounds",
        **{**base, "feed_in_per_wh": np.array([1e308, 1.7e308] + [0.0] * 10)},
        max_energy_wh=1e9,
        grid_export_allowed=True,
    )
    for index in range(10):
        slots = int(rng.integers(1, 40))
        case.call(
            f"random {index}",
            **window(slots),
            max_energy_wh=float(rng.uniform(0.0, 20000.0)),
            lcos_per_kwh=float(rng.uniform(0.0, 0.1)),
            dc_to_ac_efficiency=float(rng.uniform(0.8, 1.0)),
            grid_export_allowed=bool(index % 2),
            max_export_wh_per_slot=None if index % 3 else float(rng.uniform(0.0, 3000.0)),
        )
    return case


def _combine_case(rng: np.random.Generator) -> Case:
    case = Case(
        "objective/terminalvalue/combine_batteries",
        tv.combine_batteries,
        "combine_batteries: no battery, one, several with random parameters, equal and "
        "different curves and levels, limit tables of different lengths (zip stops at the "
        "shortest), capacities of 0, inverters without power, without AC charge limit, an "
        "inverter of no battery, two inverters of one battery, a battery without inverter "
        "(KeyError, also after tuples of NaN charge levels).",
    )
    curve = ((0.0, 0.9), (0.5, 0.95), (1.0, 0.93))

    def battery() -> StorageParams:
        return StorageParams(
            capacity_wh=float(rng.uniform(2000.0, 15000.0)),
            initial_soc_pct=float(rng.uniform(10.0, 90.0)),
            min_soc_pct=float(rng.uniform(0.0, 20.0)),
            max_soc_pct=float(rng.uniform(80.0, 100.0)),
            charging_efficiency=float(rng.uniform(0.85, 0.98)),
            discharging_efficiency=float(rng.uniform(0.85, 0.98)),
            max_charge_power_w=float(rng.uniform(1000.0, 9000.0)),
            max_discharge_power_w=float(rng.uniform(1000.0, 9000.0)),
            lcos_per_kwh=float(rng.uniform(0.0, 0.1)),
        )

    def inverter(index: int) -> InverterParams:
        return InverterParams(
            max_power_w=float(rng.uniform(2000.0, 10000.0)),
            battery_index=index,
            dc_to_ac_efficiency=float(rng.uniform(0.9, 0.99)),
            ac_to_dc_efficiency=float(rng.uniform(0.9, 0.99)),
            max_ac_charge_power_w=float(rng.uniform(1000.0, 5000.0)),
        )

    one = battery()
    case.call("no battery", (), (inverter(0),))
    case.call("one battery", (one,), (inverter(0),))
    case.call("one battery, no inverter", (one,), ())
    two = (battery(), battery())
    case.call("two batteries", two, (inverter(0), inverter(1)))
    case.call(
        "two batteries, inverters reversed, one of no battery",
        two,
        (inverter(1), replace(inverter(0), battery_index=None), inverter(0)),
    )
    case.call("two batteries, inverter 1 missing", two, (inverter(0),))
    case.call(
        "two batteries, two inverters of battery 0 (the last counts)",
        two,
        (inverter(0), inverter(1), inverter(0)),
    )
    same = tuple(
        replace(
            b,
            charge_rates=(0.0, 0.5, 1.0),
            charging_efficiency_curve=curve,
            discharging_efficiency_curve=curve,
            charge_power_limit_w_by_soc=tuple(float(v) for v in rng.uniform(0.0, 5000.0, 101)),
            discharge_power_limit_w_by_soc=(3000.0,),
        )
        for b in (battery(), battery(), battery())
    )
    units = tuple(
        replace(
            inverter(index),
            dc_to_ac_efficiency_curve=curve,
            ac_to_dc_efficiency_curve=curve,
            ac_charge_limits_total_charge=index == 1,
        )
        for index in range(3)
    )
    case.call("three with equal curves", same, units)
    different = (
        replace(same[0], charge_rates=(0.0, 1.0)),
        replace(same[1], charging_efficiency_curve=None),
        replace(same[2], discharge_power_limit_w_by_soc=None),
    )
    case.call(
        "three with different curves",
        different,
        (
            units[0],
            replace(units[1], dc_to_ac_efficiency_curve=None),
            replace(units[2], max_ac_charge_power_w=None),
        ),
    )
    case.call(
        "tables of different lengths",
        (
            replace(same[0], charge_power_limit_w_by_soc=(1.0, 2.0, 3.0)),
            replace(same[1], charge_power_limit_w_by_soc=(10.0, 20.0)),
        ),
        units[:2],
    )
    empty = (replace(one, capacity_wh=0.0), replace(one, capacity_wh=0.0))
    case.call(
        "capacities of 0",
        empty,
        (replace(inverter(0), max_power_w=0.0), replace(inverter(1), max_power_w=0.0)),
    )
    case.call(
        "sums of very different sizes",
        (
            replace(one, capacity_wh=1e16),
            replace(one, capacity_wh=1.0),
            replace(one, capacity_wh=1.0),
        ),
        (inverter(0), inverter(1), inverter(2)),
    )
    case.call(
        "NaN capacity",
        (replace(one, capacity_wh=NAN), battery()),
        (inverter(0), inverter(1)),
    )
    for index in range(4):
        count = int(rng.integers(2, 5))
        case.call(
            f"random {index}",
            tuple(battery() for _ in range(count)),
            tuple(inverter(b) for b in range(count)),
        )
    # NaN charge levels: whether the tuples are equal depends on whether their NaN items
    # are one float object, but a battery without inverter raises KeyError after the
    # comparisons either way.
    shared = tuple(replace(b, charge_rates=(NAN,)) for b in two)
    case.call("two batteries, the same NaN charge level, no inverter", shared, ())
    distinct = tuple(replace(b, charge_rates=(float("nan"),)) for b in two)
    case.call("two batteries, two NaN charge levels, no inverter", distinct, ())
    case.call("two batteries, two NaN charge levels, inverter 1 missing", distinct, (inverter(0),))
    # Standby power and the reference load fraction of the DC to AC curve are weighted by the
    # power of the inverters (a mean without power), not taken from the first inverter.
    own = np.random.default_rng(SEED + 5)

    def unit(index: int, power: float, fraction: float, standby: float) -> InverterParams:
        return InverterParams(
            max_power_w=power,
            battery_index=index,
            dc_to_ac_efficiency_reference_load_fraction=fraction,
            standby_power_w=standby,
        )

    case.call(
        "equal powers, reference load fractions 0.1 and 0.3, standby 10 and 20 W",
        two,
        (unit(0, 5000.0, 0.1, 10.0), unit(1, 5000.0, 0.3, 20.0)),
    )
    three = (battery(), battery(), battery())
    case.call(
        "random powers, reference load fractions and standby powers",
        three,
        tuple(
            unit(
                index,
                float(own.uniform(2000.0, 10000.0)),
                float(own.uniform(0.05, 0.6)),
                float(own.uniform(0.0, 40.0)),
            )
            for index in range(3)
        ),
    )
    case.call(
        "inverters without power, reference load fractions and standby powers",
        three,
        tuple(
            unit(index, 0.0, float(own.uniform(0.05, 0.6)), float(own.uniform(0.0, 40.0)))
            for index in range(3)
        ),
    )
    # The combined battery shaves peaks only if all do.
    for label, flags in (
        ("all shave peaks", (True, True, True)),
        ("the first does not shave peaks", (False, True, True)),
        ("only the first shaves peaks", (True, False, False)),
    ):
        case.call(
            f"three batteries, {label}",
            tuple(replace(b, peak_shaving=flag) for b, flag in zip(three, flags)),
            tuple(inverter(index) for index in range(3)),
        )
    return case


def _highest_case() -> Case:
    case = Case(
        "objective/terminalvalue/highest_soc_wh",
        tv.highest_soc_wh,
        "highest_soc_wh: the ceiling of the pool plus what each battery holds above its own at "
        "the start. Batteries above, at and below their ceiling, no battery, sums of very "
        "different sizes, NaN.",
    )
    rng = np.random.default_rng(SEED + 6)

    def battery(above: float) -> StorageParams:
        ceiling = float(rng.uniform(70.0, 95.0))
        return StorageParams(
            capacity_wh=float(rng.uniform(2000.0, 15000.0)),
            initial_soc_pct=ceiling + above,
            max_soc_pct=ceiling,
        )

    pool = battery(0.0)
    case.call("no battery", pool, ())
    case.call("the pool itself, at its ceiling", pool, (pool,))
    for label, offsets in (
        ("one above", (float(rng.uniform(0.1, 5.0)),)),
        ("one below", (-float(rng.uniform(0.1, 50.0)),)),
        (
            "above, below and at the ceiling",
            (float(rng.uniform(0.1, 5.0)), -float(rng.uniform(0.1, 50.0)), 0.0),
        ),
        ("three above", tuple(float(v) for v in rng.uniform(0.1, 5.0, 3))),
    ):
        case.call(label, pool, tuple(battery(offset) for offset in offsets))
    huge = replace(battery(3.0), capacity_wh=1e18)
    case.call("sums of very different sizes", pool, (huge, battery(1.0), battery(2.0)))
    case.call("a NaN initial state", pool, (replace(pool, initial_soc_pct=NAN), battery(1.0)))
    case.call("a NaN ceiling", pool, (replace(pool, max_soc_pct=NAN), battery(1.0)))
    return case


def record() -> list[Case]:
    """Record the cases of the terminal value."""
    rng = np.random.default_rng(SEED)
    return [
        *_interpolate_cases(rng),
        _window_case(rng),
        _continuation_case(rng),
        _combine_case(rng),
        _highest_case(),
    ]
