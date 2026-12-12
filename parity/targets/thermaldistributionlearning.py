"""Golden cases of ``akkudoktoreos/thermal/thermaldistributionlearning.py``.

Room and water samples are tables as in ``parity.targets.thermallearning``; ``now`` is an
encoded date-time and ``parameters`` holds the keyword arguments (``maximum_steps`` left out:
its default). The histories are a room near 21 °C and loop water that a source heats in
blocks, at 15-minute and one-minute steps, with gaps, duplicates and shuffled order.
"""

import datetime
import zoneinfo
from typing import Any

import numpy as np

from akkudoktoreos.thermal import thermaldistributionlearning as tdl
from parity.case import Case
from parity.pydantictimecodec import decode, encode, instance_outcome
from parity.targets.datetimeutil import _bundled_zone_data, _frozen_clock
from parity.targets.thermallearning import T0, US, _dt, _perturb, _samples, _table


def estimate_emitter_temperature(
    room: dict[str, Any], water: dict[str, Any], now: Any, parameters: dict[str, Any]
) -> dict[str, Any]:
    """``estimate_emitter_temperature``: the outcome of the estimate.

    A parameter that is an int beyond 64 bits arrives as its decimal digits.
    """
    numbers = {key: int(value) if isinstance(value, str) else value
               for key, value in parameters.items()}  # fmt: skip
    estimate = tdl.estimate_emitter_temperature(
        _samples(room) or [], _samples(water) or [], now=decode(now, {}), **numbers
    )
    return instance_outcome(estimate)


def _digits(value: int) -> int | str:
    """An int as the case passes it: its decimal digits beyond 64 bits."""
    return value if -(2**63) <= value < 2**63 else str(value)


def _histories(seed: int, hours: float, step: int, zone: Any) -> dict[str, dict[str, Any]]:
    rng = np.random.default_rng(seed)
    n = int(hours * 3600 // step) + 1
    t = np.arange(n) * step
    room = 21.0 + 0.6 * np.sin(2 * np.pi * t / 86400) + rng.normal(0.0, 0.05, n)
    on = rng.random(n * step // 3600 + 2) < 0.5
    water = np.where(on[t // 3600], 38.0, 26.0) + rng.normal(0.0, 0.4, n)
    us = (T0 + t) * US
    return {
        "room": _table("room", us, np.round(room, 2), zone),
        "water": _table("water", us.copy(), np.round(water, 1), zone),
    }


PARAMETERS: dict[str, Any] = {
    "capacity_j_per_k": 320000.0,
    "water_conductance_w_per_k": 410.0,
    "room_conductance_w_per_k": 155.0,
    "minimum_temperature_c": 10.0,
    "maximum_temperature_c": 60.0,
    "maximum_initial_uncertainty_c": 0.5,
    "max_age_seconds": 1200,
    "minimum_history_hours": 2.0,
}


def _case() -> Case:
    case = Case(
        "thermaldistributionlearning/estimate_emitter_temperature",
        estimate_emitter_temperature,
        "The exact zero-order-hold emitter interval over room and water histories with gaps, "
        "duplicates and shuffled entries, and every refusal.",
    )
    utc, berlin = datetime.timezone.utc, zoneinfo.ZoneInfo("Europe/Berlin")
    hours = 12.0
    h = _histories(51, hours, 900, berlin)
    end = hours * 3600

    def call(label: str, hist: dict[str, Any], now: Any = None, **changes: Any) -> None:
        parameters = {**PARAMETERS, **changes}
        parameters = {key: value for key, value in parameters.items() if value is not ...}
        moment = _dt(end + 120, utc) if now is None else now
        case.call(label, hist["room"], hist["water"], moment, parameters)

    call("clean", h)
    call("clean steps", h, maximum_steps=20000)
    call("at a sample", h, now=_dt(end, berlin))
    call("no room conductance", h, room_conductance_w_per_k=0.0)
    call("int parameters", h, capacity_j_per_k=320000, minimum_temperature_c=10,
         minimum_history_hours=2)  # fmt: skip
    call("tight lease", h, max_age_seconds=900)
    call("short lease", h, max_age_seconds=600)
    call("step budget", h, maximum_steps=10)
    # The history has 96 segments: a budget of 96 passes, 95 fails.
    call("step budget 97", h, maximum_steps=97)
    call("step budget 96, the segment count", h, maximum_steps=96)
    call("step budget 95", h, maximum_steps=95)
    for label, changes in (
        ("nan capacity", {"capacity_j_per_k": float("nan")}),
        ("inf maximum", {"maximum_temperature_c": float("inf")}),
        ("bool conductance", {"water_conductance_w_per_k": True}),
        ("zero capacity", {"capacity_j_per_k": 0.0}),
        ("zero water conductance", {"water_conductance_w_per_k": 0.0}),
        ("negative room conductance", {"room_conductance_w_per_k": -1.0}),
        ("equal bounds", {"minimum_temperature_c": 60.0}),
        ("zero uncertainty", {"maximum_initial_uncertainty_c": 0.0}),
        ("zero history", {"minimum_history_hours": 0.0}),
        ("zero steps", {"maximum_steps": 0}),
        ("bool steps", {"maximum_steps": True}),
        ("float steps", {"maximum_steps": 20000.0}),
        ("zero lease", {"max_age_seconds": 0}),
        ("history too short", {"minimum_history_hours": 12.5}),
        ("uncertainty too high", {"capacity_j_per_k": 2.0e8}),
        ("14.7 K uncertainty exceeds 5 K limit", {"capacity_j_per_k": 2.0e7,
                                                  "maximum_initial_uncertainty_c": 5.0}),
        # The remaining width is 14.705668113650518 K: a limit 5e-11 K below it passes by
        # the 1e-10 K allowance, 2e-10 K below it fails.
        ("uncertainty 5e-11 K over its limit", {
            "capacity_j_per_k": 2.0e7,
            "maximum_initial_uncertainty_c": 14.705668113650518 - 5e-11}),
        ("uncertainty 2e-10 K over its limit", {
            "capacity_j_per_k": 2.0e7,
            "maximum_initial_uncertainty_c": 14.705668113650518 - 2e-10}),
        ("outside bounds", {"maximum_temperature_c": 22.0}),
        # Ints beyond 2**53: Python adds two int conductances exactly and compares int
        # bounds exactly, where their floats round together.
        ("int conductances beyond 2**53", {"water_conductance_w_per_k": 2**53 + 1,
                                           "room_conductance_w_per_k": 1,
                                           "capacity_j_per_k": 1e19}),
        ("float conductances beyond 2**53", {"water_conductance_w_per_k": float(2**53 + 1),
                                             "room_conductance_w_per_k": 1.0,
                                             "capacity_j_per_k": 1e19}),
        ("int bounds beyond 2**53", {"minimum_temperature_c": 2**53,
                                     "maximum_temperature_c": 2**53 + 1}),
        ("int bound beyond the float range", {"maximum_temperature_c": str(10**400)}),
        # Leases and budgets beyond 64 bits: compared exactly, the lease added to the
        # timestamps as a float.
        ("lease 2**63", {"max_age_seconds": str(2**63)}),
        ("lease 10**30", {"max_age_seconds": str(10**30)}),
        ("lease beyond the float range", {"max_age_seconds": str(10**400)}),
        ("negative lease beyond 64 bits", {"max_age_seconds": str(-(10**30))}),
        ("budget 2**63", {"maximum_steps": str(2**63)}),
        ("budget 10**30", {"maximum_steps": str(10**30)}),
        ("negative budget beyond 64 bits", {"maximum_steps": str(-(2**63) - 1)}),
    ):  # fmt: skip
        call(label, h, **changes)
    # The sum of two int conductances stays an int until the first segment with both
    # inputs held divides by it: with one sample each at `now` no segment runs and the
    # history check refuses first; a second later the division converts the sum, beyond
    # the float range. Their floats are 1e308 each, whose float sum is inf.
    single = _histories(51, 0, 900, utc)
    for seconds in (0, 1):
        for kind, conductance in (("int", str(10**308)), ("float", float(10**308))):
            call(f"{kind} conductances 10**308 at {seconds} s", single, now=_dt(seconds, utc),
                 water_conductance_w_per_k=conductance, room_conductance_w_per_k=conductance)  # fmt: skip
    three = _histories(51, 3, 900, utc)
    at = _dt(3 * 3600 + 120, utc)
    # Ints for the reals that Python converts in float arithmetic, beyond 64 bits as digits;
    # 10**400 fails the finiteness check, and the history hours times 3600 stay an int:
    # 10**305 * 3600 is beyond the float range.
    for name in ("capacity_j_per_k", "maximum_initial_uncertainty_c", "minimum_history_hours"):
        for label, value in (("2**53 + 1", 2**53 + 1), ("2**63", str(2**63)),
                             ("10**30", str(10**30)), ("10**305", str(10**305)),
                             ("10**400", str(10**400))):  # fmt: skip
            call(f"int {name} {label}", three, now=at, **{name: value})
    # The finiteness check runs in the order of the parameters: a nan conductance refuses
    # before the limits beyond the float range convert.
    for name in ("maximum_initial_uncertainty_c", "minimum_history_hours"):
        call(f"nan water conductance before int {name} 10**400", three, now=at,
             water_conductance_w_per_k=float("nan"), **{name: str(10**400)})  # fmt: skip
    # The final bounds check compares the float temperature with int bounds exactly: water
    # held at 2**53 °C lies below a minimum of 2**53 + 1, whose float is 2**53.
    for label, value in (("2**53", 2**53), ("-2**53", -(2**53)), ("2**63", 2**63)):
        constant = _histories(51, 3, 900, utc)
        constant["water"]["values"][:] = float(value)
        call(f"water at {label} °C below an int minimum {label} + 1", constant, now=at,
             minimum_temperature_c=_digits(value + 1),
             maximum_temperature_c=_digits(value + 10000), room_conductance_w_per_k=0,
             water_conductance_w_per_k=1, capacity_j_per_k=0.1)  # fmt: skip
    messy = {
        "room": _perturb(52, h["room"], gaps=((20, 3),), duplicates=5, shuffle=True),
        "water": _perturb(53, h["water"], duplicates=4, shuffle=True),
    }  # fmt: skip
    call("messy", messy, minimum_history_hours=1.0)
    call("messy short history", messy, minimum_history_hours=6.0)
    invalid = {**h, "room": _perturb(58, h["room"], invalid=2, shuffle=True)}
    call("invalid room samples", invalid)
    late = {**h, "water": _perturb(54, h["water"], gaps=((25, 3),))}
    call("gap", late)
    stale = {**h, "water": _perturb(55, h["water"], gaps=((len(h["water"]["us"]) - 2, 2),))}
    call("stale water", stale)
    empty = _table("room", np.zeros(0, dtype=np.int64), np.zeros(0), utc)
    call("no room", {**h, "room": empty})
    call("naive now", h, now=encode(datetime.datetime(2024, 1, 15, 12, 2)))
    minute = _histories(56, 4.0, 60, utc)
    jitter = np.random.default_rng(57).integers(-25, 25, len(minute["water"]["us"])) * US
    minute["water"] = {**minute["water"], "us": minute["water"]["us"] + jitter}
    case.call("one minute", minute["room"], minute["water"], _dt(4 * 3600 + 7.5, utc),
              {**PARAMETERS, "max_age_seconds": 120})  # fmt: skip
    case.call("one minute budget", minute["room"], minute["water"], _dt(4 * 3600 + 7.5, utc),
              {**PARAMETERS, "max_age_seconds": 120, "maximum_steps": 400})  # fmt: skip
    # Near the epoch a sample time plus the lease misses the next sample by an ulp, which
    # the 1e-9 of the lease absorbs.
    epoch = {
        name: _table(name, np.arange(40) * 900 * US + 100_000, values, utc)
        for name, values in (("room", np.full(40, 21.0)), ("water", np.full(40, 35.0)))
    }
    case.call("near the epoch", epoch["room"], epoch["water"],
              encode(datetime.datetime.fromtimestamp(39 * 900 + 0.2, utc)),
              {**PARAMETERS, "max_age_seconds": 900})  # fmt: skip
    return case


def record() -> list[Case]:
    """Record the cases of the emitter observation."""
    with _bundled_zone_data(), _frozen_clock():
        return [_case()]
