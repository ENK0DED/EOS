"""Interpretation of the server's plan, solution and forecasts.

Pure functions without Home Assistant state, so that they are easy to test.
"""

from __future__ import annotations

from collections.abc import Mapping
from dataclasses import dataclass, field
from datetime import datetime, timedelta
import math
from typing import Any

from homeassistant.util import dt as dt_util

from .api import DataFrame, Health, Instruction, Plan, Solution


def parse_datetime(value: Any) -> datetime | None:
    """Parse an ISO date-time of the server into an aware datetime.

    Args:
        value: ISO 8601 text; a value without offset is taken as UTC.

    Returns:
        The date-time, or None if the value is empty or invalid.
    """
    if not isinstance(value, str) or not value:
        return None
    parsed = dt_util.parse_datetime(value)
    if parsed is None:
        return None
    if parsed.tzinfo is None:
        parsed = parsed.replace(tzinfo=dt_util.UTC)
    return parsed


def as_float(value: Any) -> float | None:
    """Return a finite float or None.

    Args:
        value: Number, numeric text or anything else.
    """
    if isinstance(value, bool) or value is None:
        return None
    try:
        number = float(value)
    except (TypeError, ValueError):
        return None
    return number if math.isfinite(number) else None


@dataclass(frozen=True, slots=True)
class Step:
    """One instruction of a device, with the time it ends."""

    start: datetime
    end: datetime | None
    mode: str
    factor: float | None
    instruction: Instruction


@dataclass(frozen=True, slots=True)
class DeviceSchedule:
    """The plan of one device: its instructions in time order."""

    resource_id: str
    steps: tuple[Step, ...]

    def current(self, now: datetime) -> Step | None:
        """Return the step in force at ``now``.

        Args:
            now: Moment to look at.
        """
        for step in self.steps:
            if step.start <= now and (step.end is None or now < step.end):
                return step
        return None

    def next_change(self, now: datetime) -> Step | None:
        """Return the first step after ``now`` that changes mode or factor.

        Args:
            now: Moment to look at.
        """
        current = self.current(now)
        for step in self.steps:
            if step.start <= now:
                continue
            if current is None or (step.mode, step.factor) != (current.mode, current.factor):
                return step
        return None

    def next_with_mode(self, now: datetime, mode: str) -> Step | None:
        """Return the first step after ``now`` that switches to the given mode.

        A step that continues the mode of the step before it is not a switch.

        Args:
            now: Moment to look at.
            mode: Operation mode, e.g. ``RUN``.
        """
        for index, step in enumerate(self.steps):
            if (
                step.start > now
                and step.mode == mode
                and (index == 0 or self.steps[index - 1].mode != mode)
            ):
                return step
        return None

    def segments(self) -> list[Step]:
        """Return the steps with consecutive equal modes and factors merged."""
        merged: list[Step] = []
        for step in self.steps:
            if (
                merged
                and (merged[-1].mode, merged[-1].factor) == (step.mode, step.factor)
                and merged[-1].end == step.start
            ):
                last = merged[-1]
                merged[-1] = Step(last.start, step.end, last.mode, last.factor, last.instruction)
            else:
                merged.append(step)
        return merged


def device_schedules(plan: Plan | None) -> dict[str, DeviceSchedule]:
    """Split a plan into the schedules of its devices.

    An instruction holds until the next instruction of the same device; the last one
    holds until the end of the plan (``valid_until``), or without end.

    Args:
        plan: The plan, or None.

    Returns:
        Schedules by resource id.
    """
    if not plan:
        return {}
    plan_end = parse_datetime(plan.get("valid_until"))
    by_resource: dict[str, list[tuple[datetime, Instruction]]] = {}
    for instruction in plan.get("instructions") or []:
        resource_id = instruction.get("resource_id") or instruction.get("actuator_id")
        start = parse_datetime(instruction.get("execution_time"))
        if not resource_id or start is None:
            continue
        by_resource.setdefault(resource_id, []).append((start, instruction))
    schedules: dict[str, DeviceSchedule] = {}
    for resource_id, items in by_resource.items():
        items.sort(key=lambda item: item[0])
        steps: list[Step] = []
        for index, (start, instruction) in enumerate(items):
            end = items[index + 1][0] if index + 1 < len(items) else plan_end
            steps.append(
                Step(
                    start=start,
                    end=end,
                    mode=str(instruction.get("operation_mode_id") or "UNKNOWN"),
                    factor=as_float(instruction.get("operation_mode_factor")),
                    instruction=instruction,
                )
            )
        schedules[resource_id] = DeviceSchedule(resource_id, tuple(steps))
    return schedules


@dataclass(frozen=True, slots=True)
class Point:
    """One value of a series, valid from ``start`` until ``end``."""

    start: datetime
    end: datetime
    value: float


def frame_series(frame: DataFrame | None, column: str) -> list[Point]:
    """Return one column of a server data frame as a series.

    The length of a slot is the distance to the next row; the last row takes the
    length of the one before (one hour if the frame has a single row).

    Args:
        frame: Data frame as the server serializes it.
        column: Column name.

    Returns:
        Points in time order, rows without a value left out.
    """
    if not frame:
        return []
    rows: list[tuple[datetime, Any]] = []
    for key, row in (frame.get("data") or {}).items():
        start = parse_datetime(key)
        if start is not None and isinstance(row, Mapping):
            rows.append((start, row.get(column)))
    rows.sort(key=lambda item: item[0])
    points: list[Point] = []
    for index, (start, raw) in enumerate(rows):
        if index + 1 < len(rows):
            end = rows[index + 1][0]
        elif index > 0:
            end = start + (start - rows[index - 1][0])
        else:
            end = start + timedelta(hours=1)
        value = as_float(raw)
        if value is not None:
            points.append(Point(start, end, value))
    return points


def value_at(points: list[Point], now: datetime) -> float | None:
    """Return the value of the slot that contains ``now``.

    Args:
        points: Series in time order.
        now: Moment to look at.
    """
    for point in points:
        if point.start <= now < point.end:
            return point.value
    return None


def energy_between(
    points: list[Point],
    start: datetime,
    end: datetime,
    delivered: tuple[datetime, datetime] | None = None,
) -> float | None:
    """Return the energy [Wh] of a power series [W] between two moments.

    Durations are measured in UTC, so a local day of 23 or 25 hours has 23 or 25
    hours.

    Args:
        points: Power series in time order, slots without overlap.
        start: Begin of the period.
        end: End of the period (exclusive).
        delivered: Span with values the provider delivered; values outside it (filled
            in by the server) do not count. None counts every value.

    Returns:
        The energy, or None when the series does not cover the whole period: a
        missing forecast is no zero.
    """
    start, end = start.astimezone(dt_util.UTC), end.astimezone(dt_util.UTC)
    first, last = (start, end) if delivered is None else delivered
    total = 0.0
    covered = 0.0
    for point in points:
        overlap_start = max(
            point.start.astimezone(dt_util.UTC), start, first.astimezone(dt_util.UTC)
        )
        overlap_end = min(point.end.astimezone(dt_util.UTC), end, last.astimezone(dt_util.UTC))
        if overlap_end > overlap_start:
            seconds = (overlap_end - overlap_start).total_seconds()
            covered += seconds
            total += point.value * seconds / 3600.0
    if covered < (end - start).total_seconds() - 1e-6:
        return None
    return total


def delivered_span(series: Any) -> tuple[datetime, datetime] | None:
    """Return the span a raw series of the server has values for.

    The raw series (``GET /v1/prediction/series`` without ``processing``) holds only
    the values the provider delivered; the data frame fills the hours around them.
    The last value counts for as long as the distance to the value before it.

    Args:
        series: Raw series as the server serializes it (``data`` by date-time).

    Returns:
        Start and end (exclusive), or None with fewer than two values.
    """
    data = series.get("data") if isinstance(series, Mapping) else None
    if not isinstance(data, Mapping):
        return None
    times = sorted(
        moment
        for key, value in data.items()
        if as_float(value) is not None and (moment := parse_datetime(key)) is not None
    )
    if len(times) < 2:
        return None
    return times[0], times[-1] + (times[-1] - times[-2])


def series_attribute(points: list[Point], scale: float = 1.0) -> list[dict[str, Any]]:
    """Return a series in the form chart cards read from an attribute.

    Args:
        points: Series in time order.
        scale: Factor applied to every value.

    Returns:
        A list of ``{"start", "end", "value"}`` with ISO date-times.
    """
    return [
        {
            "start": point.start.isoformat(),
            "end": point.end.isoformat(),
            "value": round(point.value * scale, 6),
        }
        for point in points
    ]


@dataclass(frozen=True, slots=True)
class PlanTotals:
    """Costs and savings of the optimization solution."""

    costs: float | None
    revenue: float | None
    net_costs: float | None
    grid_only_costs: float | None
    savings: float | None
    losses_wh: float | None


def plan_totals(solution: Solution | None) -> PlanTotals:
    """Compute costs and savings of a solution.

    Savings are the costs of buying all consumption of the solution from the grid at
    the forecast price, minus the net costs of the solution (costs minus revenue).

    Args:
        solution: The optimization solution, or None.
    """
    if not solution:
        return PlanTotals(None, None, None, None, None, None)
    costs = as_float(solution.get("total_costs_amt"))
    revenue = as_float(solution.get("total_revenues_amt"))
    net = costs - revenue if costs is not None and revenue is not None else None
    load = {
        point.start: point.value
        for point in frame_series(solution.get("solution"), "load_energy_wh")
    }
    price = {
        point.start: point.value
        for point in frame_series(solution.get("prediction"), "elec_price_amt_kwh")
    }
    grid_only: float | None = None
    if load and price:
        grid_only = sum(
            energy / 1000.0 * price[start] for start, energy in load.items() if start in price
        )
    savings = grid_only - net if grid_only is not None and net is not None else None
    return PlanTotals(
        costs=costs,
        revenue=revenue,
        net_costs=net,
        grid_only_costs=grid_only,
        savings=savings,
        losses_wh=as_float(solution.get("total_losses_energy_wh")),
    )


@dataclass(slots=True)
class PlanData:
    """Everything the plan coordinator fetched from the server."""

    health: Health
    plan: Plan | None = None
    solution: Solution | None = None
    details: dict[str, Any] | None = None
    thermal_plans: list[dict[str, Any]] = field(default_factory=list)
    forecasts: DataFrame | None = None
    #: Forecast kinds whose provider fails, with the reason.
    provider_problems: dict[str, str] = field(default_factory=dict)
    fetched_at: datetime | None = None
    schedules: dict[str, DeviceSchedule] = field(default_factory=dict)
    #: Span with values the provider delivered, by prediction key (daily totals only).
    delivered: dict[str, tuple[datetime, datetime]] = field(default_factory=dict)

    @property
    def reported_run(self) -> datetime | None:
        """Time of the last run as the health of the server reports it.

        None before the first run. Older servers report the current time
        then, so it means a new run only while a plan exists.
        """
        return parse_datetime((self.health.get("energy-management") or {}).get("last_run_datetime"))

    @property
    def last_run(self) -> datetime | None:
        """Time of the last successful optimization: when its plan was made.

        None when the server has no plan or solution, i.e. has never optimized.
        """
        for document in (self.plan, self.solution):
            if document and (generated := parse_datetime(document.get("generated_at"))):
                return generated
        return None

    def forecast(self, key: str) -> list[Point]:
        """Return a forecast series by prediction key.

        Args:
            key: Prediction key.
        """
        return frame_series(self.forecasts, key)

    def solution_series(self, column: str) -> list[Point]:
        """Return a column of the solution.

        Args:
            column: Column name, e.g. ``battery1_soc_factor``.
        """
        return frame_series((self.solution or {}).get("solution"), column)

    def window_boundaries(self) -> list[datetime]:
        """Return the moments at which a validity window starts or ends.

        These are the start and end of the plan and of the steps of its devices, the
        issue and end of each thermal lease and the bounds of its intervals: at each of
        them an entity can change without new data.
        """
        moments: list[datetime | None] = [
            step.start for schedule in self.schedules.values() for step in schedule.steps
        ]
        if self.plan:
            moments += [
                parse_datetime(self.plan.get("valid_from")),
                parse_datetime(self.plan.get("valid_until")),
            ]
        for plan in self.thermal_plans:
            moments += [
                parse_datetime(plan.get("issued_at")),
                parse_datetime(plan.get("valid_until")),
            ]
            for interval in plan.get("intervals") or []:
                if isinstance(interval, Mapping):
                    moments += [
                        parse_datetime(interval.get("start_datetime")),
                        parse_datetime(interval.get("end_datetime")),
                    ]
        return sorted(moment for moment in moments if moment is not None)

    def plan_valid(self, now: datetime) -> bool:
        """Return whether a plan exists and ``now`` is inside its validity window.

        Args:
            now: Moment to look at.
        """
        if not self.plan:
            return False
        valid_from = parse_datetime(self.plan.get("valid_from"))
        valid_until = parse_datetime(self.plan.get("valid_until"))
        if valid_from is not None and now < valid_from:
            return False
        return valid_until is None or now < valid_until

    def schedule(self, device_id: str | None, now: datetime) -> DeviceSchedule | None:
        """Return the schedule of a device while the plan is in force.

        Args:
            device_id: Device id of the server.
            now: Moment to look at.

        Returns:
            The schedule, or None outside the validity window of the plan.
        """
        if not self.plan_valid(now):
            return None
        return self.schedules.get(device_id or "")

    def warnings(self) -> list[dict[str, Any]]:
        """Return the warnings of the optimizer for the last run."""
        raw = (self.details or {}).get("warnings") or []
        return [warning for warning in raw if isinstance(warning, dict)]


def list_index(part: str, length: int) -> int | None:
    """Return a path part as the index into a list, None if it is none.

    Only plain ASCII digits name an index, and only below the length of the list:
    no sign, no other digits (``²``), and no number longer than the length allows,
    which ``int`` would refuse or take long to read.

    Args:
        part: One part of a ``/``-separated path.
        length: Length of the list.
    """
    if not (part.isascii() and part.isdigit()) or len(part) > len(str(length)):
        return None
    index = int(part)
    return index if index < length else None


def config_value(config: Mapping[str, Any] | None, path: str) -> Any:
    """Return a value of the configuration by ``/``-separated path.

    Args:
        config: Configuration document.
        path: Path, e.g. ``devices/batteries/battery1/min_soc_percentage``.

    Returns:
        The value, or None if the path does not exist.
    """
    node: Any = config
    for part in path.split("/"):
        if isinstance(node, Mapping):
            node = node.get(part)
        elif isinstance(node, list) and (index := list_index(part, len(node))) is not None:
            node = node[index]
        else:
            return None
    return node


#: First parts of ``/v1/config/...`` that are endpoints of their own, not settings.
RESERVED_CONFIG_PATHS = frozenset({"file", "reset", "revert", "backup"})


def is_settings_path(config: Mapping[str, Any] | None, path: str) -> bool:
    """Return whether a path names an existing setting of a configuration.

    Reserved endpoints (``file``, ``reset``, ``revert``, ``backup``), empty, ``.`` and
    ``..`` segments are no settings.

    Args:
        config: Configuration document as read from the server.
        path: ``/``-separated path.
    """
    parts = path.strip().strip("/").split("/")
    if not config or any(part in ("", ".", "..") for part in parts):
        return False
    if parts[0] in RESERVED_CONFIG_PATHS:
        return False
    node: Any = config
    for part in parts:
        if isinstance(node, Mapping) and part in node:
            node = node[part]
        elif isinstance(node, list) and (index := list_index(part, len(node))) is not None:
            node = node[index]
        else:
            return False
    return True
