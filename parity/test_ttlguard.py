"""Tests of the guard that keeps the timed recordings of the profile store independent of load."""

from typing import Any

import pytest

from parity.targets import profilestore as target

TTL = 1.0


def test_waits_too_close_to_the_time_to_live_are_refused() -> None:
    target._check_waits([0.0, 0.4, 1.1, 2.3], TTL)
    for close in (0.75, 0.9, 1.0, 1.04):
        with pytest.raises(ValueError, match="too close to the time to live"):
            target._check_waits([0.0, close], TTL)


def test_a_timeline_slower_than_its_waits_allow_is_refused() -> None:
    # Live by the waits (0.4 s apart), but 0.96 s from the start of one to the end of the
    # other: the entry may have expired.
    with pytest.raises(target._TooSlow, match="steps 0 to 1 took 0.960 s"):
        target._check_timeline([(0.0, 10.0, 10.01), (0.4, 10.9, 10.96)], TTL)
    # Within the time to live less the safety margin.
    target._check_timeline([(0.0, 10.0, 10.01), (0.4, 10.4, 10.94)], TTL)
    # Expired by the waits: real time can only be longer.
    target._check_timeline([(0.0, 10.0, 10.01), (1.1, 11.2, 13.0)], TTL)


def test_a_slow_attempt_runs_again() -> None:
    runs: list[int] = []
    slow = [(0.0, 0.0, 0.0), (0.0, 0.0, 5.0)]
    fast = [(0.0, 0.0, 0.0), (0.0, 0.0, 0.01)]

    def run() -> tuple[str, list[tuple[float, float, float]], float]:
        runs.append(len(runs))
        return f"attempt {len(runs)}", slow if len(runs) < 3 else fast, TTL

    assert target._with_attempts("test", run) == "attempt 3"
    assert len(runs) == 3


def test_attempts_are_bounded() -> None:
    runs: list[int] = []

    def run() -> tuple[str, list[tuple[float, float, float]], float]:
        runs.append(len(runs))
        return "slow", [(0.0, 0.0, 0.0), (0.0, 0.0, 5.0)], TTL

    with pytest.raises(RuntimeError, match="too busy to record it in 5 attempts"):
        target._with_attempts("test", run)
    assert len(runs) == target.TTL_ATTEMPTS


def test_a_scenario_runs_again_after_a_slow_attempt(monkeypatch: pytest.MonkeyPatch) -> None:
    attempts: list[float] = []

    def once(
        layout: str, steps: list[list[Any]], ttl: float
    ) -> tuple[list[dict[str, Any]], list[tuple[float, float, float]]]:
        attempts.append(ttl)
        end = 5.0 if len(attempts) == 1 else 0.01
        return [{"ok": len(attempts)}], [(0.0, 0.0, 0.0), (0.0, 0.0, end)]

    monkeypatch.setattr(target, "_scenario_once", once)
    assert target.scenario("temporary", [["recent_ttl", 2.0], ["list", "battery"]]) == [{"ok": 2}]
    assert attempts == [2.0, 2.0]


def test_recent_ttl_is_a_first_step_only() -> None:
    with pytest.raises(ValueError, match="first step only"):
        target.scenario("temporary", [["list", "battery"], ["recent_ttl", 2.0]])


def test_a_cache_sequence_runs_on_cachebox() -> None:
    ops: list[list[Any]] = [["set", 1, 10], ["get", 1], ["get", 2], ["len"], ["clear"], ["len"]]
    assert target.ttl_cache(4, 60.0, ops) == [None, 10, None, 1, None, 0]
