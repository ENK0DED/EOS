"""Tests of the interpretation of plan, solution and forecasts."""

from __future__ import annotations

from datetime import UTC, datetime, timedelta

import pytest

from custom_components.wattwerk.api import Plan
from custom_components.wattwerk.coordinator import failing_providers
from custom_components.wattwerk.models import (
    PlanData,
    as_float,
    config_value,
    device_schedules,
    energy_between,
    frame_series,
    parse_datetime,
    plan_totals,
    series_attribute,
    value_at,
)

from .conftest import body

NOW = datetime(2026, 12, 12, 19, 30, tzinfo=UTC)


def test_parse_and_float() -> None:
    """Date-times get a zone, numbers must be finite."""
    assert parse_datetime("2026-12-12T19:00:00") == datetime(2026, 12, 12, 19, tzinfo=UTC)
    assert parse_datetime("") is None
    assert parse_datetime("not a date") is None
    assert parse_datetime(None) is None
    assert as_float("1.5") == 1.5
    assert as_float(True) is None
    assert as_float("nan") is None
    assert as_float("x") is None


def test_schedules_of_recorded_plan() -> None:
    """Every device of the plan gets a schedule; the current step is found."""
    schedules = device_schedules(body("plan"))
    assert set(schedules) == {"battery1", "ev1", "dishwasher"}
    battery = schedules["battery1"]
    current = battery.current(NOW)
    assert current is not None
    assert current.mode == "SELF_CONSUMPTION"
    upcoming = battery.next_change(NOW)
    assert upcoming is not None
    assert upcoming.start > NOW
    assert (upcoming.mode, upcoming.factor) != (current.mode, current.factor)
    # The last step ends with the plan.
    assert battery.steps[-1].end == parse_datetime(body("plan")["valid_until"])
    # Merged segments never have two equal neighbours.
    segments = battery.segments()
    assert all(
        (a.mode, a.factor) != (b.mode, b.factor)
        for a, b in zip(segments, segments[1:], strict=False)
    )


def test_schedule_edge_cases() -> None:
    """Instructions without time or device are skipped; a switch to a mode is found."""
    plan: Plan = {
        "id": "p",
        "valid_until": None,
        "instructions": [
            {
                "resource_id": "a",
                "execution_time": "2026-12-12T19:00:00Z",
                "operation_mode_id": "RUN",
            },
            {
                "resource_id": "a",
                "execution_time": "2026-12-12T20:00:00Z",
                "operation_mode_id": "RUN",
            },
            {
                "resource_id": "a",
                "execution_time": "2026-12-12T21:00:00Z",
                "operation_mode_id": "OFF",
            },
            {
                "resource_id": "a",
                "execution_time": "2026-12-12T22:00:00Z",
                "operation_mode_id": "RUN",
            },
            {"resource_id": "", "execution_time": "2026-12-12T19:00:00Z"},
            {"resource_id": "b"},
        ],
    }
    schedule = device_schedules(plan)["a"]
    assert schedule.steps[-1].end is None
    assert schedule.current(NOW - timedelta(hours=1)) is None
    run = schedule.next_with_mode(NOW, "RUN")
    assert run is not None
    assert run.start == datetime(2026, 12, 12, 22, tzinfo=UTC)
    assert schedule.next_change(NOW).mode == "OFF"
    assert [step.mode for step in schedule.segments()] == ["RUN", "OFF", "RUN"]
    assert device_schedules(None) == {}


def test_series_helpers() -> None:
    """Slots, values, energies and attributes of a series."""
    frame = body("prediction_dataframe")
    pv = frame_series(frame, "pvforecast_ac_power")
    assert pv
    assert all(point.end > point.start for point in pv)
    assert value_at(pv, pv[0].start) == pv[0].value
    assert value_at(pv, pv[-1].end) is None
    energy = energy_between(pv, pv[0].start, pv[-1].end)
    assert energy == pytest.approx(sum(point.value for point in pv))  # hourly: W equals Wh
    attribute = series_attribute(pv[:2], 2.0)
    assert attribute[0]["value"] == pv[0].value * 2
    assert frame_series(None, "x") == []
    single = frame_series({"data": {"2026-12-12T19:00:00Z": {"x": 1}}}, "x")
    assert single[0].end - single[0].start == timedelta(hours=1)


def test_plan_totals() -> None:
    """Savings are the grid-only costs minus the net costs."""
    totals = plan_totals(body("solution"))
    assert totals.costs is not None
    assert totals.revenue is not None
    assert totals.net_costs == totals.costs - totals.revenue
    assert totals.grid_only_costs is not None and totals.grid_only_costs > 0
    assert totals.savings == totals.grid_only_costs - totals.net_costs
    assert plan_totals(None).savings is None


def test_plan_data() -> None:
    """Validity, warnings and last run of the plan data."""
    data = PlanData(health=body("health"), plan=body("plan"), details=body("optimizer_details"))
    assert data.plan_valid(NOW)
    assert not data.plan_valid(NOW + timedelta(days=2))
    assert not PlanData(health={}).plan_valid(NOW)
    assert data.reported_run == parse_datetime(
        body("health")["energy-management"]["last_run_datetime"]
    )
    assert data.last_run == parse_datetime(body("plan")["generated_at"])
    assert PlanData(health=body("health_never_run")).last_run is None
    assert isinstance(data.warnings(), list)


def test_config_value() -> None:
    """Values are found by path, missing ones are None."""
    config = {"a": {"b": [1, {"c": 2}]}}
    assert config_value(config, "a/b/1/c") == 2
    assert config_value(config, "a/b/5") is None
    assert config_value(config, "a/x/y") is None
    assert config_value(None, "a") is None


def test_failing_providers() -> None:
    """The recorded log reports the broken price provider."""
    entries = body("log_provider_failing")
    assert failing_providers(entries, datetime(2026, 1, 1, tzinfo=UTC)) == {"ElecPriceImport"}
    assert failing_providers(entries, datetime(2030, 1, 1, tzinfo=UTC)) == set()
    assert failing_providers([{"record": None}, {"record": {"level": "x"}}], NOW) == set()


@pytest.mark.parametrize(
    ("valid_from", "valid_until", "expected"),
    [
        ("2026-12-12T21:30:00Z", "2026-12-13T00:30:00Z", False),  # starts in two hours
        ("2026-12-12T18:00:00Z", "2026-12-12T19:30:00Z", False),  # ended right now
        ("2026-12-12T19:30:00Z", "2026-12-12T20:30:00Z", True),  # starts right now
        ("2026-12-12T18:00:00Z", "2026-12-12T20:00:00Z", True),
    ],
)
def test_plan_valid_window(valid_from: str, valid_until: str, expected: bool) -> None:
    """A plan counts only inside its window, also without instructions."""
    plan: Plan = {
        "id": "p",
        "generated_at": "2026-12-12T19:00:00Z",
        "valid_from": valid_from,
        "valid_until": valid_until,
        "instructions": [],
    }
    data = PlanData(health={}, plan=plan)
    assert data.plan_valid(NOW) is expected


def test_mode_changes_at_the_exact_instant() -> None:
    """A step holds from its start (inclusive) until the next one (exclusive)."""
    schedule = device_schedules(body("plan"))["battery1"]
    change = datetime(2026, 12, 13, 6, tzinfo=UTC)
    before = schedule.current(change - timedelta(microseconds=1))
    at = schedule.current(change)
    assert before is not None and before.mode == "SELF_CONSUMPTION"
    assert at is not None and at.mode == "NON_EXPORT"
    upcoming = schedule.next_change(change - timedelta(microseconds=1))
    assert upcoming is not None and upcoming.start == change
    after = schedule.next_change(change)
    assert after is None or after.start > change
