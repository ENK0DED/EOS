"""Golden cases of ``akkudoktoreos.optimization.tailvalue`` and its records in ``solutionmodel``.

- ``tail_actions``, ``action_name``: every branch, discharge ceilings between 0 and 1.
- ``build_arguments``: the arguments of the builds the other cases name.
- ``build_tail_value_curve``: tails of random forecasts for batteries with and without
  curves, direct marketing with export capacities per level, a feed-in limit of 0, no tail,
  fewer grid points, a discharge ceiling, a grid import limit with a price for the import above
  it, a state grid above the operating ceiling, inverters without battery, and the errors. The curve is recorded with what its trace holds (but
  the load table, see ``objective.curve_fields``).
- ``solve_tail``, ``replay_tail``: called directly on the arrays a curve is built from, with
  output arrays that start as 0.25, and with an action table no slot can use.
- ``tail_plan``, ``tail_diagnostics``: of the curves above, from several start energies.
- ``TailPlanSlot``, ``TailDiagnostics``: their defaults (pydantic models, recorded as the dict
  of ``model_dump``).
"""

from dataclasses import replace
from typing import Any, Optional

import numpy as np

from akkudoktoreos.devices.models.inverter import InverterParams, pack_inverters
from akkudoktoreos.devices.models.storage import StorageParams, pack_storages
from akkudoktoreos.optimization import tailvalue as tl
from akkudoktoreos.optimization.kernel.selfconsumption import load_table
from akkudoktoreos.optimization.solutionmodel import TailDiagnostics, TailPlanSlot
from akkudoktoreos.optimization.terminalvalue import ValueCurve
from parity.case import Case
from parity.targets import kernelscenarios as ks
from parity.targets.objective import curve_fields

SEED = 20270102
NAN = float("nan")
INF = float("inf")

_CURVE = ((0.0, 0.9), (0.3, 0.96), (1.0, 0.94))


def _tail(seed: int, slots: int, slot_h: float, negative: bool) -> dict[str, np.ndarray]:
    tail = ks.forecasts(seed, slots, slot_h, negative_tariff=negative)
    return {
        "prices_per_wh": tail["import_price_per_wh"],
        "load_wh": tail["load_wh"],
        "pv_wh": tail["pv_wh"],
        "feed_in_per_wh": tail["feed_in_tariff_per_wh"],
    }


def _continuation(rng: np.random.Generator) -> ValueCurve:
    energy = np.sort(rng.uniform(0.0, 12000.0, 4))
    energy[0] = 0.0
    return ValueCurve(energy_wh=energy, value_eur=np.cumsum(rng.uniform(0.0, 1.0, 4)) - 0.2)


def builds() -> dict[str, dict[str, Any]]:
    """Return the arguments of ``build_tail_value_curve`` by name."""
    rng = np.random.default_rng(SEED)
    battery = StorageParams(
        capacity_wh=float(rng.uniform(5000.0, 12000.0)),
        initial_soc_pct=float(rng.uniform(20.0, 80.0)),
        min_soc_pct=float(rng.uniform(5.0, 15.0)),
        max_soc_pct=float(rng.uniform(85.0, 100.0)),
        charging_efficiency=float(rng.uniform(0.88, 0.97)),
        discharging_efficiency=float(rng.uniform(0.88, 0.97)),
        max_charge_power_w=float(rng.uniform(2000.0, 6000.0)),
        max_discharge_power_w=float(rng.uniform(2000.0, 6000.0)),
        lcos_per_kwh=float(rng.uniform(0.0, 0.05)),
        charge_rates=(0.0, 0.5, 1.0),
    )
    inverter = InverterParams(
        max_power_w=float(rng.uniform(4000.0, 9000.0)),
        dc_to_ac_efficiency=float(rng.uniform(0.92, 0.98)),
        ac_to_dc_efficiency=float(rng.uniform(0.92, 0.98)),
    )
    curved = replace(battery, charging_efficiency_curve=_CURVE, discharging_efficiency_curve=_CURVE)
    curved_inverter = replace(
        inverter,
        dc_to_ac_efficiency_curve=_CURVE,
        ac_to_dc_efficiency_curve=_CURVE,
        max_ac_charge_power_w=float(rng.uniform(1000.0, 3000.0)),
    )
    common = {
        "battery": battery,
        "inverter": inverter,
        "slot_duration_h": 1.0,
        **_tail(SEED, 12, 1.0, False),
        "continuation": _continuation(rng),
        "charge_rates": [0.5, 1.0],
        "export_rates": [],
        "direct_marketing": False,
    }
    market = {
        **common,
        **_tail(SEED + 1, 16, 0.5, True),
        "slot_duration_h": 0.5,
        "battery": curved,
        "inverter": curved_inverter,
        "export_rates": [0.5, 1.0],
        "direct_marketing": True,
        "grid_export_limit_w": 3500.0,
        "export_capacity_by_rate_wh": {0.5: 900.0, 1.0: 1700.0, 0.0: 25.0},
    }
    return {
        "plain": common,
        "fewer points": {**common, "grid_points": 7, "pv_charge_switchable": False},
        "market": market,
        "market, no capacities": {**market, "export_capacity_by_rate_wh": None},
        "market, feed-in limit 0": {**market, "grid_export_limit_w": 0.0},
        "market, negative AC": {
            **market,
            "inverter": replace(curved_inverter, max_ac_charge_power_w=0.0),
            "charge_rates": [1.0, -0.5, 0.0],
        },
        "no tail": {
            **common,
            "prices_per_wh": np.zeros(0),
            "load_wh": np.zeros(0),
            "pv_wh": np.zeros(0),
            "feed_in_per_wh": np.zeros(0),
        },
        "empty continuation": {**common, "continuation": ValueCurve()},
        # The local discharge up to a ceiling, and none at all.
        "ceiling": {**common, "discharge_limit": 0.4},
        "no discharge": {**common, "discharge_limit": 0.0},
        # A grid import limit: a battery that shaves peaks keeps to it, import above it has a
        # price. The loads of the tail lie around the limit.
        "import limit": {
            **common,
            "battery": replace(battery, peak_shaving=True),
            "discharge_limit": 0.0,
            "grid_import_limit_w": 450.0,
            "import_excess_eur_per_wh": 0.01,
        },
        "import limit, no price": {
            **common,
            "battery": replace(battery, peak_shaving=True),
            "discharge_limit": 0.0,
            "grid_import_limit_w": 450.0,
        },
        "import limit, no shaving": {
            **common,
            "grid_import_limit_w": 450.0,
            "import_excess_eur_per_wh": 0.01,
        },
        # The state grid ends above the operating ceiling: given, and from the initial state.
        "above the ceiling": {**common, "highest_wh": battery.capacity_wh * 0.995},
        "started above the ceiling": {
            **common,
            "battery": replace(battery, initial_soc_pct=battery.max_soc_pct + 2.5),
        },
        "ceiling as given": {**common, "highest_wh": None},
        # Inverters without battery carry PV beside the small inverter of the battery, and
        # draw their standby power in the slots without PV.
        "pv inverters": {
            **market,
            "inverter": replace(curved_inverter, max_power_w=900.0, standby_power_w=7.5),
            "pv_inverters": (
                InverterParams(max_power_w=2500.0, battery_index=None, standby_power_w=11.0),
                InverterParams(
                    max_power_w=1200.0, battery_index=None, dc_to_ac_efficiency_curve=_CURVE
                ),
            ),
        },
        "small inverter alone": {
            **market,
            "inverter": replace(curved_inverter, max_power_w=900.0, standby_power_w=7.5),
            "pv_inverters": (),
        },
    }


def build_arguments(build: str) -> dict[str, Any]:
    """Return the arguments of a build; the export capacities as a list of pairs."""
    arguments = dict(builds()[build])
    capacities = arguments.get("export_capacity_by_rate_wh")
    if capacities is not None:
        arguments["export_capacity_by_rate_wh"] = list(capacities.items())
    if "pv_inverters" in arguments:
        arguments["pv_inverters"] = list(arguments["pv_inverters"])
    return arguments


def build_tail_value_curve(build: str, changes: Optional[dict[str, Any]] = None) -> dict[str, Any]:
    """Call ``build_tail_value_curve`` with the arguments of a build, some replaced."""
    arguments = {**builds()[build], **(changes or {})}
    return curve_fields(tl.build_tail_value_curve(**arguments))


def _curve(build: str) -> ValueCurve:
    return tl.build_tail_value_curve(**builds()[build])


def plan_columns(plan: list[TailPlanSlot], float_flags: bool = False) -> dict[str, Any]:
    """Return the slots of a tail plan as columns.

    Per field of ``TailPlanSlot`` the list of its strings, or the array of its numbers
    (int64 for the int fields, float64 else). ``float_flags`` writes the two flags as
    float64, for flags beyond 64 bits: ``int`` of an integral float is that float exactly.
    """
    dumps = [slot.model_dump() for slot in plan]
    columns: dict[str, Any] = {}
    flags = ("dc_charge_allowed", "discharge_allowed") if float_flags else ()
    for name, info in TailPlanSlot.model_fields.items():
        values = [dump[name] for dump in dumps]
        if info.annotation is str:
            columns[name] = values
        elif info.annotation is int and name not in flags:
            columns[name] = np.array(values, dtype=np.int64)
        else:
            columns[name] = np.array(values, dtype=np.float64)
    return columns


def _changed(curve: ValueCurve, change: str) -> ValueCurve:
    """Return a curve whose trace has an action table or tariffs of another shape."""
    trace = curve.trace
    if not change or trace is None:
        return curve
    if change == "flags of 1e20":
        actions = trace.actions.copy()
        actions[:, 0] = 1e20
        return replace(curve, trace=replace(trace, actions=actions))
    if change.startswith("DC flags of "):
        actions = trace.actions.copy()
        actions[:, 0] = float(change.removeprefix("DC flags of "))
        return replace(curve, trace=replace(trace, actions=actions))
    if change == "no tariffs":
        return replace(curve, trace=replace(trace, arrays=(*trace.arrays[:3], np.zeros(0))))
    if change == "actions (2, 4, 2), the last element 1":
        actions = np.zeros((2, 4, 2))
        actions[-1, -1, -1] = 1.0
        return replace(curve, trace=replace(trace, actions=actions))
    actions = {
        "no action rows": np.zeros((0, 4)),
        "no actions": np.zeros((0, 0)),
        "actions of no dimension": np.zeros(()),
        "actions of one dimension": np.zeros(4),
        "three columns": np.zeros((1, 3)),
        "actions of three dimensions": trace.actions[..., None].copy(),
    }[change]
    return replace(curve, trace=replace(trace, actions=actions))


def tail_plan(
    build: str, energy_wh: float, control_horizon_hours: float, change: str = ""
) -> dict[str, Any]:
    """Call ``tail_plan`` on the curve of a build; the slots as columns (``plan_columns``).

    ``change`` changes the trace of the curve first (``_changed``).
    """
    curve = _changed(_curve(build), change)
    plan = tl.tail_plan(curve, energy_wh, control_horizon_hours)
    # Flags as floats where they come from changed flags: the sign of a 0 shows.
    return plan_columns(plan, change == "flags of 1e20" or change.startswith("DC flags of "))


def tail_plan_of_curve(energy_wh: float) -> dict[str, Any]:
    """Call ``tail_plan`` on a curve without trace."""
    return plan_columns(tl.tail_plan(ValueCurve(), energy_wh, 0.0))


def tail_diagnostics(build: Optional[str], change: str = "") -> Optional[dict]:
    """Call ``tail_diagnostics`` on the curve of a build (None: a curve without trace).

    ``change`` changes the trace of the curve first (``_changed``).
    """
    curve = ValueCurve() if build is None else _changed(_curve(build), change)
    found = tl.tail_diagnostics(curve)
    return None if found is None else found.model_dump()


def _kernel(build: str) -> dict[str, Any]:
    """Return the arrays ``build_tail_value_curve`` hands to the compiled recursion."""
    arguments = builds()[build]
    battery = arguments["battery"]
    fields, tables, rates, _ = pack_storages((battery,), arguments["slot_duration_h"], 1)
    i_fields, curve_x, curve_y = pack_inverters(
        (arguments["inverter"], *arguments.get("pv_inverters", ()))
    )
    curve = tl.build_tail_value_curve(**arguments)
    trace = curve.trace
    return {
        "import_excess_eur_per_wh": trace.import_excess_eur_per_wh,
        "prices": trace.arrays[0],
        "loads": trace.arrays[1],
        "pvs": trace.arrays[2],
        "tariffs": trace.arrays[3],
        "states": trace.states,
        "actions": trace.actions,
        "constants": trace.constants,
        "s_fields": fields,
        "s_tables": tables,
        "s_rates": rates,
        "i_fields": i_fields,
        "curve_x": curve_x,
        "curve_y": curve_y,
        "value_table": trace.value_table,
    }


def solve_tail(
    prices: np.ndarray,
    loads: np.ndarray,
    pvs: np.ndarray,
    tariffs: np.ndarray,
    states: np.ndarray,
    continuation_values: np.ndarray,
    actions: np.ndarray,
    constants: np.ndarray,
    s_fields: np.ndarray,
    s_tables: np.ndarray,
    s_rates: np.ndarray,
    i_fields: np.ndarray,
    curve_x: np.ndarray,
    curve_y: np.ndarray,
    values_out: np.ndarray,
    operating_out: np.ndarray,
    continuation_out: np.ndarray,
    value_table: np.ndarray,
    import_excess_eur_per_wh: float = 0.0,
) -> None:
    """Call ``solve_tail`` with the load table of the kernel."""
    axis, levels, values = load_table()
    tl.solve_tail(
        prices, loads, pvs, tariffs, states, continuation_values, actions, constants, axis,
        levels, values, s_fields, s_tables, s_rates, i_fields, curve_x, curve_y, values_out,
        operating_out, continuation_out, value_table, import_excess_eur_per_wh,
    )  # fmt: skip


def replay_tail(
    prices: np.ndarray,
    loads: np.ndarray,
    pvs: np.ndarray,
    tariffs: np.ndarray,
    states: np.ndarray,
    value_table: np.ndarray,
    actions: np.ndarray,
    constants: np.ndarray,
    s_fields: np.ndarray,
    s_tables: np.ndarray,
    s_rates: np.ndarray,
    i_fields: np.ndarray,
    curve_x: np.ndarray,
    curve_y: np.ndarray,
    start_state_wh: float,
    trace: np.ndarray,
    candidates: np.ndarray,
    import_excess_eur_per_wh: float = 0.0,
) -> None:
    """Call ``replay_tail`` with the load table of the kernel."""
    axis, levels, values = load_table()
    tl.replay_tail(
        prices, loads, pvs, tariffs, states, value_table, actions, constants, axis, levels,
        values, s_fields, s_tables, s_rates, i_fields, curve_x, curve_y, start_state_wh, trace,
        candidates, import_excess_eur_per_wh,
    )  # fmt: skip


def tail_plan_slot_model(fields: dict[str, Any]) -> dict:
    """Build a ``TailPlanSlot`` from the given fields and return ``model_dump``."""
    return TailPlanSlot(**fields).model_dump()


def tail_diagnostics_model() -> dict:
    """Build ``TailDiagnostics()`` and return ``model_dump``."""
    return TailDiagnostics().model_dump()


def record() -> list[Case]:
    """Record the cases of the tail value."""
    rng = np.random.default_rng(SEED + 7)
    actions = Case(
        "objective/tailvalue/tail_actions",
        tl.tail_actions,
        "tail_actions: rates of 0 and below, direct marketing on and off, switchable or not, "
        "and the ceiling of the local discharge (its action only above 0).",
    )
    actions.call("plain", [0.5, 1.0], [0.5, 1.0], False)
    actions.call("market", [0.0, 0.5, -1.0, 1.0], [1.0, 0.0, 0.25], True)
    actions.call("market, not switchable", [1.0], [1.0], True, False)
    actions.call("no rates", [], [], True)
    actions.call("NaN rates", [NAN, 1.0], [NAN, 0.5], True)
    for limit in (0.4, 1.0, 1.5, 5e-324, 0.0, -0.0, -1.0, NAN, INF):
        actions.call(f"a discharge ceiling of {limit!r}", [1.0], [0.5], True, True, limit)
    names = Case("objective/tailvalue/action_name", tl.action_name, "action_name: every branch.")
    for action in (
        (1, 1, 0.0, 0.5),
        (1, 0, 0.5, 0.0),
        (1, 1, 0.0, 0.0),
        (1, 0, 0.0, 0.0),
        (0, 1, 0.0, 0.0),
        (0, 0, 0.0, 0.0),
        (0, 0, NAN, NAN),
        (2, -1, -0.5, -0.5),
        # The discharge ceiling is a float: every value but 0 counts as a discharge.
        (1, 0.4, 0.0, 0.0),
        (0, 0.4, 0.0, 0.0),
        (1, 0.0, 0.0, 0.0),
        (0, -0.0, 0.0, 0.0),
        (1, NAN, 0.0, 0.0),
        (0, -0.5, 0.0, 0.0),
    ):
        names.call(repr(action), action)
    arguments = Case(
        "objective/tailvalue/build_arguments",
        build_arguments,
        "The arguments of build_tail_value_curve the other cases name (builds of the target), "
        "the export capacities per level as a list of pairs in the order of the dict.",
    )
    for name in builds():
        arguments.call(name, name)
    build = Case(
        "objective/tailvalue/build_tail_value_curve",
        build_tail_value_curve,
        "build_tail_value_curve of the builds of the target, and its errors: series of "
        "different lengths, a NaN or infinite forecast, a limit table it cannot pack, and "
        "grid point counts np.linspace refuses.",
    )
    for name in builds():
        build.call(name, name)
    build.call("different lengths", "plain", {"load_wh": np.ones(3)})
    build.call("NaN", "plain", {"pv_wh": np.where(np.arange(12) == 4, NAN, 1.0)})
    build.call("infinite", "plain", {"feed_in_per_wh": np.full(12, INF)})
    # The count of np.linspace: negative, a float of 2^63 (no values), too many bytes.
    for points in (-1, 0, 1, 2**63 - 1, 2**63 - 512, 2**63 - 513, 2**61, 2**60):
        build.call(f"{points} grid points", "plain", {"grid_points": points})
    build.call(
        "a limit table of two values",
        "plain",
        {"battery": replace(builds()["plain"]["battery"], charge_power_limit_w_by_soc=(1.0, 2.0))},
    )
    solve = Case(
        "objective/tailvalue/solve_tail",
        solve_tail,
        "solve_tail on the arrays of the builds plain, market, with a grid import limit and "
        "with inverters without battery, outputs that start as 0.25, "
        "an action table of export actions only in slots without a positive tariff, and a "
        "continuation of another length and of one value (the slice assignment of numba).",
    )
    replay = Case(
        "objective/tailvalue/replay_tail",
        replay_tail,
        "replay_tail on the arrays of the same builds from random start states, "
        "the trace and candidates starting as 0.25.",
    )
    for name in (
        "plain",
        "market",
        "fewer points",
        "import limit",
        "import limit, no price",
        "pv inverters",
    ):
        kernel = _kernel(name)
        count = len(kernel["states"])
        slots = len(kernel["prices"])
        table = kernel.pop("value_table")
        continuation = table[slots].copy()
        given = {key: kernel[key] for key in kernel}
        solve.call(
            name,
            **given,
            continuation_values=continuation,
            values_out=np.full(count, 0.25),
            operating_out=np.full(count, 0.25),
            continuation_out=np.full(count, 0.25),
            value_table=np.full((slots + 1, count), 0.25),
        )
        for start in (
            kernel["states"][0],
            float(rng.uniform(kernel["states"][0], kernel["states"][-1])),
            kernel["states"][-1],
        ):
            replay.call(
                f"{name}, from {start!r}",
                **{k: v for k, v in given.items() if k not in ("value_table",)},
                value_table=table,
                start_state_wh=float(start),
                trace=np.full((slots, tl.RP_COLUMNS), 0.25),
                candidates=np.full((slots, len(kernel["actions"])), 0.25),
            )
        if name == "plain":
            # ``value_table[slots, :] = continuation_values`` of numba: one value fills the
            # row, another length is a ValueError before anything is written.
            solve.call(
                "plain, a continuation of another length",
                **given,
                continuation_values=continuation[:3].copy(),
                values_out=np.full(count, 0.25),
                operating_out=np.full(count, 0.25),
                continuation_out=np.full(count, 0.25),
                value_table=np.full((slots + 1, count), 0.25),
            )
            solve.call(
                "plain, one state, a continuation of one value, a table of three columns",
                **{**given, "states": kernel["states"][:1].copy()},
                continuation_values=continuation[:1].copy(),
                values_out=np.full(1, 0.25),
                operating_out=np.full(1, 0.25),
                continuation_out=np.full(1, 0.25),
                value_table=np.full((slots + 1, 3), 0.25),
            )
            # A value table of three dimensions: the last row takes the continuation by the
            # broadcasting of numpy, each value of a slot fills its part.
            solve.call(
                "plain, a table of three dimensions",
                **given,
                continuation_values=continuation,
                values_out=np.full(count, 0.25),
                operating_out=np.full(count, 0.25),
                continuation_out=np.full(count, 0.25),
                value_table=np.full((slots + 1, count, 2), 0.25),
            )
            solve.call(
                "plain, one state, a continuation of one value, a table of three dimensions",
                **{**given, "states": kernel["states"][:1].copy()},
                continuation_values=continuation[:1].copy(),
                values_out=np.full(1, 0.25),
                operating_out=np.full(1, 0.25),
                continuation_out=np.full(1, 0.25),
                value_table=np.full((slots + 1, 1, 2), 0.25),
            )
            # No slot and no state: the continuation fills every row of the part (2, 3).
            solve.call(
                "plain, no slot, no state, a table (1, 2, 3)",
                **{
                    **given,
                    **{key: np.zeros(0) for key in ("prices", "loads", "pvs", "tariffs")},
                    "states": np.zeros(0),
                },
                continuation_values=np.array([0.0, 1.0, 2.0]),
                values_out=np.zeros(0),
                operating_out=np.zeros(0),
                continuation_out=np.zeros(0),
                value_table=np.full((1, 2, 3), 0.25),
            )
            for width in (2, 0):
                replay.call(
                    f"plain, candidates with a third dimension of {width}",
                    **given,
                    value_table=table,
                    start_state_wh=float(kernel["states"][2]),
                    trace=np.full((slots, tl.RP_COLUMNS), 0.25),
                    candidates=np.full((slots, len(kernel["actions"]), width), 0.25),
                )
            # numba compiles the nested kernel before the function runs: storage tables of
            # one dimension fail also without a slot, before the last row is written.
            for label, tables in (
                ("", given["s_tables"]),
                (", storage tables of one dimension", np.zeros(1)),
            ):
                empty = {**given, "prices": np.zeros(0), "s_tables": tables}
                solve.call(
                    f"plain, no slot{label}",
                    **empty,
                    continuation_values=continuation,
                    values_out=np.full(count, 0.25),
                    operating_out=np.full(count, 0.25),
                    continuation_out=np.full(count, 0.25),
                    value_table=np.full((1, count), 0.25),
                )
                replay.call(
                    f"plain, no slot{label}",
                    **empty,
                    value_table=table,
                    start_state_wh=float(kernel["states"][1]),
                    trace=np.full((0, tl.RP_COLUMNS), 0.25),
                    candidates=np.full((0, len(kernel["actions"])), 0.25),
                )
        if name == "market":
            exports = kernel["actions"][kernel["actions"][:, 3] > 0.0].copy()
            # No positive tariff; one of 0.0, where an export action is skipped as well.
            tariffs = -np.abs(given["tariffs"])
            tariffs[2] = 0.0
            negative = {**given, "tariffs": tariffs, "actions": exports}
            solve.call(
                "market, export actions only, no positive tariff",
                **negative,
                continuation_values=continuation,
                values_out=np.full(count, 0.25),
                operating_out=np.full(count, 0.25),
                continuation_out=np.full(count, 0.25),
                value_table=np.full((slots + 1, count), 0.25),
            )
            replay.call(
                "market, export actions only, no positive tariff",
                **negative,
                value_table=table,
                start_state_wh=float(kernel["states"][3]),
                trace=np.full((slots, tl.RP_COLUMNS), 0.25),
                candidates=np.full((slots, len(exports)), 0.25),
            )
    plan = Case(
        "objective/tailvalue/tail_plan",
        tail_plan,
        "tail_plan of the curves of the builds from energies below, inside and above the grid; "
        "the slots as columns (plan_columns: a list per string field, an array per number).",
    )
    for name in builds():
        for energy in (-500.0, 0.0, float(rng.uniform(0.0, 9000.0)), 1e9):
            plan.call(f"{name}, {energy!r} Wh", name, energy, 2.5)
    # Traces of other shapes: Python's errors where the compiled replay stays inside its
    # arrays (three columns or no tariffs read outside them there).
    for change in (
        "no action rows",
        "no actions",
        "actions of no dimension",
        "actions of one dimension",
        "actions of three dimensions",
        "flags of 1e20",
        # ``int()`` of the flags: toward zero, and Python's errors of NaN and infinity.
        "DC flags of -0.75",
        "DC flags of 2.25",
        "DC flags of nan",
        "DC flags of inf",
    ):
        plan.call(f"plain, 0.0 Wh, {change}", "plain", 0.0, 2.5, change)
    without = Case(
        "objective/tailvalue/tail_plan_of_curve",
        tail_plan_of_curve,
        "tail_plan of a curve without trace.",
    )
    without.call("no trace", 100.0)
    diagnostics = Case(
        "objective/tailvalue/tail_diagnostics",
        tail_diagnostics,
        "tail_diagnostics of the curves of the builds and of a curve without trace.",
    )
    diagnostics.call("no trace", None)
    for name in builds():
        diagnostics.call(name, name)
    for change in (
        "no action rows",
        "no actions",
        "actions of no dimension",
        "actions of one dimension",
        "actions of three dimensions",
        "three columns",
        "no tariffs",
        # ``actions[:, 3] > 0`` of parts of two values: an export in one element counts.
        "actions (2, 4, 2), the last element 1",
    ):
        diagnostics.call(f"plain, {change}", "plain", change)
    slot = Case(
        "objective/tailvalue/tail_plan_slot_model",
        tail_plan_slot_model,
        "TailPlanSlot from its required fields: the defaults of alternative_action and "
        "decision_margin_euro.",
    )
    required = {
        "slot": 3,
        "hour_from_start": 4.5,
        "action": "HOLD",
        "soc_start_percentage": 50.5,
        "soc_end_percentage": 51.5,
        "pv_wh": 1.0,
        "load_wh": 2.0,
        "grid_import_wh": 3.0,
        "grid_export_wh": 4.0,
        "battery_charge_wh": 5.0,
        "battery_discharge_wh": 6.0,
        "import_price_euro_per_kwh": 0.3,
        "feed_in_tariff_euro_per_kwh": 0.08,
        "slot_value_euro": -0.1,
        "remaining_value_euro": 1.1,
        "ac_charge_factor": 0.0,
        "dc_charge_allowed": 1,
        "discharge_allowed": 0,
        "battery_grid_export_factor": 0.0,
    }
    slot.call("defaults", required)
    model = Case(
        "objective/tailvalue/tail_diagnostics_model",
        tail_diagnostics_model,
        "TailDiagnostics(): its defaults.",
    )
    model.call("defaults")
    return [
        actions,
        names,
        arguments,
        build,
        solve,
        replay,
        plan,
        without,
        diagnostics,
        slot,
        model,
    ]
