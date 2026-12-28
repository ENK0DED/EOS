"""Golden cases of ``akkudoktoreos.devices.appliancescheduling``.

The wrappers take the descriptors of ``parity.targets.datetimeutil`` (date-times, dates)
and of ``parity.targets.timewindow`` (windows) and run in the context of ``datetimeutil``.

A settings descriptor is the dict of the attributes of ``HomeApplianceCommonSettings`` that
the scheduling reads, as the model holds them: ``device_id``, ``schedule_mode``,
``earliest_start_datetime``, ``deadline_datetime``, ``deadline_policy``, ``num_cycles``,
``min_cycle_gap_h``, ``time_windows`` and ``cycle_time_windows`` (lists of windows, or
None), ``load_profile_power_w``, ``load_profile_interval_seconds``, ``duration_h`` and
``consumption_wh``. The wrappers build the model with ``model_construct``, so its
attributes are exactly these values; at recording time ``_checked`` validates the same
fields and refuses a descriptor whose validated attributes differ. An int beyond 64 bits
(a setting, a mask, a count of slots) is passed and recorded as ``{"kind": "bigint",
"text": ...}`` (``appliancehistory.py_int``).

``appliance_times`` builds one ``ApplianceTimes`` and runs a list of steps on it in their
order; ``household`` plans several appliances as the request layer does (reported runs,
run in progress pinned, ``plan_appliance``, ``daily_run_has_no_room``,
``deadline_missed``) and estimates the load of the daily ones beyond the horizon.
"""

import copy
import datetime
from typing import Any, Optional, Sequence

import numpy as np

from akkudoktoreos.config import configabc
from akkudoktoreos.devices.appliancehistory import OpenOrders
from akkudoktoreos.devices import appliancescheduling as sch
from akkudoktoreos.devices.devicesabc import ConsumerDeadlinePolicy, ConsumerScheduleMode
from akkudoktoreos.devices.settings.homeappliancesettings import HomeApplianceCommonSettings
from parity.case import Case
from parity.logcapture import messages
from parity.targets import datetimeutil as dtu_target
from parity.targets.appliancehistory import int_of, py_int
from parity.targets import timewindow as tw_target
from parity.targets.datetimeutil import _ctx, _dt, _tz, decode, encode
from parity.targets.timewindow import _date, _dur, _time

SEED = 20270213
NAN = float("nan")
INF = float("inf")

SETTINGS_FIELDS = (
    "device_id",
    "schedule_mode",
    "earliest_start_datetime",
    "deadline_datetime",
    "deadline_policy",
    "num_cycles",
    "min_cycle_gap_h",
    "time_windows",
    "cycle_time_windows",
    "load_profile_power_w",
    "load_profile_interval_seconds",
    "duration_h",
    "consumption_wh",
)


def constants() -> dict[str, Any]:
    """Return the module constants of ``appliancescheduling``."""
    return {
        "STALE_RUN_FACTOR": sch.STALE_RUN_FACTOR,
        "START_GRACE_SECONDS": sch.START_GRACE_SECONDS,
    }


# ---------------------------------------------------------------- settings


def _settings_kwargs(desc: dict[str, Any]) -> dict[str, Any]:
    kwargs = {
        key: decode(int_of(desc[key]))
        for key in SETTINGS_FIELDS
        if key not in ("time_windows", "cycle_time_windows")
    }
    kwargs["schedule_mode"] = ConsumerScheduleMode(desc["schedule_mode"])
    kwargs["deadline_policy"] = ConsumerDeadlinePolicy(desc["deadline_policy"])
    shared = desc["time_windows"]
    kwargs["time_windows"] = (
        None
        if shared is None
        else configabc.TimeWindowSequence(windows=[tw_target._window(w) for w in shared])
    )
    cycles = desc["cycle_time_windows"]
    kwargs["cycle_time_windows"] = (
        None
        if cycles is None
        else configabc.CycleTimeWindowSequence(
            windows=[
                configabc.ValueTimeWindow(**{k: decode(v) for k, v in w.items()}) for w in cycles
            ]
        )
    )
    return kwargs


def _settings(desc: dict[str, Any]) -> HomeApplianceCommonSettings:
    """The settings model holding exactly the values of the descriptor."""
    return HomeApplianceCommonSettings.model_construct(**_settings_kwargs(desc))


def _checked(desc: dict[str, Any], ctx: dict[str, Any]) -> None:
    """Refuse a descriptor whose validated fields differ from what it holds.

    A descriptor with ``"unvalidated": True`` is one the validation refuses on purpose: it
    shows what the scheduling does with settings built without it. A computed field that
    raises (``effective_num_cycles`` of an infinite cycle value, which the validation
    accepts) must raise the same exception on both.
    """
    if desc.get("unvalidated"):
        return

    def read(settings: HomeApplianceCommonSettings, key: str) -> Any:
        try:
            return getattr(settings, key)
        except Exception as error:  # noqa: BLE001 - the exception is the value compared
            return {"raises": type(error).__name__, "message": str(error)}

    with dtu_target._context(ctx):
        built = _settings(desc)
        validated = HomeApplianceCommonSettings(**_settings_kwargs(desc))
        for key in (*SETTINGS_FIELDS, "effective_num_cycles"):
            mine, theirs = read(built, key), read(validated, key)
            if isinstance(mine, dict) or isinstance(theirs, dict):
                pass
            elif key in ("time_windows", "cycle_time_windows"):
                mine = None if mine is None else [tw_target._encode_window(w) for w in mine.windows]
                theirs = (
                    None
                    if theirs is None
                    else [tw_target._encode_window(w) for w in theirs.windows]
                )
            else:
                mine, theirs = encode(py_int(mine)), encode(py_int(theirs))
            if mine != theirs:
                raise ValueError(
                    f"settings {desc['device_id']}: {key} validates to {theirs}, not {mine}"
                )


# ---------------------------------------------------------------- encoding


def _run(run: sch.ApplianceRun) -> list[Any]:
    return [run.cycle, encode(run.date), list(run.allowed_starts), run.deadline_relaxed]


def _orders(orders: Any) -> Any:
    if orders is None:
        return None
    return {
        "num_orders": py_int(orders.num_orders),
        "left": py_int(orders.left),
        "touched": py_int(orders.touched),
        "safe": None if orders.safe is None else list(orders.safe),
    }


def _separation(separation: sch.RunSeparation) -> list[Any]:
    return [py_int(separation.slots), py_int(separation.after_now)]


def _plan(planned: sch.AppliancePlanInput) -> dict[str, Any]:
    return {
        "runs": [_run(run) for run in planned.runs],
        "separation": _separation(planned.separation),
        "missing_runs": py_int(planned.missing_runs),
        "strict_rule": planned.strict_rule,
        "open_orders": _orders(planned.open_orders),
    }


def _pinned(times: sch.ApplianceTimes) -> dict[str, Any]:
    return {
        "pinned_load": [float(v) for v in times.pinned_load],
        "pinned_end_slot": py_int(times.pinned_end_slot),
        "pinned_start_datetime": encode(times.pinned_start_datetime),
        "pinned_end_datetime": encode(times.pinned_end_datetime),
        "pinned_run_date": encode(times.pinned_run_date),
        "planning_time": encode(times.planning_time),
    }


def _fields(times: sch.ApplianceTimes) -> dict[str, Any]:
    return {
        "device_id": times.device_id,
        "slot_seconds": times.slot_seconds,
        "num_cycles": py_int(times.num_cycles),
        "completed_cycles": py_int(times.completed_cycles),
        "min_cycle_gap_h": py_int(times.min_cycle_gap_h),
        "run_energy_wh": [float(v) for v in times.run_energy_wh],
        "run_slots": times.run_slots,
        "run_power_w": list(times.run_power_w),
        "run_power_interval_seconds": times.run_power_interval_seconds,
        "run_duration_seconds": times.run_duration_seconds,
        "earliest_start_datetime": encode(times.earliest_start_datetime),
        "deadline_datetime": encode(times.deadline_datetime),
        "next_cycle_earliest_slot": py_int(times.next_cycle_earliest_slot()),
    }


# ---------------------------------------------------------------- wrappers


def resample_power_to_slot_energy(
    power_w: list[float], input_interval_seconds: float, slot_interval_seconds: float
) -> list[float]:
    """``resample_power_to_slot_energy``: the energy of each slot as a list."""
    out = sch.resample_power_to_slot_energy(power_w, input_interval_seconds, slot_interval_seconds)
    return [float(v) for v in out]


def windows_allow_run(
    ctx: dict[str, Any], windows: list[dict[str, Any]], start: Any, duration: Any, merge: bool
) -> Any:
    """``ApplianceTimes._windows_allow_run(windows, start, duration, merge=merge)``."""
    return dtu_target._call(
        ctx,
        lambda: sch.ApplianceTimes._windows_allow_run(
            [tw_target._window(w) for w in windows], decode(start), decode(duration), merge=merge
        ),
    )


def _times(
    settings: Any,
    slot_duration_h: float,
    total_slots: int,
    completed_cycles: Any,
    run_started: Any,
    ignore_deadline: bool,
    ignore_gap: bool,
) -> sch.ApplianceTimes:
    return sch.ApplianceTimes(
        settings,
        slot_duration_h,
        total_slots,
        completed_cycles=int_of(completed_cycles),
        run_started=decode(run_started),
        ignore_deadline=ignore_deadline,
        ignore_gap=ignore_gap,
    )


def _ints(values: Any) -> list[Any]:
    return [py_int(value) for value in sorted(values)]


def _step(times: sch.ApplianceTimes, step: list[Any]) -> Any:
    name, *args = step
    if name == "fields":
        return _fields(times)
    if name == "separation":
        separation = times.separation(decode(args[0]))
        return [_separation(separation), [py_int(separation.next_start(s)) for s in (0, 1, 5)]]
    if name == "report":
        times.reported_starts = [decode(start) for start in args[0]]
        times.reported_ends = {start: end for start, end in args[1]}
        times.none_completed_until = args[2]
        return None
    if name == "pin":
        times.pin_run_in_progress(decode(args[0]), decode(args[1]))
        return _pinned(times)
    if name == "slot_seconds":
        times.slot_seconds = args[0]
        return None
    if name == "order_mask":
        return py_int(times.order_mask(decode(args[0]), whole_run=args[1]))
    if name == "order_masks":
        return _ints(times.order_masks(decode(args[0])))
    if name == "open_orders":
        known, unknown, possible, left = times.open_orders(decode(args[0]))
        return [[_ints(masks) for masks in known], py_int(unknown), _ints(possible), py_int(left)]
    if name == "allowed":
        slots = times.allowed_start_slots(
            slot0=decode(args[0]),
            earliest_slot=int_of(args[1]),
            horizon_end_slot=args[2],
            cycle_index=args[3],
        )
        return [slots, times.deadline_relaxed]
    if name == "open_start":
        return times.open_start_slots(
            slot0=decode(args[0]),
            earliest_slot=int_of(args[1]),
            horizon_end_slot=args[2],
            cycle_index=args[3],
        )
    if name == "run_end":
        return encode(times.run_end_datetime(args[0], decode(args[1])))
    if name == "deadline_missed":
        return times.deadline_missed(args[0], decode(args[1]))
    if name == "completed_cycles_on":
        return py_int(times.completed_cycles_on(decode(args[0])))
    if name == "plan":
        slot0 = decode(args[0])
        planned = sch.plan_appliance(times, slot0, args[1], allow_missing=args[2], strict=args[3])
        return {**_plan(planned), "no_room": sch.daily_run_has_no_room(planned, slot0)}
    raise ValueError(f"unknown step {name}")


def appliance_times(
    ctx: dict[str, Any],
    settings: dict[str, Any],
    slot_duration_h: float,
    total_slots: int,
    completed_cycles: int,
    run_started: Any,
    ignore_deadline: bool,
    ignore_gap: bool,
    steps: list[list[Any]],
) -> Any:
    """``ApplianceTimes(...)`` and the result of each step in order (``plan`` comes last).

    The last element is a dict with the messages of all steps as ``log``.
    """

    def run() -> Any:
        times = _times(
            _settings(settings),
            slot_duration_h,
            total_slots,
            completed_cycles,
            run_started,
            ignore_deadline,
            ignore_gap,
        )
        with messages() as log:
            results = [_step(times, step) for step in steps]
        return [*results, {"log": log}]

    return dtu_target._call(ctx, run)


def household(
    ctx: dict[str, Any],
    appliances: list[dict[str, Any]],
    slot0: Any,
    observation: Any,
    slot_duration_h: float,
    total_slots: int,
    start_slot: int,
    tail_slots: int,
    strict: bool,
) -> Any:
    """Plan every appliance as the request layer does, then estimate the daily load.

    Each appliance is a dict of ``settings``, ``completed_cycles``, ``run_started``,
    ``reported_starts``, ``reported_ends`` (pairs), ``none_completed_until`` and
    ``allow_missing``. The result has the plan of each appliance, its pinned run, whether a
    daily one has no room and whether the first starts miss the deadline, and the
    estimates over the tail (``skip_planned_days`` False), over the horizon and the tail
    (True) and over the horizon (False). ``log`` has the messages.
    """

    def run() -> Any:
        origin, now = decode(slot0), decode(observation)
        plans = []
        out = []
        for appliance in appliances:
            times = _times(
                _settings(appliance["settings"]),
                slot_duration_h,
                total_slots,
                appliance["completed_cycles"],
                appliance["run_started"],
                False,
                False,
            )
            times.reported_starts = [decode(start) for start in appliance["reported_starts"]]
            times.reported_ends = {start: end for start, end in appliance["reported_ends"]}
            times.none_completed_until = appliance["none_completed_until"]
            times.pin_run_in_progress(origin, now)
            planned = sch.plan_appliance(
                times, origin, start_slot, allow_missing=appliance["allow_missing"], strict=strict
            )
            plans.append(planned)
            first_starts = [run.allowed_starts[0] for run in planned.runs]
            out.append(
                {
                    **_plan(planned),
                    **_pinned(times),
                    "no_room": sch.daily_run_has_no_room(planned, origin),
                    "deadline_missed": times.deadline_missed(first_starts, origin),
                }
            )
        tail = sch.estimate_daily_load(plans, origin, total_slots, total_slots + tail_slots)
        whole = sch.estimate_daily_load(
            plans, origin, 0, total_slots + tail_slots, skip_planned_days=True
        )
        horizon = sch.estimate_daily_load(plans, origin, 0, total_slots)
        return {
            "appliances": out,
            "tail": [float(v) for v in tail],
            "whole": [float(v) for v in whole],
            "horizon": [float(v) for v in horizon],
        }

    def logged() -> Any:
        with messages() as log:
            result = run()
        return {**result, "log": log}

    return dtu_target._call(ctx, logged)


def _run_of(desc: list[Any]) -> sch.ApplianceRun:
    """The ``ApplianceRun`` of ``[cycle, date, allowed starts, deadline relaxed]``."""
    cycle, date, starts, relaxed = desc
    return sch.ApplianceRun(
        int_of(cycle), decode(date), tuple(int_of(start) for start in starts), relaxed
    )


def _separation_of(desc: list[Any]) -> sch.RunSeparation:
    """The ``RunSeparation`` of ``[slots, after_now]``."""
    slots, after_now = desc
    return sch.RunSeparation(int_of(slots), int_of(after_now))


def _orders_of(desc: Optional[dict[str, Any]]) -> Optional[OpenOrders]:
    """The ``OpenOrders`` of the dict that ``_orders`` writes."""
    if desc is None:
        return None
    return OpenOrders(
        int_of(desc["num_orders"]),
        int_of(desc["left"]),
        touched=int_of(desc["touched"]),
        safe=desc["safe"],
    )


def fitting_order(runs: list[list[Any]], separation: list[Any], earliest: Any) -> Any:
    """``_fitting_order(runs, separation, earliest)`` of the decoded runs."""
    ordered = sch._fitting_order(
        [_run_of(run) for run in runs], _separation_of(separation), int_of(earliest)
    )
    return [_run(run) for run in ordered]


def choose_orders(
    runs: list[list[Any]],
    orders: dict[str, Any],
    separation: list[Any],
    planned: Any,
    earliest: Any,
) -> Any:
    """``_choose_orders(runs, orders, separation, planned=..., earliest=...)``."""
    open_orders = _orders_of(orders)
    if open_orders is None:
        raise ValueError("_choose_orders needs open orders")
    chosen = sch._choose_orders(
        [_run_of(run) for run in runs],
        open_orders,
        _separation_of(separation),
        planned=int_of(planned),
        earliest=int_of(earliest),
    )
    return [_run(run) for run in chosen]


def estimate_daily_load(
    ctx: dict[str, Any],
    plans: list[dict[str, Any]],
    slot0: Any,
    start_slot: Any,
    end_slot: Any,
    skip_planned_days: bool,
) -> Any:
    """``estimate_daily_load`` of plans a caller supplies.

    Each plan is an ``AppliancePlanInput`` of an ``ApplianceTimes`` of ``settings``,
    ``slot_duration_h``, ``total_slots`` and ``completed_cycles``, with its ``runs``,
    ``separation`` (``[slots, after_now]``), ``missing_runs``, ``strict_rule`` and ``open_orders``. A caller may
    set ``run_slots`` and ``run_energy_wh`` of the model afterwards (``fields``).
    """

    def model(plan: dict[str, Any]) -> sch.ApplianceTimes:
        times = _times(
            _settings(plan["settings"]),
            plan["slot_duration_h"],
            plan["total_slots"],
            plan["completed_cycles"],
            None,
            False,
            False,
        )
        fields = plan["fields"]
        if "run_slots" in fields:
            times.run_slots = fields["run_slots"]
        if "run_energy_wh" in fields:
            times.run_energy_wh = np.array(fields["run_energy_wh"], dtype=float)
        return times

    def run() -> Any:
        inputs = [
            sch.AppliancePlanInput(
                model=model(plan),
                runs=tuple(_run_of(item) for item in plan["runs"]),
                separation=_separation_of(plan["separation"]),
                missing_runs=int_of(plan["missing_runs"]),
                strict_rule=plan["strict_rule"],
                open_orders=_orders_of(plan["open_orders"]),
            )
            for plan in plans
        ]
        estimate = sch.estimate_daily_load(
            inputs,
            decode(slot0),
            int_of(start_slot),
            int_of(end_slot),
            skip_planned_days=skip_planned_days,
        )
        return [float(v) for v in estimate]

    return dtu_target._call(ctx, run)


# ---------------------------------------------------------------- inputs


def _call(case: Case, label: str, ctx: dict[str, Any], *args: Any) -> None:
    """Record a call of ``appliance_times`` or ``household`` once its settings validate."""
    if case.function is household:
        for appliance in args[0]:
            _checked(appliance["settings"], ctx)
    else:
        _checked(args[0], ctx)
    case.call(label, ctx, *args)


BERLIN = _tz("Europe/Berlin")
NEW_YORK = _tz("America/New_York")
LORD_HOWE = _tz("Australia/Lord_Howe")
UTC = _tz("UTC")


def _at(tz: Optional[dict[str, Any]], fields: tuple[int, ...], **extra: Any) -> dict[str, Any]:
    return _dt(fields, tz, **extra)


def _pyd(tz: Optional[dict[str, Any]], fields: tuple[int, ...]) -> dict[str, Any]:
    return _dt(fields, tz, "pydantic")


def _window(
    start: tuple[int, int], hours: float = 0, end: Optional[tuple[int, int]] = None, **extra: Any
) -> dict[str, Any]:
    window: dict[str, Any] = {"start_time": _time(start)}
    if hours:
        window["duration"] = _dur(minutes=round(hours * 60))
    if end is not None:
        window["end_time"] = _time(end)
    window.update(extra)
    return window


def _appliance_settings(device_id: str, **fields: Any) -> dict[str, Any]:
    desc: dict[str, Any] = {
        "device_id": device_id,
        "schedule_mode": "ONCE",
        "earliest_start_datetime": None,
        "deadline_datetime": None,
        "deadline_policy": "BEST_EFFORT",
        "num_cycles": 1,
        "min_cycle_gap_h": 0,
        "time_windows": None,
        "cycle_time_windows": None,
        "load_profile_power_w": None,
        "load_profile_interval_seconds": None,
        "duration_h": 3,
        "consumption_wh": 3000,
    }
    desc.update(fields)
    if desc["load_profile_power_w"] is not None and "duration_h" not in fields:
        desc["duration_h"] = None
        desc["consumption_wh"] = None
    return desc


DISHWASHER = _appliance_settings(
    "dishwasher",
    schedule_mode="DAILY",
    load_profile_power_w=[200.0, 2000.0, 1800.0, 100.0],
    load_profile_interval_seconds=900,
    cycle_time_windows=[
        _window((7, 0), 5, value=0.0),
        _window((17, 0), 5, value=1.0),
    ],
    min_cycle_gap_h=1,
)
WASHER = _appliance_settings(
    "washing_machine",
    time_windows=[_window((8, 0), 12)],
)
DRYER_NIGHT = _appliance_settings(
    "dryer",
    load_profile_power_w=[2500.0, 2500.0, 800.0],
    load_profile_interval_seconds=1200,
    time_windows=[_window((22, 0), 8)],
)
HEATER_DAILY = _appliance_settings(
    "water_heater",
    schedule_mode="DAILY",
    duration_h=2,
    consumption_wh=4000,
    num_cycles=2,
    min_cycle_gap_h=3,
)
POOL_PUMP = _appliance_settings(
    "pool_pump",
    schedule_mode="DAILY",
    load_profile_power_w=[750.0] * 6,
    load_profile_interval_seconds=1800,
    time_windows=[_window((9, 0), 10)],
    cycle_time_windows=[_window((9, 0), 4, value=0.0), _window((14, 0), 5, value=0.0)],
)


# Shared windows that cover a run of the washer only together.
SPLIT_SHARED = _appliance_settings(
    "split_shared", time_windows=[_window((6, 0), 3), _window((9, 0), 3)]
)
# Cycle windows that cover it only together, and a cycle window of one minute.
SPLIT_CYCLES = _appliance_settings(
    "split_cycles",
    cycle_time_windows=[
        _window((7, 0), 2, value=0.0),
        _window((9, 0), 3, value=0.0),
        _window((7, 0), 1 / 60, value=1.0),
    ],
)
# Two cycles of a run of 3 h whose windows do not let both run, in either order.
CROSSED = _appliance_settings(
    "crossed_cycles",
    cycle_time_windows=[_window((15, 0), 3, value=0.0), _window((13, 0), 4, value=1.0)],
)
# A run of 20 minutes in a window of 30 minutes.
ROBOT = _appliance_settings(
    "robot_vacuum",
    schedule_mode="DAILY",
    load_profile_power_w=[30.0, 30.0],
    load_profile_interval_seconds=600,
    time_windows=[_window((9, 0), 0.5)],
)
# A run of 25 hours that may start from 00:05 to 00:10 only.
LONG_RUN = _appliance_settings(
    "dehumidifier",
    load_profile_power_w=[300.0] * 25,
    load_profile_interval_seconds=3600,
    time_windows=[_window((0, 5), 25 + 5 / 60)],
)
# Once, two cycles: one in the evening up to midnight, one in the morning.
EVENING_ONCE = _appliance_settings(
    "evening_once",
    duration_h=1,
    consumption_wh=1000,
    cycle_time_windows=[_window((20, 0), 4, value=0.0), _window((8, 0), 4, value=1.0)],
)
# Ten cycles a day: more than the exact rule takes.
TEN_CYCLES = _appliance_settings(
    "circulation_pump", schedule_mode="DAILY", num_cycles=10, duration_h=1, consumption_wh=50
)


def _with(desc: dict[str, Any], **fields: Any) -> dict[str, Any]:
    return {**desc, **fields}


def _appliance(
    settings: dict[str, Any],
    completed_cycles: int = 0,
    run_started: Any = None,
    reported_starts: Optional[list[Any]] = None,
    reported_ends: Optional[list[list[float]]] = None,
    none_completed_until: Optional[float] = None,
    allow_missing: bool = True,
) -> dict[str, Any]:
    return {
        "settings": settings,
        "completed_cycles": completed_cycles,
        "run_started": run_started,
        "reported_starts": reported_starts or [],
        "reported_ends": reported_ends or [],
        "none_completed_until": none_completed_until,
        "allow_missing": allow_missing,
    }


def _ts(tz: dict[str, Any], fields: tuple[int, ...]) -> float:
    """The time stamp of a date-time descriptor (zone data of the recording)."""
    return float(decode(_at(tz, fields)).timestamp())


def _household_cases() -> list[Case]:
    ctx = _ctx("Europe/Berlin")
    case = dtu_target._case(
        "appliance/scheduling/household",
        household,
        "Households planned as the request layer does: a daily dishwasher with a morning "
        "and an evening cycle and a gap, a washing machine and a dryer once with windows and "
        "deadlines, a daily water heater of two cycles without windows, a pool pump with two "
        "windows of one cycle; runs in progress, reported starts and ends, completed cycles, "
        "the exact and the strict rule; DST days of 23 and 25 hours, slots of 15, 20, 30 and "
        "60 minutes, an observation in the grace and later in slot 0, and the estimates "
        "beyond the horizon.",
    )
    days = {
        "berlin summer": (BERLIN, (2024, 6, 15)),
        "berlin spring": (BERLIN, (2024, 3, 31)),
        "berlin fall": (BERLIN, (2024, 10, 27)),
        "new york fall": (NEW_YORK, (2024, 11, 3)),
        "lord howe spring": (LORD_HOWE, (2024, 10, 6)),
    }
    for place, (tz, (y, m, d)) in days.items():
        ctx = _ctx(tz["key"])
        for slot_h, hour, minute in ((0.25, 10, 1), (1.0, 6, 30), (0.5, 0, 0), (1 / 3, 15, 10)):
            slots = round(48 / slot_h)
            slot0 = _at(tz, (y, m, d, hour, 0, 0))
            observation = _at(tz, (y, m, d, hour, minute, 30))
            following = datetime.date(y, m, d) + datetime.timedelta(days=1)
            deadline = _pyd(tz, (following.year, following.month, following.day, 20, 0, 0))
            started = _at(tz, (y, m, d, max(hour - 1, 0), 15, 0))
            appliances = [
                _appliance(DISHWASHER, completed_cycles=0),
                _appliance(_with(WASHER, deadline_datetime=deadline)),
                _appliance(DRYER_NIGHT, run_started=started),
                _appliance(HEATER_DAILY, completed_cycles=1),
                _appliance(POOL_PUMP),
            ]
            for strict in (False, True):
                _call(
                    case,
                    f"{place}, slots of {round(slot_h * 60)} min, {hour:02}:{minute:02}, strict {strict}",
                    ctx,
                    appliances,
                    slot0,
                    observation,
                    slot_h,
                    slots,
                    0,
                    round(24 / slot_h),
                    strict,
                )
    # Reported runs of the day: the exact rule decides which cycles may still run.
    ctx = _ctx("Europe/Berlin")
    tz, (y, m, d) = BERLIN, (2024, 6, 15)
    slot0, observation = _at(tz, (y, m, d, 12, 0, 0)), _at(tz, (y, m, d, 12, 4, 0))
    morning = _at(tz, (y, m, d, 7, 30, 0))
    reported = [
        ("one reported run in the morning", 1, [morning], [], None),
        ("one run without a start", 1, [], [], None),
        (
            "one run, its end reported",
            1,
            [morning],
            [[_ts(tz, (y, m, d, 7, 30, 0)), _ts(tz, (y, m, d, 8, 45, 0))]],
            None,
        ),
        ("no run until noon", 0, [], [], _ts(tz, (y, m, d, 11, 0, 0))),
        ("two runs, all done", 2, [morning, _at(tz, (y, m, d, 11, 0, 0))], [], None),
        (
            "the same start reported twice (Berlin, then UTC)",
            1,
            [morning, _at(UTC, (y, m, d, 5, 30, 0))],
            [],
            None,
        ),
    ]
    for label, completed, starts, ends, until in reported:
        for strict in (False, True):
            _call(
                case,
                f"dishwasher, {label}, strict {strict}",
                ctx,
                [
                    _appliance(
                        DISHWASHER,
                        completed_cycles=completed,
                        reported_starts=starts,
                        reported_ends=ends,
                        none_completed_until=until,
                    ),
                    _appliance(
                        _with(WASHER, schedule_mode="DAILY", num_cycles=2),
                        completed_cycles=completed,
                        reported_starts=starts,
                        reported_ends=ends,
                        none_completed_until=until,
                    ),
                ],
                slot0,
                observation,
                0.25,
                192,
                0,
                96,
                strict,
            )
    # A once appliance: a run of the day before counts if it ended at midnight or later.
    midnight = _ts(tz, (y, m, d, 0, 0, 0))
    evening = _at(tz, (y, m, d - 1, 21, 0, 0))
    for label, ends, until in (
        ("a run of the evening before, ended at midnight", [[midnight - 10800.0, midnight]], None),
        (
            "a run of the evening before, ended a second before midnight",
            [[midnight - 10800.0, midnight - 1.0]],
            None,
        ),
        ("no run completed until exactly the latest end", [], midnight + 21600.0),
        ("no run completed until a second before the latest end", [], midnight + 21599.0),
    ):
        _call(
            case,
            f"washer once, {label}",
            ctx,
            [
                _appliance(
                    WASHER,
                    completed_cycles=1,
                    reported_starts=[evening] if ends else [],
                    reported_ends=ends,
                    none_completed_until=until,
                ),
                _appliance(
                    _with(WASHER, device_id="washer_two", num_cycles=2),
                    completed_cycles=1,
                    reported_starts=[evening] if ends else [],
                    reported_ends=ends,
                    none_completed_until=until,
                ),
            ],
            slot0,
            observation,
            0.25,
            192,
            0,
            96,
            False,
        )
    # A once dryer: its window runs over midnight, so a run of the evening before may count.
    evening_ts = _ts(tz, (y, m, d - 1, 21, 0, 0))
    for label, ends, until in (
        ("a run of the evening before, ended at midnight", [[evening_ts, midnight]], None),
        (
            "a run of the evening before, ended a second before midnight",
            [[evening_ts, midnight - 1.0]],
            None,
        ),
        ("no run completed until exactly the latest end", [], midnight + 7200.0),
        ("no run completed until a second before the latest end", [], midnight + 7199.0),
    ):
        _call(
            case,
            f"dryer once, {label}",
            ctx,
            [
                _appliance(
                    DRYER_NIGHT,
                    completed_cycles=1,
                    reported_starts=[evening] if ends else [],
                    reported_ends=ends,
                    none_completed_until=until,
                )
            ],
            slot0,
            observation,
            0.25,
            192,
            0,
            96,
            False,
        )
    # The evening cycle may have run before midnight unless no run was completed until its
    # latest end.
    early = _at(tz, (y, m, d, 7, 0, 0))
    for label, until in (
        ("no run completed until exactly the latest end", midnight + 7200.0),
        ("no run completed until a second before the latest end", midnight + 7199.0),
    ):
        _call(
            case,
            f"evening once, {label}",
            ctx,
            [_appliance(EVENING_ONCE, completed_cycles=1, none_completed_until=until)],
            early,
            _at(tz, (y, m, d, 7, 4, 0)),
            0.25,
            192,
            0,
            96,
            False,
        )
    # Runs in progress, more cycles than the exact rule takes, cycles that do not fit.
    morning_slot0 = _at(tz, (y, m, d, 10, 0, 0))
    _call(
        case,
        "a heater running, a pump of ten cycles, crossed cycles",
        ctx,
        [
            _appliance(HEATER_DAILY, run_started=_at(tz, (y, m, d, 9, 30, 0))),
            _appliance(TEN_CYCLES),
            _appliance(_with(CROSSED, schedule_mode="DAILY"), allow_missing=False),
            _appliance(CROSSED, allow_missing=False),
            _appliance(_with(CROSSED, device_id="crossed_daily", schedule_mode="DAILY")),
        ],
        morning_slot0,
        _at(tz, (y, m, d, 10, 4, 0)),
        0.25,
        192,
        0,
        96,
        False,
    )
    _call(
        case,
        "dryer once, a run since before midnight, no cycle completed",
        ctx,
        [
            _appliance(
                DRYER_NIGHT,
                run_started=_at(tz, (y, m, d - 1, 23, 30, 0)),
                allow_missing=False,
            )
        ],
        _at(tz, (y, m, d, 0, 0, 0)),
        _at(tz, (y, m, d, 0, 10, 0)),
        0.25,
        192,
        0,
        96,
        False,
    )
    # A run of the washing machine in progress since before midnight (ONCE).
    _call(
        case,
        "washer once, a run since before midnight",
        ctx,
        [
            _appliance(
                _with(WASHER, time_windows=[_window((20, 0), 8)]),
                completed_cycles=1,
                run_started=_at(tz, (y, m, d - 1, 23, 30, 0)),
                reported_starts=[_at(tz, (y, m, d - 1, 23, 30, 0))],
            )
        ],
        _at(tz, (y, m, d, 0, 0, 0)),
        _at(tz, (y, m, d, 0, 10, 0)),
        0.25,
        192,
        0,
        96,
        False,
    )
    return [case]


def _times_cases() -> list[Case]:
    ctx = _ctx("Europe/Berlin")
    case = dtu_target._case(
        "appliance/scheduling/appliance_times",
        appliance_times,
        "ApplianceTimes step by step: the fields, the run in progress (pinned load, stale "
        "and future starts, a start before slot 0, a run past its duration), the masks of "
        "runs, the open orders, the allowed and open start slots with earliest starts, "
        "deadlines (BEST_EFFORT relaxed and STRICT) and the start grace, the end of runs, "
        "missed deadlines and the plan without allow_missing (ApplianceDoesNotFitError).",
    )
    tz = BERLIN
    slot0 = _at(tz, (2024, 6, 15, 10, 0, 0))
    in_grace = _at(tz, (2024, 6, 15, 10, 1, 0))
    later = _at(tz, (2024, 6, 15, 10, 9, 0))
    for label, settings in (
        ("dishwasher", DISHWASHER),
        ("washer", WASHER),
        ("dryer", DRYER_NIGHT),
        ("heater", HEATER_DAILY),
        ("pool pump", POOL_PUMP),
    ):
        for obs_label, observation in (("in the grace", in_grace), ("later in slot 0", later)):
            steps = [
                ["fields"],
                ["pin", slot0, observation],
                ["separation", slot0],
                ["order_mask", _at(tz, (2024, 6, 15, 7, 30, 0)), True],
                ["order_mask", _at(tz, (2024, 6, 15, 7, 30, 0)), False],
                ["order_masks", _at(tz, (2024, 6, 15, 16, 50, 0))],
                ["open_orders", observation],
                ["allowed", slot0, 0, 96, 0],
                ["allowed", slot0, 3, 40, None],
                ["allowed", slot0, 1, 96, 0],
                ["open_start", slot0, 0, 96, 0],
                ["run_end", 0, slot0],
                ["run_end", 5, slot0],
                ["deadline_missed", [0, 4], slot0],
                ["completed_cycles_on", _date((2024, 6, 15))],
                ["plan", slot0, 0, True, False],
            ]
            _call(
                case, f"{label}, {obs_label}", ctx, settings, 0.25, 96, 0, None, False, False, steps
            )
    # Runs in progress.
    for label, started, observation in (
        ("running", _at(tz, (2024, 6, 15, 9, 20, 0)), later),
        ("started this slot", _at(tz, (2024, 6, 15, 10, 5, 0)), later),
        ("stale", _at(tz, (2024, 6, 15, 2, 0, 0)), later),
        ("in the future", _at(tz, (2024, 6, 15, 11, 0, 0)), later),
        ("past its duration", _at(tz, (2024, 6, 15, 8, 10, 0)), later),
        ("exactly two run durations ago", _at(tz, (2024, 6, 15, 8, 9, 0)), later),
        (
            "observation before slot 0",
            _at(tz, (2024, 6, 15, 9, 0, 0)),
            _at(tz, (2024, 6, 15, 9, 30, 0)),
        ),
        ("in UTC", _at(UTC, (2024, 6, 15, 7, 40, 0)), later),
        ("pydantic", _pyd(tz, (2024, 6, 15, 9, 40, 0)), later),
    ):
        steps = [
            ["pin", slot0, observation],
            ["fields"],
            ["open_orders", observation],
            ["completed_cycles_on", _date((2024, 6, 15))],
            ["deadline_missed", [], slot0],
            ["plan", slot0, 0, True, False],
        ]
        for settings_label, settings in (("dishwasher", DISHWASHER), ("dryer", DRYER_NIGHT)):
            _call(
                case,
                f"{settings_label}, {label}",
                ctx,
                settings,
                0.25,
                96,
                0,
                started,
                False,
                False,
                steps,
            )
    _call(
        case,
        "no slots",
        ctx,
        DRYER_NIGHT,
        0.25,
        0,
        0,
        _at(tz, (2024, 6, 15, 9, 40, 0)),
        False,
        False,
        [["pin", slot0, later], ["fields"]],
    )
    # Deadlines and earliest starts.
    deadline_tight = _pyd(tz, (2024, 6, 15, 11, 0, 0))
    deadline_next = _pyd(tz, (2024, 6, 16, 2, 0, 0))
    earliest = _pyd(tz, (2024, 6, 15, 13, 7, 0))
    for label, settings in (
        ("best effort, missed", _with(WASHER, deadline_datetime=deadline_tight, time_windows=None)),
        (
            "strict, missed",
            _with(
                WASHER,
                deadline_datetime=deadline_tight,
                deadline_policy="STRICT",
                time_windows=None,
            ),
        ),
        (
            "best effort, two cycles",
            _with(HEATER_DAILY, schedule_mode="ONCE", deadline_datetime=deadline_tight),
        ),
        ("deadline at night", _with(DRYER_NIGHT, deadline_datetime=deadline_next)),
        ("earliest start", _with(WASHER, earliest_start_datetime=earliest)),
        (
            "earliest and deadline",
            _with(WASHER, earliest_start_datetime=earliest, deadline_datetime=deadline_next),
        ),
        (
            "best effort, three cycles",
            _with(
                HEATER_DAILY, schedule_mode="ONCE", num_cycles=3, deadline_datetime=deadline_tight
            ),
        ),
        (
            "a deadline exactly at the end of a run from the observation",
            _with(WASHER, deadline_datetime=_pyd(tz, (2024, 6, 15, 13, 9, 0)), time_windows=None),
        ),
        ("crossed cycles", CROSSED),
        (
            "earliest on a slot boundary",
            _with(WASHER, earliest_start_datetime=_pyd(tz, (2024, 6, 15, 13, 0, 0))),
        ),
    ):
        steps = [
            ["fields"],
            ["pin", slot0, later],
            ["allowed", slot0, 0, 96, 0],
            ["open_start", slot0, 0, 96, 0],
            ["deadline_missed", [0], slot0],
            ["deadline_missed", [30], slot0],
            ["plan", slot0, 0, False, False],
        ]
        _call(case, label, ctx, settings, 0.25, 96, 0, None, False, False, steps)
        _call(
            case,
            f"{label}, ignore deadline",
            ctx,
            settings,
            0.25,
            96,
            0,
            None,
            True,
            True,
            steps[:4],
        )
    # The start of slot 0, the end of the grace, slots shorter than the grace.
    at_end_of_grace = _at(tz, (2024, 6, 15, 10, 2, 0))
    for label, settings in (("washer", WASHER), ("dishwasher", DISHWASHER)):
        for obs_label, observation in (
            ("at the slot start", slot0),
            ("at the end of the grace", at_end_of_grace),
        ):
            steps = [
                ["pin", slot0, observation],
                ["allowed", slot0, 0, 96, 0],
                ["run_end", 0, slot0],
                ["deadline_missed", [0], slot0],
                ["plan", slot0, 0, True, False],
            ]
            _call(
                case,
                f"{label}, {obs_label}",
                ctx,
                _with(settings, deadline_datetime=_pyd(tz, (2024, 6, 15, 13, 1, 0))),
                0.25,
                96,
                0,
                None,
                False,
                False,
                steps,
            )
    for obs_label, observation in (
        ("in slot 0", _at(tz, (2024, 6, 15, 10, 0, 30))),
        ("after slot 0, in two minutes", _at(tz, (2024, 6, 15, 10, 1, 30))),
    ):
        _call(
            case,
            f"slots of one minute, {obs_label}",
            ctx,
            _with(WASHER, time_windows=None),
            1 / 60,
            300,
            0,
            None,
            False,
            False,
            [["pin", slot0, observation], ["allowed", slot0, 0, 300, 0], ["fields"]],
        )
    # Windows that cover a run only together.
    for label, settings in (
        ("split shared windows", SPLIT_SHARED),
        ("split cycle windows", SPLIT_CYCLES),
    ):
        _call(
            case,
            label,
            ctx,
            settings,
            0.25,
            96,
            0,
            None,
            False,
            False,
            [
                ["fields"],
                ["order_mask", _at(tz, (2024, 6, 15, 7, 30, 0)), True],
                ["order_mask", _at(tz, (2024, 6, 15, 7, 30, 0)), False],
                ["order_masks", _at(tz, (2024, 6, 15, 6, 59, 0))],
                ["order_masks", _at(tz, (2024, 6, 15, 7, 30, 0))],
            ],
        )
    # A daily dishwasher late in the evening: windows open today, but too short for a run.
    late = _at(tz, (2024, 6, 15, 21, 30, 0))
    for allow_missing in (False, True):
        _call(
            case,
            f"dishwasher late in the evening, allow_missing {allow_missing}",
            ctx,
            DISHWASHER,
            0.25,
            96,
            1,
            None,
            False,
            False,
            [
                ["pin", late, _at(tz, (2024, 6, 15, 21, 31, 0))],
                ["open_start", late, 0, 96, 1],
                ["plan", late, 0, allow_missing, False],
            ],
        )
    # A run shorter than a slot.
    _call(
        case,
        "robot vacuum, slots of one hour",
        ctx,
        ROBOT,
        1.0,
        48,
        0,
        None,
        False,
        False,
        [
            ["fields"],
            ["pin", slot0, later],
            ["open_start", slot0, 0, 48, 0],
            ["allowed", slot0, 0, 48, 0],
            ["plan", slot0, 0, True, False],
        ],
    )
    # A run of 25 hours: the open orders sample the starts of the day.
    for slot_h in (1 / 6, 1 / 3, 0.25):
        _call(
            case,
            f"a run of 25 hours, slots of {round(slot_h * 60)} min",
            ctx,
            _with(LONG_RUN, num_cycles=2),
            slot_h,
            round(48 / slot_h),
            1,
            None,
            False,
            False,
            [["fields"], ["pin", slot0, later], ["open_orders", later]],
        )
    # Moments on a slot boundary that the division misses by an ulp.
    _call(
        case,
        "slots of 1/7 h, the earliest start on a slot boundary",
        ctx,
        _with(WASHER, time_windows=None, earliest_start_datetime=_pyd(tz, (2024, 6, 15, 11, 0, 0))),
        1 / 7,
        96,
        0,
        None,
        False,
        False,
        [["allowed", slot0, 0, 96, 0]],
    )
    _call(
        case,
        "slots of 1/11 h, the deadline on a slot boundary",
        ctx,
        _with(WASHER, time_windows=None, deadline_datetime=_pyd(tz, (2024, 6, 15, 14, 0, 0))),
        1 / 11,
        132,
        0,
        None,
        False,
        False,
        [["allowed", slot0, 0, 132, 0]],
    )
    # Empty sequences of windows.
    _call(
        case,
        "empty shared windows",
        ctx,
        _with(WASHER, time_windows=[]),
        0.25,
        96,
        0,
        None,
        False,
        False,
        [
            ["fields"],
            ["pin", slot0, later],
            ["order_mask", slot0, True],
            ["allowed", slot0, 0, 96, 0],
            ["open_orders", later],
            ["plan", slot0, 0, True, False],
        ],
    )
    _call(
        case,
        "empty cycle windows",
        ctx,
        _with(DISHWASHER, cycle_time_windows=[]),
        0.25,
        96,
        0,
        None,
        False,
        False,
        [
            ["fields"],
            ["pin", slot0, later],
            ["order_mask", slot0, True],
            ["allowed", slot0, 0, 96, None],
            ["open_orders", later],
            ["plan", slot0, 0, True, False],
        ],
    )
    # Errors.
    _call(case, "slot of 0 h", ctx, WASHER, 0.0, 96, 0, None, False, False, [])
    _call(case, "slot of NaN h", ctx, WASHER, NAN, 96, 0, None, False, False, [])
    _call(case, "too many completed cycles", ctx, WASHER, 0.25, 96, 2, None, False, False, [])
    _call(
        case,
        "no flat duration",
        ctx,
        _with(WASHER, duration_h=None, unvalidated=True),
        0.25,
        96,
        0,
        None,
        False,
        False,
        [],
    )
    _call(case, "negative slots", ctx, WASHER, 0.25, -1, 0, None, False, False, [])
    _call(
        case,
        "cycle index out of range",
        ctx,
        DISHWASHER,
        0.25,
        96,
        0,
        None,
        False,
        False,
        [["allowed", slot0, 0, 96, 5]],
    )
    _call(
        case,
        "cycle index -1 without starts",
        ctx,
        DISHWASHER,
        0.25,
        96,
        0,
        None,
        False,
        False,
        [["allowed", slot0, 200, 96, -1]],
    )
    _call(
        case,
        "naive slot origin",
        ctx,
        DRYER_NIGHT,
        0.25,
        96,
        0,
        _at(tz, (2024, 6, 15, 9, 40, 0)),
        False,
        False,
        [["pin", _at(None, (2024, 6, 15, 10, 0, 0)), later]],
    )
    _call(
        case,
        "stdlib slot origin",
        ctx,
        DRYER_NIGHT,
        0.25,
        96,
        0,
        _at(tz, (2024, 6, 15, 9, 40, 0)),
        False,
        False,
        [["pin", _dt((2024, 6, 15, 10, 0, 0), tz, "stdlib"), later]],
    )
    _call(
        case,
        "does not fit, once",
        ctx,
        _with(WASHER, time_windows=[_window((3, 0), 1)]),
        1.0,
        12,
        0,
        None,
        False,
        False,
        [["pin", slot0, later], ["plan", slot0, 0, False, False]],
    )
    _call(
        case,
        "does not fit, daily",
        ctx,
        DISHWASHER,
        1.0,
        30,
        0,
        None,
        False,
        False,
        [["pin", slot0, later], ["plan", slot0, 0, False, False]],
    )
    _call(
        case,
        "daily, a complete day",
        ctx,
        DISHWASHER,
        1.0,
        48,
        0,
        None,
        False,
        False,
        [["pin", slot0, later], ["plan", slot0, 0, False, False]],
    )
    _call(
        case,
        "infinite cycle value",
        ctx,
        _with(DISHWASHER, cycle_time_windows=[_window((7, 0), 5, value=INF)]),
        0.25,
        96,
        0,
        None,
        False,
        False,
        [["fields"]],
    )
    return [case]


def _now_case() -> Case:
    """Runs that start at the planning time, later than their slot, and cycle numbers."""
    case = dtu_target._case(
        "appliance/scheduling/appliance_times_from_now",
        appliance_times,
        "A run that starts now ends later than one that starts with slot 0: the distance to "
        "the next cycle with and without a gap and with a gap beyond 64 bits, and the end of "
        "the horizon; cycle numbers that do not start at 0 or are not in order.",
    )
    ctx = _ctx("Europe/Berlin")
    tz = BERLIN
    slot0 = _at(tz, (2026, 9, 16, 10, 0, 0))
    hourly = _appliance_settings("hourly", duration_h=1, consumption_wh=1000, num_cycles=2)
    for minute, second in ((0, 0), (2, 0), (2, 1), (45, 0), (59, 59)):
        now = _at(tz, (2026, 9, 16, 10, minute, second))
        for gap in (0, 1, py_int(2**70)):
            gap_label = "2**70" if isinstance(gap, dict) else gap
            for slot_h in (1.0, 0.25):
                _call(
                    case,
                    f"10:{minute:02}:{second:02}, gap {gap_label} h, slots of {slot_h} h",
                    ctx,
                    _with(hourly, min_cycle_gap_h=gap),
                    slot_h,
                    round(24 / slot_h),
                    0,
                    None,
                    False,
                    False,
                    [
                        ["separation", slot0],
                        ["pin", slot0, now],
                        ["separation", slot0],
                        ["plan", slot0, 0, True, False],
                    ],
                )
    # A profile that does not fill its last slot: from now on it may still end in that slot.
    short = _appliance_settings(
        "short", load_profile_power_w=[1000.0] * 4, load_profile_interval_seconds=600, num_cycles=2
    )
    for minute in (15, 20, 25):
        now = _at(tz, (2026, 9, 16, 10, minute, 0))
        for horizon in (1, 2, 24):
            _call(
                case,
                f"a run of 40 min from 10:{minute}, horizon {horizon}",
                ctx,
                short,
                1.0,
                horizon,
                0,
                None,
                False,
                False,
                [
                    ["pin", slot0, now],
                    ["separation", slot0],
                    ["allowed", slot0, 0, horizon, 0],
                    ["open_start", slot0, 0, horizon, 0],
                    ["allowed", slot0, 0, 1, 0],
                    ["plan", slot0, 0, False, False],
                ],
            )
    once = _with(hourly, num_cycles=1)
    for minute, horizon in ((45, 1), (45, 2), (0, 1)):
        _call(
            case,
            f"one run of 1 h from 10:{minute:02}, horizon {horizon}",
            ctx,
            once,
            1.0,
            horizon,
            0,
            None,
            False,
            False,
            [
                ["pin", slot0, _at(tz, (2026, 9, 16, 10, minute, 0))],
                ["allowed", slot0, 0, horizon, 0],
                ["plan", slot0, 0, False, False],
            ],
        )
    morning, evening = _at(tz, (2026, 9, 17, 6, 0, 0)), _at(tz, (2026, 9, 17, 18, 0, 0))
    for label, values in (
        ("cycles 5 and 1", (5.0, 1.0)),
        ("cycles 0 and 2", (0.0, 2.0)),
        ("cycles 1.9 and 1.1", (1.9, 1.1)),
        ("cycles None and 7", (None, 7.0)),
    ):
        for mode in ("ONCE", "DAILY"):
            _call(
                case,
                f"{label}, {mode}",
                ctx,
                _appliance_settings(
                    "numbers",
                    schedule_mode=mode,
                    duration_h=1,
                    consumption_wh=1000,
                    cycle_time_windows=[
                        _window((18, 0), 2, value=values[0]),
                        _window((6, 0), 2, value=values[1]),
                    ],
                ),
                1.0,
                48,
                0,
                None,
                False,
                False,
                [
                    ["fields"],
                    ["pin", slot0, slot0],
                    ["order_mask", morning, True],
                    ["order_mask", evening, True],
                    ["allowed", slot0, 0, 48, 0],
                    ["allowed", slot0, 0, 48, None],
                    ["open_orders", evening],
                    ["plan", slot0, 0, True, False],
                ],
            )
    return case


def _wide_case() -> Case:
    """Settings that validate with values beyond 64 bits or beyond 63 cycles."""
    case = dtu_target._case(
        "appliance/scheduling/appliance_times_wide",
        appliance_times,
        "Validated settings without an upper bound: 64, 65 and 200 cycles (masks beyond 64 "
        "bits), a cycle window value of 1e20, gaps of 2**61 and 2**63 hours, a profile "
        "interval of 921600 s with a gap near 2**61, a consumption of 2**63 Wh, a "
        "horizon end of -2**63, 2**70 completed cycles, pinning with 0 s slots, and a power "
        "at a rounding midpoint with a remainder.",
    )
    ctx = _ctx("UTC")
    zero = _at(UTC, (2024, 1, 1, 0, 0, 0))
    daily = {"schedule_mode": "DAILY", "duration_h": 1, "consumption_wh": 1000}
    for cycles in (64, 65, 200):
        _call(
            case,
            f"{cycles} cycles",
            ctx,
            _appliance_settings("many", num_cycles=cycles, **daily),
            1.0,
            8,
            0,
            None,
            False,
            False,
            [
                ["fields"],
                ["order_mask", zero, True],
                ["order_masks", zero],
                ["open_orders", zero],
                ["allowed", zero, 0, 8, cycles - 1],
                ["completed_cycles_on", zero],
                ["plan", zero, 0, True, False],
            ],
        )
    _call(
        case,
        "64 cycles, 3 completed",
        ctx,
        _appliance_settings("many", num_cycles=64, **daily),
        1.0,
        8,
        3,
        None,
        False,
        False,
        [["open_orders", zero], ["plan", zero, 0, True, False]],
    )
    # The request counts the cycles of a day with `count_of_day`, an int of any size up to
    # `num_cycles`: 2**70 completed of 2**70 cycles.
    _call(
        case,
        "2**70 cycles, 2**70 completed",
        ctx,
        _appliance_settings("many", num_cycles=py_int(2**70), **daily),
        1.0,
        8,
        py_int(2**70),
        None,
        False,
        False,
        [["fields"], ["completed_cycles_on", _date((2024, 1, 1))]],
    )
    _call(
        case,
        "2**70 cycles, 2**70 + 1 completed",
        ctx,
        _appliance_settings("many", num_cycles=py_int(2**70), **daily),
        1.0,
        8,
        py_int(2**70 + 1),
        None,
        False,
        False,
        [["fields"]],
    )
    # `slot_seconds` is a public attribute: set to 0 after the model was made, pinning a
    # running hourly run divides by it.
    _call(
        case,
        "pinning with 0 s slots",
        ctx,
        _appliance_settings("hourly", **daily),
        1.0,
        4,
        0,
        zero,
        False,
        False,
        [["slot_seconds", 0.0], ["pin", zero, zero]],
    )
    _call(
        case,
        "cycle value 1e20",
        ctx,
        _appliance_settings(
            "large value", cycle_time_windows=[_window((6, 0), 1, value=1e20)], **daily
        ),
        1.0,
        8,
        0,
        None,
        False,
        False,
        [
            ["fields"],
            ["allowed", zero, 0, 8, 0],
            ["open_start", zero, 0, 8, 0],
            ["plan", zero, 0, True, False],
        ],
    )
    for label, gap, slot_h, total in (
        ("gap 2**63 h", 2**63, 1.0, 8),
        ("gap 2**61 h, 15 min", 2**61, 0.25, 96),
        ("gap 2**64 + 1 h", 2**64 + 1, 1.0, 8),
    ):
        _call(
            case,
            label,
            ctx,
            _appliance_settings("gap", num_cycles=2, min_cycle_gap_h=py_int(gap), **daily),
            slot_h,
            total,
            0,
            None,
            False,
            False,
            [
                ["fields"],
                ["allowed", zero, 0, total, 0],
                ["plan", zero, 0, True, False],
            ],
        )
    _call(
        case,
        "profile 921600 s, gap 2**61 - 256 h",
        ctx,
        _appliance_settings(
            "wide",
            load_profile_power_w=[1.0],
            load_profile_interval_seconds=921600,
            min_cycle_gap_h=py_int(2**61 - 256),
        ),
        0.25,
        96,
        0,
        None,
        False,
        False,
        [["fields"], ["plan", zero, 0, True, False]],
    )
    _call(
        case,
        "profile interval 2**76 s",
        ctx,
        _appliance_settings(
            "long", load_profile_power_w=[1.0], load_profile_interval_seconds=py_int(2**76)
        ),
        1.0,
        8,
        0,
        None,
        False,
        False,
        [["fields"]],
    )
    _call(
        case,
        "consumption 2**63 Wh",
        ctx,
        _appliance_settings("big", consumption_wh=py_int(2**63)),
        1.0,
        8,
        0,
        None,
        False,
        False,
        [["fields"], ["plan", zero, 0, True, False]],
    )
    _call(
        case,
        "consumption 10**400 Wh",
        ctx,
        _appliance_settings("huge", consumption_wh=py_int(10**400)),
        1.0,
        8,
        0,
        None,
        False,
        False,
        [["fields"]],
    )
    # 9223372036854777601 / 3 lies 1/3 above a midpoint of the floats near 2**61.4 (whose
    # spacing is 512): the remainder rounds the power up, to 3.0744573456182595e18 W.
    _call(
        case,
        "consumption 9223372036854777601 Wh over 3 h",
        ctx,
        _appliance_settings("midpoint", duration_h=3, consumption_wh=py_int(9223372036854777601)),
        1.0,
        8,
        0,
        None,
        False,
        False,
        [["fields"]],
    )
    for run_h in (1, 3):
        _call(
            case,
            f"horizon end -2**63, {run_h} h run",
            ctx,
            _appliance_settings("short", num_cycles=2, duration_h=run_h, consumption_wh=1000),
            1.0,
            8,
            0,
            None,
            False,
            False,
            [
                ["allowed", zero, 0, -(2**63), 0],
                ["open_start", zero, 0, -(2**63), 0],
                ["allowed", zero, -(2**63), 8, 0],
                ["allowed", zero, py_int(2**63), 8, 0],
                ["allowed", zero, py_int(2**200), 8, None],
            ],
        )
    return case


def _wide_household_case() -> Case:
    """Households planned with values beyond 64 bits."""
    case = dtu_target._case(
        "appliance/scheduling/household_wide",
        household,
        "Households with 64 daily cycles, a gap of 2**63 hours, a profile interval of "
        "921600 s with a gap near 2**61 and a consumption of 2**63 Wh, planned and estimated "
        "beyond the horizon.",
    )
    ctx = _ctx("UTC")
    zero = _at(UTC, (2024, 1, 1, 0, 0, 0))
    daily = {"schedule_mode": "DAILY", "duration_h": 1, "consumption_wh": 1000}
    appliances = [
        _appliance(_appliance_settings("many", num_cycles=64, **daily), completed_cycles=2),
        _appliance(
            _appliance_settings("gap", num_cycles=2, min_cycle_gap_h=py_int(2**63), **daily)
        ),
        _appliance(
            _appliance_settings(
                "wide",
                load_profile_power_w=[1.0],
                load_profile_interval_seconds=921600,
                min_cycle_gap_h=py_int(2**61 - 256),
            )
        ),
        _appliance(_appliance_settings("big", consumption_wh=py_int(2**63))),
    ]
    for strict in (False, True):
        _call(case, f"strict {strict}", ctx, appliances, zero, zero, 0.25, 96, 0, 96, strict)
    return case


def _review_cases() -> list[Case]:
    """Inputs on which a change of the port gives another result than the reference.

    Each was found by the review as a change that the other cases do not detect: the step
    of the run starts, the planned cycles of the estimate, the order of the exact rule, the
    grace of the slot origin, the zone of the run end and the immediate start.
    """
    ctx = _ctx("UTC")
    zero = _at(UTC, (2024, 1, 1, 0, 0, 0))

    def daily(windows: Sequence[tuple[int, int, float, int]], **fields: Any) -> dict[str, Any]:
        """A daily 1 h, 1000 Wh run with one cycle window per (hour, minute, hours, cycle)."""
        return _appliance_settings(
            "review",
            schedule_mode="DAILY",
            duration_h=fields.pop("duration_h", 1),
            consumption_wh=1000,
            cycle_time_windows=[
                _window((hour, minute), hours, value=float(cycle))
                for hour, minute, hours, cycle in windows
            ],
            **fields,
        )

    times = dtu_target._case(
        "appliance/scheduling/appliance_times_review",
        appliance_times,
        "ApplianceTimes on hourly slots: the starts of a run of a day sampled every 15 "
        "minutes, a naive slot origin and planning time, a slot origin in another zone than "
        "the observation, a slot origin of the standard library.",
    )
    _call(
        times,
        "a run of 24 h, windows of one minute at 00:10 and 00:00",
        ctx,
        daily([(0, 10, 1 / 60, 0), (0, 0, 1 / 60, 1)], duration_h=24),
        1.0,
        8,
        1,
        None,
        False,
        False,
        [["open_orders", _at(UTC, (2024, 1, 1, 0, 20, 0))]],
    )
    naive = _at(None, (2024, 1, 1, 0, 0, 0))
    _call(
        times,
        "naive slot origin and planning time",
        ctx,
        _appliance_settings("review"),
        1.0,
        8,
        1,
        None,
        False,
        False,
        [["pin", naive, naive], ["allowed", naive, 0, 8, 0]],
    )
    _call(
        times,
        "slot origin 00:00 UTC, observation 01:00 Berlin",
        ctx,
        _appliance_settings("review"),
        1.0,
        8,
        1,
        None,
        False,
        False,
        [["pin", zero, _at(BERLIN, (2024, 1, 1, 1, 0, 0))], ["run_end", 0, zero]],
    )
    stdlib = _at(UTC, (2024, 1, 1, 0, 0, 0), cls="stdlib")
    _call(
        times,
        "a slot origin of the standard library",
        ctx,
        _appliance_settings("review"),
        1.0,
        8,
        1,
        None,
        False,
        False,
        [["pin", stdlib, zero], ["allowed", stdlib, 0, 3, 0]],
    )
    homes = dtu_target._case(
        "appliance/scheduling/household_review",
        household,
        "Households on hourly slots: a completed cycle whose next cycle lies beyond the "
        "horizon, and the exact rule choosing between windows of four cycles with a gap of "
        "3 h.",
    )
    _call(
        homes,
        "one completed, windows [0, 3) and [4, 6), horizon 3",
        ctx,
        [_appliance(daily([(0, 0, 3, 0), (4, 0, 2, 1)]), 1)],
        zero,
        zero,
        1.0,
        3,
        0,
        4,
        False,
    )
    _call(
        homes,
        "four cycles in windows {2}, {0, 3}, {1, 4}, {6}, gap 3 h",
        ctx,
        [
            _appliance(
                daily(
                    [(2, 0, 1.0, 0), (0, 0, 1.0, 1), (3, 0, 1.0, 1), (1, 0, 1.0, 2)]
                    + [(4, 0, 1.0, 2), (6, 0, 1.0, 3)],
                    min_cycle_gap_h=3,
                )
            )
        ],
        zero,
        zero,
        1.0,
        8,
        0,
        2,
        False,
    )
    return [times, homes]


def _distances(separation: Any) -> list[Any]:
    """``[slots, after_now]``: one distance stands for both."""
    return separation if isinstance(separation, list) else [separation, copy.copy(separation)]


def _plan_desc(
    settings: dict[str, Any],
    runs: list[list[Any]],
    separation: Any,
    slot_duration_h: float = 1.0,
    total_slots: int = 8,
    completed_cycles: int = 0,
    open_orders: Optional[dict[str, Any]] = None,
    fields: Optional[dict[str, Any]] = None,
) -> dict[str, Any]:
    return {
        "fields": fields or {},
        "settings": settings,
        "slot_duration_h": slot_duration_h,
        "total_slots": total_slots,
        "completed_cycles": completed_cycles,
        "runs": runs,
        "separation": _distances(separation),
        "missing_runs": 0,
        "strict_rule": False,
        "open_orders": open_orders,
    }


def _strict(num_orders: int, left: int, touched: Any = 0) -> dict[str, Any]:
    return {"num_orders": num_orders, "left": left, "touched": touched, "safe": None}


def _exact(num_orders: int, left: int, safe: list[bool]) -> dict[str, Any]:
    return {"num_orders": num_orders, "left": left, "touched": 0, "safe": safe}


def _direct_cases() -> list[Case]:
    """The planning helpers called directly, with runs a caller builds."""
    fitting = Case(
        "appliance/scheduling/fitting_order",
        fitting_order,
        "_fitting_order of runs a caller builds: in order, the reverse pair, by the last "
        "start, none; a run without starts raises when the runs are sorted.",
    )
    for label, runs, separation, earliest in (
        (
            "in order",
            [[0, _date((2024, 1, 1)), [0, 1], False], [1, _date((2024, 1, 1)), [2, 3], False]],
            2,
            0,
        ),
        (
            "the reverse pair",
            [[0, _date((2024, 1, 1)), [0, 6], False], [1, _date((2024, 1, 1)), [1], False]],
            3,
            0,
        ),
        (
            "by the last start",
            [
                [0, _date((2024, 1, 1)), [0, 9], False],
                [1, _date((2024, 1, 1)), [1, 4], False],
                [2, _date((2024, 1, 1)), [2, 6], False],
            ],
            2,
            0,
        ),
        (
            "none fits",
            [[0, _date((2024, 1, 1)), [0], False], [1, _date((2024, 1, 1)), [0], False]],
            1,
            0,
        ),
        ("no runs", [], 1, 0),
        ("a run without starts", [[0, None, [], False]], 1, 0),
        (
            "a run without starts after one",
            [[0, _date((2024, 1, 1)), [1], False], [1, _date((2024, 1, 1)), [], False]],
            1,
            0,
        ),
        (
            "a separation of 2**64",
            [[0, _date((2024, 1, 1)), [0], False], [1, _date((2024, 1, 1)), [5], False]],
            py_int(2**64),
            0,
        ),
        ("earliest 2**64", [[0, _date((2024, 1, 1)), [0], False]], 1, py_int(2**64)),
        # The run in slot 0 starts now and ends one slot later.
        (
            "the second run after a run from now on",
            [[0, _date((2024, 1, 1)), [0], False], [1, _date((2024, 1, 1)), [2], False]],
            [2, 3],
            0,
        ),
        (
            "the second run after a run in slot 1",
            [[0, _date((2024, 1, 1)), [1], False], [1, _date((2024, 1, 1)), [3], False]],
            [2, 3],
            0,
        ),
        (
            "an earlier start that cannot be used",
            [[0, _date((2024, 1, 1)), [0, 5], False], [1, _date((2024, 1, 1)), [2, 6], False]],
            3,
            2,
        ),
    ):
        fitting.call(label, runs, _distances(separation), earliest)
    choose = Case(
        "appliance/scheduling/choose_orders",
        choose_orders,
        "_choose_orders of runs a caller builds, by the strict and the exact rule: a run "
        "without starts raises when it is sorted, an exact option that is not allowed is "
        "skipped before it is sorted, a negative cycle raises at its shift, the first option "
        "beyond the choices stops the enumeration, and the bits of a cycle twice carry.",
    )
    pair = [[0, _date((2024, 1, 1)), [0, 1], False], [1, _date((2024, 1, 1)), [2, 3], False]]
    for label, choose_runs, orders, separation, planned in (
        ("strict, both", pair, _strict(2, 2), 2, 0),
        ("strict, a run from now on", pair, _strict(2, 2), [2, 4], 0),
        ("exact, a run from now on", pair, _exact(2, 2, [True] * 4), [2, 4], 0),
        ("strict, one left", pair, _strict(2, 1), 2, 0),
        ("strict, planned", pair, _strict(2, 2), 2, 1),
        ("strict, a run without starts", [[0, None, [], False]], _strict(1, 1), 1, 0),
        ("strict, cycle -1", [[-1, None, [1], False]], _strict(1, 1), 1, 0),
        ("exact, both", pair, _exact(2, 2, [True] * 4), 2, 0),
        ("exact, the later pair", pair, _exact(2, 1, [True, False, True, True]), 2, 0),
        ("exact, a run without starts", [[0, None, [], False]], _exact(1, 1, [True, True]), 1, 0),
        (
            "exact, a run without starts, not allowed",
            [[0, None, [], False]],
            _exact(1, 1, [True, False]),
            1,
            0,
        ),
        ("exact, nothing left", [[0, None, [], False]], _exact(1, 0, [True, True]), 1, 0),
        ("exact, cycle -1", [[-1, None, [1], False]], _exact(1, 1, [True, True]), 1, 0),
        # The first option of 20 of 40 runs has the choice 2**20 - 1, beyond a list of one
        # choice: the enumeration stops there.
        (
            "exact, 20 of 40 runs, one choice",
            [[cycle, None, [0], False] for cycle in range(40)],
            _exact(40, 20, [True]),
            1,
            0,
        ),
        # Twice cycle 63: the sum of the bits carries to bit 64, which was touched, so only
        # the first run is chosen (an `or` of the bits would allow both).
        (
            "strict, cycle 63 twice, bit 64 touched",
            [[63, None, [0], False], [63, None, [1], False]],
            _strict(65, 2, touched=py_int(2**64)),
            1,
            0,
        ),
    ):
        choose.call(label, choose_runs, orders, _distances(separation), planned, 0)
    estimate = dtu_target._case(
        "appliance/scheduling/estimate_daily_load",
        estimate_daily_load,
        "estimate_daily_load of plans a caller supplies: an empty range of extreme bounds, "
        "a planned run without starts (IndexError), runs that keep their gap.",
    )
    ctx = _ctx("UTC")
    zero = _at(UTC, (2024, 1, 1, 0, 0, 0))
    daily = _appliance_settings(
        "daily", schedule_mode="DAILY", num_cycles=2, duration_h=1, consumption_wh=1000
    )
    estimate.call("no plans, end -2**63", ctx, [], zero, 1, -(2**63), False)
    estimate.call("no plans, start 2**63 - 1", ctx, [], zero, 2**63 - 1, 0, True)
    estimate.call(
        "a planned run without starts",
        ctx,
        [_plan_desc(daily, [[0, _date((2024, 1, 1)), [], False]], 1)],
        zero,
        0,
        8,
        True,
    )
    estimate.call(
        "a planned run without starts, not skipped",
        ctx,
        [_plan_desc(daily, [[0, _date((2024, 1, 1)), [], False]], 1)],
        zero,
        0,
        8,
        False,
    )
    estimate.call(
        "two planned runs",
        ctx,
        [
            _plan_desc(
                daily,
                [[0, _date((2024, 1, 1)), [0, 1], False], [1, _date((2024, 1, 1)), [3], False]],
                2,
            )
        ],
        zero,
        0,
        30,
        True,
    )
    for skip in (False, True):
        estimate.call(
            f"two cycles after a run from now on, skip {skip}",
            ctx,
            [
                _plan_desc(
                    _with(daily, num_cycles=3), [[0, _date((2024, 1, 1)), [0], False]], [1, 3]
                )
            ],
            zero,
            0,
            30,
            skip,
        )
    four = _appliance_settings(
        "four",
        schedule_mode="DAILY",
        num_cycles=4,
        duration_h=1,
        consumption_wh=1000,
        min_cycle_gap_h=2,
    )
    estimate.call(
        "a due cycle after a run whose last start is later",
        ctx,
        [
            _plan_desc(
                four,
                [
                    [0, _date((2024, 1, 1)), [0], False],
                    [1, _date((2024, 1, 1)), [1, 5], False],
                    [2, _date((2024, 1, 1)), [2], False],
                ],
                3,
                total_slots=10,
            )
        ],
        zero,
        0,
        10,
        True,
    )
    long = _appliance_settings(
        "long", schedule_mode="DAILY", num_cycles=1, duration_h=3, consumption_wh=3000
    )
    for label, fields in (
        ("one energy value for three slots", {"run_energy_wh": [1000.0]}),
        ("two energy values for three slots", {"run_energy_wh": [500.0, 500.0]}),
        ("no energy values", {"run_energy_wh": []}),
        ("one slot, no energy values", {"run_slots": 1, "run_energy_wh": []}),
        ("five slots, three energy values", {"run_slots": 5}),
        ("no slots", {"run_slots": 0}),
        ("-1 slots", {"run_slots": -1}),
    ):
        estimate.call(label, ctx, [_plan_desc(long, [], 1, fields=fields)], zero, 0, 30, False)
    # A run of -1 slots from slot 0 over an estimate from slot -1: the reference adds to the
    # reversed slice `estimate[1:0]`, which is empty.
    hourly = _appliance_settings(
        "hourly", schedule_mode="DAILY", num_cycles=1, duration_h=1, consumption_wh=1000
    )
    for label, fields in (
        ("-1 slots, a reversed slice", {"run_slots": -1}),
        (
            "-1 slots, a reversed slice and one value",
            {"run_slots": -1, "run_energy_wh": [1000.0, 1000.0]},
        ),
    ):
        estimate.call(label, ctx, [_plan_desc(hourly, [], 1, fields=fields)], zero, -1, 3, False)
    return [fitting, choose, estimate]


def _small_cases() -> list[Case]:
    known = Case("appliance/scheduling/constants", constants, "The module constants.")
    known.call("constants")
    resample = Case(
        "appliance/scheduling/resample_power_to_slot_energy",
        resample_power_to_slot_energy,
        "resample_power_to_slot_energy: profiles of 10, 15, 20 and 60 minutes onto slots of "
        "15, 20 and 60 minutes, zeros, one value, intervals that do not divide, and every "
        "ValueError.",
    )
    profile = [200.0, 2000.0, 1800.0, 0.0, 100.0]
    for interval in (600.0, 900.0, 1200.0, 3600.0, 1234.5):
        for slot in (900.0, 1200.0, 3600.0, 7.0):
            resample.call(f"{interval} s onto {slot} s", profile, interval, slot)
    resample.call("one value", [1500.0], 10800.0, 3600.0)
    resample.call("zeros", [0.0, -0.0], 900.0, 900.0)
    resample.call("tiny interval", [1.0], 1e-12, 900.0)
    resample.call("an interval of 1e20 s", [1.0], 1e20, 1.0)
    resample.call("an interval and a slot of 1e-30 s", [1.0], 1e-30, 1e-30)
    resample.call("2**63 slots", [1.0], float(2**63), 1.0)
    resample.call("2**62 slots", [1.0], float(2**62), 1.0)
    # 2**53 and 2**59 slots of 8 bytes: 64 PiB and 4 EiB, which no machine maps.
    resample.call("2**53 slots of 15 minutes", [1.0], float(900 * 2**53), 900.0)
    resample.call("2**59 slots of 15 minutes", [1.0], float(900 * 2**59), 900.0)
    resample.call("an infinite total", [1.0, 1.0], 1.7e308, 1.0)
    resample.call("slots beyond the floats", [1.0], 1e300, 1e-300)
    for label, power, interval, slot in (
        ("empty", [], 900.0, 900.0),
        ("negative power", [-1.0], 900.0, 900.0),
        ("nan power", [NAN], 900.0, 900.0),
        ("infinite power", [INF], 900.0, 900.0),
        ("zero interval", [1.0], 0.0, 900.0),
        ("nan interval", [1.0], NAN, 900.0),
        ("infinite slot", [1.0], 900.0, INF),
        ("negative slot", [1.0], 900.0, -900.0),
    ):
        resample.call(label, power, interval, slot)
    allow = dtu_target._case(
        "appliance/scheduling/windows_allow_run",
        windows_allow_run,
        "_windows_allow_run: one window or windows together, windows of the days before, "
        "date, weekday and month restrictions, DST changes and durations of a day and more.",
    )
    ctx = _ctx("Europe/Berlin")
    sets = {
        "day": [_window((6, 0), 16)],
        "split": [_window((6, 0), 3), _window((9, 0), 3)],
        "gap": [_window((6, 0), 3), _window((9, 30), 3)],
        "night": [_window((22, 0), 8)],
        "sunday": [_window((6, 0), 16, day_of_week=6)],
        "date": [_window((1, 0), 3, date=_date((2024, 3, 31)))],
        "october": [_window((0, 0), 30, month=10)],
        "empty": [],
    }
    starts = {
        "06:30": _at(BERLIN, (2024, 6, 15, 6, 30, 0)),
        "spring 01:30": _at(BERLIN, (2024, 3, 31, 1, 30, 0)),
        "fall 23:30": _at(BERLIN, (2024, 10, 26, 23, 30, 0)),
        "sunday 07:00": _at(BERLIN, (2024, 6, 16, 7, 0, 0)),
        "stdlib": _dt((2024, 6, 15, 6, 30, 0), BERLIN, "stdlib"),
    }
    durations = {
        "4 h": _dur(hours=4),
        "1 s": _dur(seconds=1),
        "25 h": _dur(hours=25),
        "0 s": _dur(seconds=0),
    }
    for set_label, windows in sets.items():
        for start_label, start in starts.items():
            for dur_label, duration in durations.items():
                for merge in (False, True):
                    allow.call(
                        f"{set_label}, {start_label}, {dur_label}, merge {merge}",
                        ctx,
                        windows,
                        start,
                        duration,
                        merge,
                    )
    # A window of the day before that a zero duration lets end at its explicit end.
    allow.call(
        "23:00 to 02:00 by its end only, 00:00 UTC, 1 h, merge False",
        _ctx("UTC"),
        [_window((23, 0), end=(2, 0))],
        _at(UTC, (2024, 1, 1, 0, 0, 0)),
        _dur(hours=1),
        False,
    )
    return [known, resample, allow]


def _random_settings(rng: np.random.Generator, index: int) -> dict[str, Any]:
    mode = "DAILY" if rng.random() < 0.5 else "ONCE"
    fields: dict[str, Any] = {"schedule_mode": mode, "min_cycle_gap_h": int(rng.integers(0, 3))}
    if rng.random() < 0.5:
        fields["load_profile_power_w"] = [
            float(v) for v in rng.integers(0, 2500, int(rng.integers(1, 6)))
        ]
        fields["load_profile_interval_seconds"] = int(rng.choice([600, 900, 1200, 1800]))
        fields["duration_h"] = None
        fields["consumption_wh"] = None
    else:
        fields["duration_h"] = int(rng.integers(1, 4))
        fields["consumption_wh"] = int(rng.integers(500, 5000))
    cycles = int(rng.integers(1, 4))
    if rng.random() < 0.6:
        windows = []
        for cycle in range(cycles):
            for _ in range(int(rng.integers(1, 3))):
                windows.append(
                    _window(
                        (int(rng.integers(0, 24)), int(rng.choice([0, 30]))),
                        float(rng.choice([2.0, 4.0, 6.0, 9.0])),
                        value=float(cycle),
                    )
                )
        fields["cycle_time_windows"] = windows
    else:
        fields["num_cycles"] = cycles
    if rng.random() < 0.4:
        fields["time_windows"] = [
            _window((int(rng.integers(5, 10)), 0), float(rng.choice([10.0, 14.0])))
        ]
    if rng.random() < 0.3:
        fields["deadline_datetime"] = _pyd(BERLIN, (2024, 10, 27, int(rng.integers(12, 24)), 0, 0))
        fields["deadline_policy"] = "STRICT" if rng.random() < 0.5 else "BEST_EFFORT"
    return _appliance_settings(f"appliance_{index}", **fields)


def _sweep_case(rng: np.random.Generator) -> Case:
    case = dtu_target._case(
        "appliance/scheduling/household_sweep",
        household,
        "A seeded sweep of households of one to three random appliances on the fall DST day "
        "of Berlin, with random completed cycles, runs in progress and observations.",
    )
    ctx = _ctx("Europe/Berlin")
    for index in range(30):
        appliances = []
        for k in range(int(rng.integers(1, 4))):
            settings = _random_settings(rng, 10 * index + k)
            num = (
                len({w["value"] for w in settings["cycle_time_windows"]})
                if settings["cycle_time_windows"]
                else settings["num_cycles"]
            )
            started = None
            if rng.random() < 0.3:
                started = _at(
                    BERLIN, (2024, 10, 27, int(rng.integers(0, 4)), int(rng.integers(0, 60)), 0)
                )
            appliances.append(
                _appliance(
                    settings,
                    completed_cycles=int(rng.integers(0, num + 1)),
                    run_started=started,
                    allow_missing=bool(rng.random() < 0.8),
                )
            )
        slot_h = float(rng.choice([0.25, 0.5, 1.0]))
        hour = int(rng.integers(0, 6))
        slot0 = _at(BERLIN, (2024, 10, 27, hour, 0, 0))
        observation = _at(BERLIN, (2024, 10, 27, hour, int(rng.integers(0, 15)), 0))
        _call(
            case,
            f"random {index}",
            ctx,
            appliances,
            slot0,
            observation,
            slot_h,
            round(36 / slot_h),
            0,
            round(24 / slot_h),
            bool(rng.random() < 0.3),
        )
    return case


def record() -> list[Case]:
    """Return the cases of ``appliancescheduling``."""
    dtu_target._check_versions()
    rng = np.random.default_rng(SEED)
    with dtu_target._bundled_zone_data(), dtu_target._frozen_clock(), tw_target._quiet():
        return [
            *_small_cases(),
            *_direct_cases(),
            *_times_cases(),
            _now_case(),
            _wide_case(),
            *_review_cases(),
            *_household_cases(),
            _wide_household_case(),
            _sweep_case(rng),
        ]
