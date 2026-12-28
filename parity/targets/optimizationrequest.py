"""Golden cases of ``akkudoktoreos.optimization.request.request``.

``PlanningRequest.resolve`` runs as it is, on a request object whose configuration, energy
management singleton, time grid, forecasts and resolvers are replaced by recorded inputs:

- the time grid and the forecasts are those of a setup of ``optimizationplanner`` (a problem
  of ``searchscenarios`` with its control and tail series);
- the electrical devices are the units of that problem, with the targets of its objective
  settings, a settings descriptor per battery (``discharge_rates``,
  ``adapter_supports_discharge_limit``, ``grid_export_rates``, ``pv_charge_switchable``,
  ``adapter_supports_pv_charge_limit`` as the validated model holds them), optionally a load
  margin per slot (``load_margin_wh``, the reserve of batteries with ``reserve_mode =
  "load_margin"``), own charge rates per battery (``charge_rates``, pooled as the device
  resolver pools them) and optionally the appliances of ``appliancescheduling`` descriptors,
  planned as the device resolver plans them;
- the thermal devices are those of ``optimizationplanner.thermal_inputs``, with optional
  comfort and protection prices per device, and the warnings of the thermal resolver;
- the configuration holds the recorded fields of ``optimization``, ``optimization.search``,
  ``devices.grid_connection`` and ``feedintariff``, and the reason that blocks planning.

The result holds the fields of the planning task: the problem's series, slot fraction, grid
limits and cycles; the search levels; the objective settings; the search space; the pinned
end slots, ids and warnings. With ``run`` the task is planned as well (the result of
``optimizationplanner._outcome``): configuration and forecasts to problem, plan, solution
and energy management plan.

``forecasts`` reads the four series of a request (``PlanningRequest._forecasts``) from a
prediction stand-in that holds each key as a series from the origin of the grid (``None`` for a
slot without a record); its update fails with ``update_error``. ``provider`` is
``feedintariff.provider`` of the configuration.
"""

import asyncio
import contextlib
import dataclasses
import functools
from types import SimpleNamespace
from typing import Any, Iterator, Optional
from unittest import mock

import numpy as np
import pandas as pd
from pydantic import TypeAdapter

from akkudoktoreos.devices import appliancescheduling as sch
from akkudoktoreos.devices.models.appliance import ApplianceParams
from akkudoktoreos.devices.settings.gridsettings import GridConnectionSettings
from akkudoktoreos.optimization import planner as pl
from akkudoktoreos.optimization.objective import ObjectiveSettings
from akkudoktoreos.optimization.optimization import TerminalValueMode
from akkudoktoreos.optimization.forecast import ForecastCoverageError
from akkudoktoreos.optimization.request import devices as rd
from akkudoktoreos.optimization.request import request as rq
from akkudoktoreos.optimization.request.devices import ElectricDevices
from akkudoktoreos.optimization.request.grid import TimeGrid
from akkudoktoreos.optimization.searchsettings import SearchCommonSettings, SearchEffort
from akkudoktoreos.optimization.solutionmodel import PlanningWarning
from parity.case import Case
from parity.targets import appliancescheduling as as_target
from parity.targets import datetimeutil as dtu_target
from parity.targets import optimizationplanner as op
from parity.targets import searchscenarios as ss
from parity.targets.datetimeutil import _dt, decode
from parity.targets.searchsearch import _scripted, _StepClock

PENALTIES = TypeAdapter(dict[str, float | int | str])

# The rates of a battery with the defaults of the settings model.
DEFAULT_BATTERY = {
    "discharge_rates": [round(j / 10, 10) for j in range(1, 11)],
    "adapter_supports_discharge_limit": False,
    "grid_export_rates": [0.25, 0.5, 0.75, 1.0],
    "pv_charge_switchable": False,
    "adapter_supports_pv_charge_limit": False,
}


def settings_desc(**fields: Any) -> dict[str, Any]:
    """The configuration fields of a request; the defaults of the settings models."""
    desc: dict[str, Any] = {
        "planning_block": None,
        "terminal_value_mode": "AUTO",
        "terminal_value_euro_per_kwh": 0.0,
        "terminal_value_window_hours": 24,
        "penalties": {
            "ev_soc_miss": 10,
            "ac_charge_break_even": 1.0,
            "battery_full_charge_miss": 10,
            "battery_reserve_miss": 10,
        },
        "effort": "NORMAL",
        "time_budget_seconds": None,
        "import_limit_w": None,
        "export_limit_w": None,
        "import_limit_penalty_eur_per_kwh": 10.0,
        "direct_marketing_enabled": False,
    }
    desc.update(fields)
    return desc


def _config(desc: dict[str, Any], grid: TimeGrid) -> Any:
    """A configuration stand-in with the validated values of the descriptor."""
    search = SearchCommonSettings(
        effort=SearchEffort(desc["effort"]), time_budget_seconds=desc["time_budget_seconds"]
    )
    limits = GridConnectionSettings(
        import_limit_w=desc["import_limit_w"],
        export_limit_w=desc["export_limit_w"],
        import_limit_penalty_eur_per_kwh=desc["import_limit_penalty_eur_per_kwh"],
    )
    optimization = SimpleNamespace(
        interval_sec=grid.interval_seconds,
        horizon_hours=0,
        tail_horizon_hours=0,
        measurement_max_age_seconds=600,
        terminal_value_mode=TerminalValueMode(desc["terminal_value_mode"]),
        terminal_value_euro_per_kwh=float(desc["terminal_value_euro_per_kwh"]),
        terminal_value_window_hours=int(desc["terminal_value_window_hours"]),
        penalties=PENALTIES.validate_python(desc["penalties"]),
        search=search,
    )
    block = desc["planning_block"]
    return SimpleNamespace(
        planning_block=lambda: block,
        validate_optimization_horizons=lambda: None,
        optimization=optimization,
        prediction=SimpleNamespace(hours=grid.prediction_hours),
        devices=SimpleNamespace(grid_connection=limits),
        feedintariff=SimpleNamespace(direct_marketing_enabled=desc["direct_marketing_enabled"]),
    )


def _planned(desc: dict[str, Any], grid: TimeGrid) -> sch.AppliancePlanInput:
    """An appliance planned as ``DeviceResolver._appliance`` plans it (first attempt)."""
    times = as_target._times(
        as_target._settings(desc["settings"]),
        grid.slot_duration_h,
        grid.control_slots,
        desc["completed_cycles"],
        desc["run_started"],
        False,
        False,
    )
    times.reported_starts = [decode(start) for start in desc["reported_starts"]]
    times.reported_ends = {start: end for start, end in desc["reported_ends"]}
    times.none_completed_until = desc["none_completed_until"]
    times.pin_run_in_progress(grid.start, grid.observation)
    return sch.plan_appliance(times, grid.start, allow_missing=desc["allow_missing"])


def _devices(
    setup: dict[str, Any], desc: dict[str, Any], grid: TimeGrid, objective: ObjectiveSettings
) -> ElectricDevices:
    """The electrical devices of a setup with the recorded battery settings and appliances."""
    problem = ss.problem(setup["problem"])
    batteries = list(problem.batteries)
    if desc.get("soc") is not None:
        batteries[0] = dataclasses.replace(batteries[0], initial_soc_pct=desc["soc"])
    if desc.get("charge_rates") is not None:
        batteries = [
            dataclasses.replace(unit, charge_rates=tuple(rates))
            for unit, rates in zip(batteries, desc["charge_rates"], strict=True)
        ]
    appliances = list(problem.appliances)
    appliance_ids = op.ids("dishwasher", len(appliances))
    inputs: list[sch.AppliancePlanInput] = []
    if desc["appliances"] is not None:
        inputs = [_planned(item, grid) for item in desc["appliances"]]
        appliance_ids = [item["settings"]["device_id"] for item in desc["appliances"]]
        appliances = [
            ApplianceParams(
                run_energy_wh=tuple(float(v) for v in planned.model.run_energy_wh),
                pinned_load_wh=(
                    tuple(float(v) for v in planned.model.pinned_load)
                    if planned.model.run_in_progress
                    else None
                ),
            )
            for planned in inputs
        ]
    battery_settings: list[Any] = [SimpleNamespace(**item) for item in desc["battery_settings"]]
    return ElectricDevices(
        batteries=batteries,
        battery_ids=op.ids("battery", len(batteries)),
        vehicles=list(problem.vehicles),
        vehicle_ids=op.ids("ev", len(problem.vehicles)),
        inverters=list(problem.inverters),
        inverter_ids=op.ids("inverter", len(problem.inverters)),
        appliances=appliances,
        appliance_inputs=inputs,
        appliance_ids=appliance_ids,
        vehicle_targets=list(objective.vehicle_targets),
        full_charge_targets=list(objective.full_charge_targets),
        reserve_targets=list(objective.reserve_targets),
        battery_settings=battery_settings,
        load_margin_wh=list(desc.get("load_margin_wh") or []),
        charge_rates=rd.pooled_charge_rates(batteries),
        warnings=[PlanningWarning(**item) for item in desc["warnings"]],
    )


@contextlib.contextmanager
def _resolvers(
    grid: TimeGrid, devices: ElectricDevices, thermal: Any, warnings: Any
) -> Iterator[None]:
    """The time grid, the EMS and both resolvers of ``resolve`` as recorded."""

    class Devices:
        def __init__(self, *args: Any, **kwargs: Any) -> None:
            pass

        async def resolve(self) -> ElectricDevices:
            return devices

    class Thermal:
        def __init__(self, *args: Any, **kwargs: Any) -> None:
            pass

        async def resolve_available(self) -> Any:
            return list(thermal), list(warnings)

    ems = SimpleNamespace(start_datetime=grid.start, observation_datetime=grid.observation)
    with (
        mock.patch.object(rq, "get_ems", lambda: ems),
        mock.patch.object(rq, "build_time_grid", lambda **kwargs: grid),
        mock.patch.object(rq, "DeviceResolver", Devices),
        mock.patch.object(rq, "ThermalResolver", Thermal),
    ):
        yield


def _changed_forecasts(forecasts: Any, changes: dict[str, Any]) -> Any:
    """The forecasts with a series cut short or a NaN in one slot."""
    values = {
        name: np.array(getattr(forecasts, name), dtype=float)
        for name in ("pv_wh", "load_wh", "price_per_wh", "tariff_per_wh")
    }
    if changes.get("truncate") is not None:
        name, length = changes["truncate"]
        values[name] = values[name][:length]
    if changes.get("nan") is not None:
        name, slot = changes["nan"]
        values[name][slot] = np.nan
    return dataclasses.replace(forecasts, **values)


def _floats(values: Any) -> list[float]:
    return [float(value) for value in values]


def _task_value(task: Any) -> dict[str, Any]:
    """The recorded form of a planning task."""
    problem = task.problem
    terminal = task.objective.terminal_value
    objective = task.objective

    def optional(values: Any) -> Optional[list[float]]:
        return None if values is None else _floats(values)

    return {
        "problem": {
            "slot_duration_h": problem.slot_duration_h,
            "pv_wh": _floats(problem.pv_wh),
            "load_wh": _floats(problem.load_wh),
            "import_price_per_wh": _floats(problem.import_price_per_wh),
            "feed_in_tariff_per_wh": _floats(problem.feed_in_tariff_per_wh),
            "first_slot_fraction": problem.first_slot_fraction,
            "direct_marketing": problem.direct_marketing,
            "grid": [problem.grid.import_limit_w, problem.grid.export_limit_w],
            "appliance_cycles": [int(n) for n in problem.appliance_cycles],
            "tail_pv_wh": _floats(problem.tail_pv_wh),
            "tail_load_wh": _floats(problem.tail_load_wh),
            "tail_import_price_per_wh": _floats(problem.tail_import_price_per_wh),
            "tail_feed_in_tariff_per_wh": _floats(problem.tail_feed_in_tariff_per_wh),
            "devices": [
                len(problem.batteries),
                len(problem.vehicles),
                len(problem.inverters),
                len(problem.appliances),
                len(problem.thermal),
            ],
            "initial_soc": [unit.initial_soc_pct for unit in problem.batteries],
            "load_margin_wh": _floats(problem.load_margin_wh),
        },
        "search": {
            "battery_discharge_levels": [_floats(v) for v in task.search.battery_discharge_levels],
            "battery_export_levels": [_floats(v) for v in task.search.battery_export_levels],
            "battery_pv_switchable": [bool(v) for v in task.search.battery_pv_switchable],
            "battery_pv_limitable": [bool(v) for v in task.search.battery_pv_limitable],
            "dp_transitions": task.search.dp_transitions,
            "max_passes": task.search.max_passes,
            "time_budget_s": task.search.time_budget_s,
        },
        "objective": {
            "mode": terminal.mode,
            "fixed_price_per_wh": terminal.fixed_price_per_wh,
            "lookahead": terminal.lookahead,
            "window_slots": terminal.window_slots,
            "tail_charge_rates": _floats(terminal.tail_charge_rates),
            "tail_discharge_limit": terminal.tail_discharge_limit,
            "tail_export_rates": _floats(terminal.tail_export_rates),
            "tail_pv_charge_switchable": terminal.tail_pv_charge_switchable,
            "appliance_estimate_window_wh": optional(terminal.appliance_estimate_window_wh),
            "appliance_estimate_tail_wh": optional(terminal.appliance_estimate_tail_wh),
            "penalties": [
                objective.vehicle_miss_eur_per_pct,
                objective.full_charge_miss_eur_per_pct,
                objective.reserve_miss_eur_per_pct_h,
                objective.ac_break_even_factor,
                objective.import_limit_eur_per_kwh,
            ],
            "thermal": [
                objective.thermal.comfort_eur_per_kh,
                objective.thermal.protection_eur_per_kh,
                objective.thermal.terminal_scale,
            ],
            "targets": [
                len(objective.vehicle_targets),
                len(objective.full_charge_targets),
                len(objective.reserve_targets),
            ],
        },
        "space": [
            [
                [[int(s) for s in starts] for starts in item.allowed_starts],
                int(item.min_gap_slots),
                None if item.first_gap_slots is None else int(item.first_gap_slots),
            ]
            for item in task.space.appliances
        ],
        "pinned": [int(slot) for slot in task.appliance_pinned_end_slots],
        "ids": [
            list(task.battery_ids),
            list(task.vehicle_ids),
            list(task.inverter_ids),
            list(task.appliance_ids),
        ],
        "warnings": [warning.model_dump(mode="json") for warning in task.warnings],
    }


def planning_task(
    ctx: dict[str, Any],
    setup: dict[str, Any],
    grid: dict[str, Any],
    devices: dict[str, Any],
    thermal: list[dict[str, Any]],
    thermal_warnings: list[dict[str, Any]],
    settings: dict[str, Any],
    run: bool,
) -> dict[str, Any]:
    """``PlanningRequest.resolve`` of recorded inputs, with ``run`` planned as well."""
    with dtu_target._context(ctx), op._counted_uuids(), _scripted(_StepClock(*op.CLOCK), []):
        base = op.make_task(setup, grid, None, thermal)
        infos = [
            dataclasses.replace(
                info,
                comfort_eur_per_kh=spec.get("comfort_eur_per_kh", info.comfort_eur_per_kh),
                protection_eur_per_kh=spec.get("protection_eur_per_kh", info.protection_eur_per_kh),
            )
            for info, spec in zip(base.thermal, thermal)
        ]
        objective = (
            ss.objective_settings(setup["problem"], setup["objective"]) or ObjectiveSettings()
        )
        electric = _devices(setup, devices, base.grid, objective)
        forecasts = _changed_forecasts(base.forecasts, devices)
        request: Any = SimpleNamespace(
            config=_config(settings, base.grid),
            soc={},
            vehicle_available={},
            heat_source_blocks={},
            absences=[],
        )

        forecast_warnings = [
            PlanningWarning(**item) for item in devices.get("forecast_warnings") or []
        ]

        async def read(grid: TimeGrid, *, predictions_updated: bool = False) -> Any:
            return forecasts, forecast_warnings

        request._forecasts = read
        for name in ("_problem", "_search", "_objective"):
            setattr(request, name, functools.partial(getattr(rq.PlanningRequest, name), request))
        warnings = [PlanningWarning(**item) for item in thermal_warnings]
        with _resolvers(base.grid, electric, infos, warnings):
            task = asyncio.run(rq.PlanningRequest.resolve(request))
        result = _task_value(task)
        if run:
            result["outcome"] = op._outcome(pl.run_planning(task, None, [], 1800))
        return result


class _Prediction:
    """A prediction stand-in: each key a series from the origin of the grid."""

    def __init__(
        self,
        series: dict[str, list[Optional[float]]],
        grid: TimeGrid,
        error: Optional[str] = None,
    ) -> None:
        self.series = series
        self.grid = grid
        self.error = error
        self.updates = 0

    async def update_data(self) -> None:
        self.updates += 1
        if self.error is not None:
            raise RuntimeError(self.error)

    async def key_to_raw_series(self, key: str, **kwargs: Any) -> pd.Series:
        values = self.series[key]
        index = pd.date_range(
            self.grid.origin, periods=len(values), freq=f"{self.grid.interval_seconds}s"
        )
        held = [slot for slot, value in enumerate(values) if value is not None]
        return pd.Series([values[slot] for slot in held], index=index[held], dtype=float)


def forecasts(
    ctx: dict[str, Any],
    grid: dict[str, Any],
    series: dict[str, list[Optional[float]]],
    supplied: dict[str, Optional[list[float]]],
    predictions_updated: bool,
    update_error: Optional[str],
    provider: Optional[str],
) -> dict[str, Any]:
    """``PlanningRequest._forecasts`` of a request with ``supplied`` runtime series."""
    with dtu_target._context(ctx):
        time_grid = op.make_grid(grid)
        prediction = _Prediction(series, time_grid, update_error)
        request: Any = SimpleNamespace(
            prediction=prediction,
            forecasts=rq.RuntimeForecasts(**supplied),
            config=SimpleNamespace(feedintariff=SimpleNamespace(provider=provider)),
        )
        try:
            read, warnings = asyncio.run(
                rq.PlanningRequest._forecasts(
                    request, time_grid, predictions_updated=predictions_updated
                )
            )
        except ForecastCoverageError as error:
            return {
                "error": [type(error).__name__, str(error)],
                "control": vars(error.coverage.control),
                "updates": prediction.updates,
            }
        return {
            "pv_wh": _floats(read.pv_wh),
            "load_wh": _floats(read.load_wh),
            "price_per_wh": _floats(read.price_per_wh),
            "tariff_per_wh": _floats(read.tariff_per_wh),
            "control_slots": read.control_slots,
            "tail_limited_by": list(read.tail_limited_by),
            "updates": prediction.updates,
            "warnings": [warning.model_dump(mode="json") for warning in warnings],
        }


def pooled_charge_rates(powers_w: list[float], rates: list[list[float]]) -> list[float]:
    """``pooled_charge_rates`` of batteries with these charge powers and charge rates."""
    unit = ss.problem("small").batteries[0]
    batteries = [
        dataclasses.replace(unit, max_charge_power_w=power, charge_rates=tuple(own))
        for power, own in zip(powers_w, rates, strict=True)
    ]
    return list(rd.pooled_charge_rates(batteries))


def record() -> list[Case]:
    """Record the cases of the planning request."""
    dtu_target._check_versions()
    with dtu_target._bundled_zone_data(), dtu_target._frozen_clock():
        return _cases()


def _batteries(problem: str, **changes: Any) -> list[dict[str, Any]]:
    count = len(ss.problem(problem).batteries)
    return [{**DEFAULT_BATTERY, **changes} for _ in range(count)]


def _devices_desc(problem: str, **fields: Any) -> dict[str, Any]:
    desc: dict[str, Any] = {
        "battery_settings": _batteries(problem),
        "appliances": None,
        "warnings": [],
        "soc": None,
        "truncate": None,
        "nan": None,
        "load_margin_wh": None,
        "charge_rates": None,
        "forecast_warnings": [],
    }
    desc.update(fields)
    return desc


def _cases() -> list[Case]:
    tasks = Case(
        "optimization/request/planning_task",
        planning_task,
        "PlanningRequest.resolve on the setups of the search (no device, one or several "
        "batteries and vehicles, an absent vehicle, heat pumps, 15-minute and hourly slots, a "
        "tail), the run inside slot 0 and on its start; the terminal value modes and windows, "
        "penalties as int, float and text (one that is no number), the efforts and a time "
        "budget, grid limits and direct marketing, the discharge and export levels of the "
        "batteries, appliances (once, daily, with deadline and gap, one that does not fit), "
        "thermal prices, a blocked planning, short forecasts and a gap, a SoC above its "
        "limit; planned end to end for small, many, heated and house. Batteries whose adapter "
        "applies a PV charge limit (planned on the setups with a feed-in limit: the limits in "
        "the instructions and the solution), discharge ceilings below 1 (the discharge limit "
        "of the tail), a load margin of a reserve (also of a wrong length), charge rates of "
        "their own per battery, warnings of the forecasts, an appliance with a run in "
        "progress and one started in slot 0 (the periods of its instructions).",
    )
    start = _dt((2026, 9, 16, 10, 0, 0), op.BERLIN)
    inside = _dt((2026, 9, 16, 10, 20, 30), op.BERLIN)
    quarter_start = _dt((2026, 9, 16, 10, 15, 0), op.BERLIN)

    def call(
        label: str,
        problem: str,
        objective: str,
        *,
        observed: Any = inside,
        settings: Optional[dict[str, Any]] = None,
        devices: Optional[dict[str, Any]] = None,
        thermal: Optional[list[dict[str, Any]]] = None,
        thermal_warnings: Optional[list[dict[str, Any]]] = None,
        run: bool = False,
        tail_hours: int = 0,
    ) -> None:
        built = ss.problem(problem)
        begin = start if built.slot_duration_h == 1.0 else quarter_start
        search = (
            "fewer"
            if run and built.slots * max(1, len(built.batteries) + len(built.vehicles)) > 100
            else None
        )
        tasks.call(
            label,
            op.CTX,
            op._setup(problem, objective, search),
            op.grid_fields(problem, begin, observed, tail_hours=tail_hours),
            devices or _devices_desc(problem),
            op.thermal_inputs(problem) if thermal is None else thermal,
            thermal_warnings or [],
            settings or settings_desc(),
            run,
        )

    for problem, objective in ss.SETUPS + (("many~away", "targets"), ("heated~blocked", "thermal")):
        call(f"{problem}: {objective}", problem, objective)
    call("small on the slot start", "small", "fixed", observed=start)
    call("quarter on the slot start", "quarter", "thermal", observed=quarter_start)

    # The configuration.
    for label, fields in (
        (
            "fixed terminal value",
            {"terminal_value_mode": "FIXED", "terminal_value_euro_per_kwh": 0.2},
        ),
        ("window of one hour", {"terminal_value_window_hours": 1}),
        ("window of two days", {"terminal_value_window_hours": 48}),
        (
            "penalties of every type",
            {
                "penalties": {
                    "ev_soc_miss": "12.5",
                    "battery_full_charge_miss": 7,
                    "battery_reserve_miss": 0.5,
                    "ac_charge_break_even": " 1_1.5 ",
                    "unused": "x",
                }
            },
        ),
        ("no penalties", {"penalties": {}}),
        ("a penalty that is no number", {"penalties": {"ev_soc_miss": "ten"}}),
        ("low effort", {"effort": "LOW"}),
        ("high effort and a budget", {"effort": "HIGH", "time_budget_seconds": 30.0}),
        ("grid limits", {"import_limit_w": 11000.0, "export_limit_w": 7000.0}),
        ("an import penalty", {"import_limit_w": 4000.0, "import_limit_penalty_eur_per_kwh": 0.0}),
        ("direct marketing", {"direct_marketing_enabled": True}),
        (
            "direct marketing, no export",
            {"direct_marketing_enabled": True, "export_limit_w": 0.001},
        ),
        ("planning blocked", {"planning_block": "The configuration file could not be migrated."}),
    ):
        call(label, "many", "targets", settings=settings_desc(**fields))
    call(
        "direct marketing on the tail",
        "house+tail",
        "lookahead",
        settings=settings_desc(direct_marketing_enabled=True),
    )

    # The levels of the batteries.
    many = ss.problem("many")
    for label, rates in (
        ("staged discharge", [dict(adapter_supports_discharge_limit=True)]),
        ("on/off discharge", [dict(adapter_supports_discharge_limit=True, discharge_rates=[])]),
        (
            "own discharge levels",
            [dict(adapter_supports_discharge_limit=True, discharge_rates=[0.2, 0.6, 1.0])],
        ),
        ("no export", [dict(grid_export_rates=[])]),
        (
            "export levels of each battery",
            [
                dict(grid_export_rates=[0.5, 1.0], pv_charge_switchable=True),
                dict(grid_export_rates=[0.25, 0.5, 0.75, 1.0], pv_charge_switchable=True),
            ],
        ),
        (
            "shared levels of two batteries",
            [
                dict(grid_export_rates=[0.5, 1.0], pv_charge_switchable=True),
                dict(grid_export_rates=[0.25, 0.5], pv_charge_switchable=False),
            ],
        ),
    ):
        batteries = [
            {**DEFAULT_BATTERY, **rates[min(index, len(rates) - 1)]}
            for index in range(len(many.batteries))
        ]
        for marketing in (False, True):
            call(
                f"{label}{', direct marketing' if marketing else ''}",
                "many",
                "targets",
                devices=_devices_desc("many", battery_settings=batteries),
                settings=settings_desc(direct_marketing_enabled=marketing),
            )

    # Appliances.
    once = as_target._appliance_settings("washer")
    daily = as_target._appliance_settings(
        "dishwasher",
        schedule_mode="DAILY",
        num_cycles=2,
        min_cycle_gap_h=2,
        duration_h=2,
        consumption_wh=1500,
    )
    deadline = as_target._appliance_settings(
        "dryer",
        deadline_datetime=_dt((2026, 9, 16, 16, 0, 0), op.BERLIN),
        duration_h=2,
    )
    too_long = as_target._appliance_settings(
        "oven",
        deadline_datetime=_dt((2026, 9, 16, 11, 0, 0), op.BERLIN),
        duration_h=3,
        deadline_policy="STRICT",
    )
    for label, items in (
        ("one appliance", [as_target._appliance(once)]),
        ("a daily appliance", [as_target._appliance(daily)]),
        (
            "appliances with a deadline and one that does not fit",
            [
                as_target._appliance(once),
                as_target._appliance(deadline),
                as_target._appliance(too_long),
            ],
        ),
        ("a daily appliance with a cycle done", [as_target._appliance(daily, completed_cycles=1)]),
    ):
        for problem, objective in (
            ("house+tail", "lookahead"),
            ("many", "targets"),
            ("flat", "default"),
        ):
            call(
                f"{label} ({problem})",
                problem,
                objective,
                devices=_devices_desc(problem, appliances=items),
            )
    call(
        "a daily appliance, fixed terminal value",
        "house+tail",
        "lookahead",
        devices=_devices_desc("house+tail", appliances=[as_target._appliance(daily)]),
        settings=settings_desc(terminal_value_mode="FIXED"),
    )
    call(
        "a daily appliance, requested tail",
        "small",
        "fixed",
        devices=_devices_desc("small", appliances=[as_target._appliance(daily)]),
        tail_hours=12,
    )

    # Thermal devices and warnings.
    heated = op.thermal_inputs("heated")
    priced = [
        {**spec, "comfort_eur_per_kh": 0.05 + 0.1 * number, "protection_eur_per_kh": 2.0 - number}
        for number, spec in enumerate(heated)
    ]
    call("thermal prices", "heated", "thermal", thermal=priced)
    call(
        "warnings of the devices and the thermal resolver",
        "heated",
        "thermal",
        devices=_devices_desc(
            "heated",
            warnings=[
                {"code": "battery_soc_missing", "message": "assumed 0 %", "devices": ["battery1"]}
            ],
        ),
        thermal_warnings=[
            {"code": "thermal_not_planned", "message": "left out", "devices": ["heatpump9"]}
        ],
    )

    # Inputs the problem refuses.
    call("a SoC above its limit", "small", "fixed", devices=_devices_desc("small", soc=120.0))
    call("a SoC below 0", "small", "fixed", devices=_devices_desc("small", soc=-5.0))
    call("short PV", "small", "fixed", devices=_devices_desc("small", truncate=["pv_wh", 3]))
    call(
        "a gap in the prices",
        "small",
        "fixed",
        devices=_devices_desc("small", nan=["price_per_wh", 2]),
    )
    call(
        "no forecast at all, run inside slot 0",
        "small",
        "fixed",
        devices=_devices_desc("small", truncate=["load_wh", 0]),
    )

    # End to end.
    for problem, objective in (
        ("small", "fixed"),
        ("many", "targets"),
        ("heated", "thermal"),
        ("house", "none"),
    ):
        call(
            f"{problem} planned",
            problem,
            objective,
            devices=_devices_desc(
                problem,
                appliances=[as_target._appliance(once)] if ss.problem(problem).appliances else None,
            ),
            run=True,
        )
    call(
        "house+tail with appliances planned",
        "house+tail",
        "lookahead",
        devices=_devices_desc(
            "house+tail", appliances=[as_target._appliance(once), as_target._appliance(daily)]
        ),
        run=True,
    )

    # Batteries whose adapter applies a PV charge limit, on the setups with a feed-in limit.
    for problem, objective in ss.LIMIT_SETUPS:
        count = len(ss.problem(problem).batteries)
        for label, flags in (
            ("every battery limits its PV charge", [True] * count),
            ("the last battery limits its PV charge", [False] * (count - 1) + [True]),
            ("no battery limits its PV charge", [False] * count),
        ):
            if label.startswith("the last") and problem != "many~curtail":
                continue
            if label.startswith("no ") and problem != "small~curtail":
                continue
            batteries = [
                {
                    **DEFAULT_BATTERY,
                    "adapter_supports_pv_charge_limit": flag,
                    "pv_charge_switchable": index % 2 == 1,
                }
                for index, flag in enumerate(flags)
            ]
            call(
                f"{problem}: {label}, planned",
                problem,
                objective,
                devices=_devices_desc(
                    problem,
                    battery_settings=batteries,
                    appliances=(
                        [as_target._appliance(once)] if ss.problem(problem).appliances else None
                    ),
                ),
                settings=settings_desc(export_limit_w=ss.problem(problem).grid.export_limit_w),
                run=True,
            )
    # Discharge ceilings: the tail discharges the pool at the highest ceiling of each battery.
    for label, rates in (
        ("ceilings below 1", [[0.2, 0.6]]),
        ("ceilings of each battery", [[0.5], [0.25, 1.0], [0.1, 0.3]]),
    ):
        batteries = [
            {
                **DEFAULT_BATTERY,
                "adapter_supports_discharge_limit": True,
                "discharge_rates": rates[min(index, len(rates) - 1)],
            }
            for index in range(len(many.batteries))
        ]
        call(
            f"discharge {label}",
            "many",
            "targets",
            devices=_devices_desc("many", battery_settings=batteries),
        )
    # The reserve as a margin on the load.
    for problem, objective, observed in (
        ("small", "fixed", inside),
        ("small", "fixed", start),
        ("many", "targets", inside),
    ):
        slots = ss.problem(problem).slots
        margin = [
            float(50 * (slot % 5 == 3)) + (25.0 if slot == 0 else 0.0) for slot in range(slots)
        ]
        where = "inside slot 0" if observed is inside else "on the slot start"
        call(
            f"{problem}: load margin, {where}",
            problem,
            objective,
            observed=observed,
            devices=_devices_desc(problem, load_margin_wh=margin),
            run=problem == "small" and observed is inside,
        )
    call(
        "a load margin of another length",
        "small",
        "fixed",
        devices=_devices_desc("small", load_margin_wh=[10.0, 20.0, 30.0]),
    )
    call(
        "a negative load margin",
        "small",
        "fixed",
        devices=_devices_desc(
            "small", load_margin_wh=[-1.0] + [0.0] * (ss.problem("small").slots - 1)
        ),
    )
    # Charge rates of each battery.
    count = len(many.batteries)
    for label, own in (
        ("the same charge rates", [[0.0, 0.5, 1.0]] * count),
        ("charge rates of their own", [[0.0, 1.0], [0.0, 0.25, 0.5], [0.4]]),
        ("one battery without grid charging", [[0.0], [0.0, 1.0], [0.0, 0.5, 1.0]]),
        ("no battery with grid charging", [[0.0]] * count),
    ):
        rates = [own[min(index, len(own) - 1)] for index in range(count)]
        call(
            f"{label}",
            "many",
            "targets",
            devices=_devices_desc("many", charge_rates=rates),
        )
    call(
        "warnings of the forecasts, the devices and the thermal resolver",
        "heated",
        "thermal",
        devices=_devices_desc(
            "heated",
            warnings=[
                {"code": "battery_soc_missing", "message": "assumed 0 %", "devices": ["battery1"]}
            ],
            forecast_warnings=[
                {
                    "code": "prediction_update_failed",
                    "message": "The predictions could not be updated; planned with the data "
                    "held. boom",
                    "devices": [],
                }
            ],
        ),
        thermal_warnings=[
            {"code": "thermal_not_planned", "message": "left out", "devices": ["heatpump9"]}
        ],
    )
    # The periods of the instructions of appliances.
    running = as_target._appliance(
        as_target._appliance_settings("washer", duration_h=3),
        run_started=_dt((2026, 9, 16, 9, 10, 0), op.BERLIN),
    )
    for label, items, observed in (
        ("a run in progress", [running], inside),
        ("a run in progress and a daily appliance", [running, as_target._appliance(daily)], inside),
        (
            "appliances on the slot start",
            [as_target._appliance(once), as_target._appliance(daily)],
            start,
        ),
    ):
        for problem, objective in (("house+tail", "lookahead"), ("flat", "default")):
            if problem == "flat" and label != "a run in progress":
                continue
            call(
                f"{label} ({problem}), planned",
                problem,
                objective,
                observed=observed,
                devices=_devices_desc(problem, appliances=items),
                run=True,
            )

    series = Case(
        "optimization/request/forecasts",
        forecasts,
        "PlanningRequest._forecasts: the four series read from the prediction, supplied by the "
        "request, or both; series too short for the tail; predictions the energy management "
        "has updated (no update), an update that fails (a warning, planned with the data "
        "held; with an empty message the class of the error; of several lines the first), "
        "no update where every series is supplied; without a feed-in tariff provider a "
        "feed-in tariff of 0 where the prediction holds no value, with a provider or a "
        "supplied series the gap stays (and stops the planning in the control horizon).",
    )
    grid = op.grid_fields("small", start, inside, tail_hours=12)
    slots = 48
    read = {
        "pvforecast_ac_power": [float(1000 * (slot % 12)) for slot in range(slots)],
        "loadforecast_power_w": [float(400 + 10 * slot) for slot in range(slots)],
        "elecprice_marketprice_wh": [0.0003 + 0.00001 * slot for slot in range(slots)],
        "feed_in_tariff_wh": [0.00008] * slots,
    }
    none: dict[str, Optional[list[float]]] = {
        "pv_forecast_wh": None,
        "total_load": None,
        "electricity_price_per_wh": None,
        "feed_in_tariff_per_wh": None,
    }
    supplied_all = {
        "pv_forecast_wh": [500.0] * 40,
        "total_load": [300.0] * 40,
        "electricity_price_per_wh": [0.0003] * 40,
        "feed_in_tariff_per_wh": [0.0001] * 40,
    }
    series.call("read", op.CTX, grid, read, none, False, None, "FeedInTariffFixed")
    series.call("supplied", op.CTX, grid, read, supplied_all, False, None, "FeedInTariffFixed")
    series.call(
        "supplied PV only",
        op.CTX,
        grid,
        read,
        {**none, "pv_forecast_wh": [10.0] * 30},
        False,
        None,
        "FeedInTariffFixed",
    )
    short = {**read, "feed_in_tariff_wh": [0.00008] * 30}
    series.call("short tariffs", op.CTX, grid, short, none, False, None, "FeedInTariffFixed")
    series.call("predictions updated", op.CTX, grid, read, none, True, None, "FeedInTariffFixed")
    series.call(
        "predictions updated, update would fail",
        op.CTX,
        grid,
        read,
        none,
        True,
        "boom",
        "FeedInTariffFixed",
    )
    for label, error in (
        ("update fails", "provider down"),
        ("update fails without a message", ""),
        ("update fails with several lines", "first line\nsecond line\r\nthird"),
    ):
        series.call(label, op.CTX, grid, read, none, False, error, "FeedInTariffFixed")
    series.call(
        "update would fail, every series supplied",
        op.CTX,
        grid,
        read,
        supplied_all,
        False,
        "boom",
        "FeedInTariffFixed",
    )
    # A feed-in tariff with gaps: slots 3 and 30 to the end hold no value.
    gaps: dict[str, list[Optional[float]]] = dict(read)
    gaps["feed_in_tariff_wh"] = [
        None if slot == 3 or slot >= 30 else 0.00008 for slot in range(slots)
    ]
    empty: dict[str, list[Optional[float]]] = {**read, "feed_in_tariff_wh": []}
    for label, held in (("tariff with gaps", gaps), ("no tariff at all", empty)):
        for provider in (None, "FeedInTariffFixed"):
            series.call(
                f"{label}, provider {provider}", op.CTX, grid, held, none, False, None, provider
            )
    series.call(
        "supplied tariff with a gap, no provider",
        op.CTX,
        grid,
        read,
        {**none, "feed_in_tariff_per_wh": [0.0001] * 12 + [float("nan")] + [0.0001] * 27},
        False,
        None,
        None,
    )
    series.call("complete tariff, no provider", op.CTX, grid, read, none, False, None, None)

    pooled = Case(
        "optimization/request/pooled_charge_rates",
        pooled_charge_rates,
        "pooled_charge_rates of batteries: the same levels, levels of their own (each battery "
        "at its highest level up to the common one), a battery without grid charging, a "
        "minimum charge power that leaves no level, no charge power at all, no battery.",
    )
    for label, powers, own in (
        ("one battery", [5000.0], [[0.0, 0.5, 1.0]]),
        ("the same levels", [5000.0, 3000.0], [[0.0, 0.5, 1.0], [1.0, 0.5]]),
        ("no positive level and one", [5000.0, 5000.0], [[0.0], [0.0, 1.0]]),
        ("levels of their own", [5000.0, 3000.0], [[0.0, 0.25, 1.0], [0.0, 0.5]]),
        ("three batteries", [4000.0, 2500.0, 1500.0], [[0.3, 0.6], [1.0], [0.1, 0.2, 0.9]]),
        ("no battery charges", [5000.0, 3000.0], [[0.0], []]),
        ("no charge power", [0.0, 0.0], [[0.5], [1.0]]),
        ("one without charge power", [0.0, 4000.0], [[0.5], [1.0]]),
        ("no battery", [], []),
        ("equal pooled levels", [1000.0, 1000.0], [[0.5, 1.0], [0.5]]),
    ):
        pooled.call(label, powers, own)
    return [tasks, series, pooled]
