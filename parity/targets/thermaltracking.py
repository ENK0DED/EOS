"""Golden cases of ``thermal/thermaltracking.py``.

``propose`` runs a sequence of steps on one ``ThermalTrackingPolicy`` and records, after
each, its outcome (``value``: the encoded proposal, or ``error``: ``[class, message]``) and
the policy's state (``vars(policy)`` encoded). Each step passes the settings, the request
and the clock ``now``, so the clock moves between steps. Settings, requests and plans are
encoded instances (``parity.pydantictimecodec``); an instance of ``model_construct`` holds
values that validation refuses.
"""

import datetime
import zoneinfo
from typing import Any

import pendulum

from akkudoktoreos.prediction.presence import PresenceCorrection
from akkudoktoreos.thermal import thermaltracking as tt
from akkudoktoreos.thermal.thermalmodels import TemperatureInterval, ThermalPlan
from parity.case import Case
from parity.pydantictimecodec import decode, encode
from parity.targets.datetimeutil import _bundled_zone_data, _frozen_clock
from parity.targets.thermalmodels import MODELS, _instances

UTC = datetime.timezone.utc
BERLIN = zoneinfo.ZoneInfo("Europe/Berlin")
T0 = datetime.datetime(2026, 12, 13, 6, tzinfo=UTC)
Q = datetime.timedelta(minutes=15)
S = datetime.timedelta(seconds=1)
ZONE = "living"


def _value(data: Any) -> Any:
    return decode(_instances(data), MODELS)


def _error(exc: BaseException) -> list[str]:
    return [type(exc).__name__, str(exc)]


def propose(steps: list[Any]) -> list[Any]:
    """The outcome and the state after each step of one policy."""
    policy = tt.ThermalTrackingPolicy()
    recorded = []
    for step in steps:
        settings, request, now = (_value(step[key]) for key in ("settings", "request", "now"))
        try:
            outcome: Any = {"value": encode(policy.propose(settings, request, now=now))}
        except Exception as exc:
            outcome = {"error": _error(exc)}
        state = {key: encode(item) for key, item in vars(policy).items()}
        recorded.append({"outcome": outcome, "state": state})
    return recorded


def maximum_for_target(settings: Any, manual_target_c: Any) -> Any:
    """``settings.maximum_for_target(manual_target_c)``, encoded."""
    return encode(_value(settings).maximum_for_target(_value(manual_target_c)))


def current_interval(plan: Any, now: Any) -> Any:
    """``_current_interval(plan, now)``, encoded."""
    return encode(tt._current_interval(_value(plan), _value(now)))


def _construct(model: Any, **fields: Any) -> Any:
    """``model.model_construct(**fields)``, for fields that validation refuses."""
    return model.model_construct(**fields)


def _settings(**more: Any) -> tt.ThermalTrackingSettings:
    return tt.ThermalTrackingSettings(**{"enabled": True, "zone_id": ZONE, **more})


CONTINUOUS = {"operation": "continuous"}


def _bands(start: datetime.datetime, count: int, **more: Any) -> list[TemperatureInterval]:
    fields = {"min_temperature_c": 20.0, "target_temperature_c": 21.0, "max_temperature_c": 22.0}
    return [
        TemperatureInterval(
            start_datetime=start + n * Q, end_datetime=start + (n + 1) * Q, **{**fields, **more}
        )  # fmt: skip
        for n in range(count)
    ]


def _plan(
    issued: datetime.datetime,
    start: datetime.datetime | None = None,
    count: int = 4,
    lease: datetime.timedelta = 30 * 60 * S,
    bands: list[Any] | None = None,
    **more: Any,
) -> ThermalPlan:
    first = issued if start is None else start
    fields = {"zone_id": ZONE, "plan_id": "p1", "source": "eos", "revision": 1,
              "basis_control_revision": 7, **more}  # fmt: skip
    return ThermalPlan(
        issued_at=issued,
        valid_until=max(issued, first) + lease,
        intervals=tuple(bands if bands is not None else _bands(first, count)),
        **fields,
    )


def _source(plan: Any = None, *, issued: Any = None, **more: Any) -> tt.ThermalTrackingSource:
    stamp = issued if issued is not None else plan.issued_at
    fields = {"status": "optimal", "physical_checks_passed": True, **more}
    return tt.ThermalTrackingSource(issued_at=stamp, plan=plan, **fields)


def _request(
    now: datetime.datetime,
    source: Any,
    *,
    manual: Any = 21.0,
    room: Any = 21.0,
    mode: Any = "mpc",
    power: Any = "On",
    revision: int = 7,
    seen: datetime.timedelta = 10 * S,
    presence: Any = None,
    **more: Any,
) -> tt.ThermalTrackingRequest:
    operator = tt.ThermalTrackingOperator(master_power=power, control_mode=mode,
                                          target_temperature_c=manual, control_revision=revision,
                                          observed_at=now - seen)  # fmt: skip
    fields = {"zone_id": ZONE, "room_temperature_c": room, "room_observed_at": now - seen,
              "pilot_expires_at": now + 3600 * S, **more}  # fmt: skip
    if presence is not None:
        fields["presence"] = presence
    return tt.ThermalTrackingRequest(operator=operator, source=source, **fields)


def _absent(verified: datetime.datetime, **more: Any) -> tt.ThermalTrackingPresence:
    fields = {"valid": True, "present": False, "require_comfort": False, **more}
    return tt.ThermalTrackingPresence(verified_at=verified, **fields)


class _Steps:
    """The steps of one call."""

    def __init__(self, case: Case) -> None:
        self.case = case

    def __call__(self, label: str, steps: list[tuple[Any, Any, Any]]) -> None:
        self.case.call(
            label,
            [
                {"settings": encode(settings), "request": encode(request), "now": encode(now)}
                for settings, request, now in steps
            ],
        )


def _single_denials(call: _Steps) -> None:
    now = T0 + 60 * S
    plan = _plan(T0)
    source = _source(plan)
    ok = _settings()
    call("disabled by default", [(tt.ThermalTrackingSettings(), _request(now, source), now)])
    call("zone mismatch", [(_settings(zone_id="kitchen"), _request(now, source), now)])
    call("manual off", [(ok, _request(now, source, power="Off"), now)])
    call("manual direct mode", [(ok, _request(now, source, mode="direct"), now)])
    call("quiet mode", [(ok, _request(now, source, mode="quiet"), now)])
    call("pilot without a deadline", [(ok, _request(now, source, pilot_expires_at=None), now)])
    call("pilot expiring now", [(ok, _request(now, source, pilot_expires_at=now), now)])
    call("continuous without a deadline",
         [(_settings(**CONTINUOUS), _request(now, source, pilot_expires_at=None), now)])  # fmt: skip
    for seen, label in ((90 * S, "operator seen 90 s ago"), (91 * S, "operator seen 91 s ago"),
                        (-30 * S, "operator seen 30 s ahead"),
                        (-30 * S - datetime.timedelta(microseconds=1),
                         "operator seen 30 s and a microsecond ahead")):  # fmt: skip
        call(label, [(ok, _request(now, source, seen=seen), now)])
    request = _request(now, source)
    room_old = request.model_copy(update={"room_observed_at": now - 181 * S})
    call("room seen 181 s ago", [(ok, room_old, now)])
    call("room seen 180 s ago",
         [(ok, request.model_copy(update={"room_observed_at": now - 180 * S}), now)])  # fmt: skip
    call(
        "source issued 1800 s ago",
        [(ok, _request(T0 + 1800 * S, _source(_plan(T0, lease=3600 * S))), T0 + 1800 * S)],
    )
    call(
        "source issued 1801 s ago",
        [(ok, _request(T0 + 1801 * S, _source(_plan(T0, lease=3600 * S))), T0 + 1801 * S)],
    )
    call("source issued 30 s ahead", [(ok, _request(T0 - 30 * S, source), T0 - 30 * S)])
    call("source issued 31 s ahead", [(ok, _request(T0 - 31 * S, source), T0 - 31 * S)])
    call("failed source", [(ok, _request(now, _source(None, issued=T0, status="infeasible")), now)])
    call("feasible source", [(ok, _request(now, _source(plan, status="feasible")), now)])
    call("success without a plan", [(ok, _request(now, _source(None, issued=T0)), now)])
    call("physical checks missing",
         [(ok, _request(now, _source(plan, physical_checks_passed=False)), now)])  # fmt: skip
    call("recovery active", [(ok, _request(now, _source(plan, recovery_active=True)), now)])
    call(
        "recovery active, continuous",
        [(_settings(**CONTINUOUS), _request(now, _source(plan, recovery_active=True)), now)],
    )
    for room in (20.75, 20.749999999999996, 21.499999999999996, 21.5):
        call(f"room {room!r} against manual 21.0", [(ok, _request(now, source, room=room), now)])
    call("room above the ceiling, continuous",
         [(_settings(**CONTINUOUS), _request(now, source, room=23.0), now)])  # fmt: skip
    call("plan of another zone", [(_settings(zone_id="hall"),
                                   _request(now, source, zone_id="hall"), now)])  # fmt: skip
    call("plan of another manual revision", [(ok, _request(now, source, revision=8), now)])
    short = _plan(T0, lease=60 * S)
    call("plan lease ends now", [(ok, _request(now, _source(short)), now)])
    call("plan lease ends a microsecond later",
         [(ok, _request(now, _source(_plan(T0, lease=60 * S + datetime.timedelta(microseconds=1)))),
           now)])  # fmt: skip
    call("bounds disjoint",
         [(ok, _request(now, _source(_plan(T0, bands=_bands(T0, 4, min_temperature_c=18.0,
                                                            target_temperature_c=18.5,
                                                            max_temperature_c=19.0)))), now)])  # fmt: skip


def _grants(call: _Steps) -> None:
    now = T0 + 60 * S
    ok = _settings()
    cont = _settings(**CONTINUOUS)
    warm = _bands(T0, 4, min_temperature_c=19.0, target_temperature_c=23.5, max_temperature_c=24.0)
    cold = _bands(T0, 4, min_temperature_c=17.0, target_temperature_c=17.5, max_temperature_c=24.0)
    hot = _bands(T0, 4, min_temperature_c=19.0, target_temperature_c=30.0, max_temperature_c=30.0)
    away = PresenceCorrection(zone_id=ZONE, kind="away", issued_at=T0, valid_until=T0 + 600 * S)
    for label, settings in (("pilot", ok), ("continuous", cont)):
        call(f"{label}: granted", [(settings, _request(now, _source(_plan(T0))), now)])
        call(
            f"{label}: warm plan capped",
            [(settings, _request(now, _source(_plan(T0, bands=warm))), now)],
        )
        call(f"{label}: cold plan raised to the manual target",
             [(settings, _request(now, _source(_plan(T0, bands=cold))), now)])  # fmt: skip
        call(f"{label}: manual 29.8", [(settings, _request(now, _source(_plan(T0, bands=hot)),
                                                          manual=29.8, room=29.8), now)])  # fmt: skip
    call("pilot: now in Berlin", [(ok, _request(now, _source(_plan(T0))), now.astimezone(BERLIN))])
    call(
        "pilot: now in pendulum",
        [(ok, _request(now, _source(_plan(T0))), pendulum.instance(now).in_tz("Europe/Berlin"))],
    )
    call("pilot: now naive", [(ok, _request(now, _source(_plan(T0))), now.replace(tzinfo=None))])
    call("pilot: now a text", [(ok, _request(now, _source(_plan(T0))), now.isoformat())])
    fold = datetime.datetime(2026, 10, 25, 2, 30, tzinfo=BERLIN, fold=1)
    fold_utc = fold.astimezone(UTC)
    call("pilot: now in the autumn fold",
         [(ok, _request(fold_utc, _source(_plan(fold_utc - 60 * S))), fold)])  # fmt: skip
    call(
        "pilot: now at fold 0 of the same wall time",
        [(ok, _request(fold_utc, _source(_plan(fold_utc - 60 * S))), fold.replace(fold=0))],
    )
    band_end = _plan(T0, start=T0 - 13 * 60 * S, count=4)
    call("lease cut at the band end", [(ok, _request(now, _source(band_end)), now)])
    call(
        "lease cut at the pilot deadline",
        [(ok, _request(now, _source(_plan(T0)), pilot_expires_at=now + 100 * S), now)],
    )
    call(
        "lease cut at the plan lease", [(ok, _request(now, _source(_plan(T0, lease=120 * S))), now)]
    )
    call(
        "continuous ignores the pilot deadline",
        [(cont, _request(now, _source(_plan(T0)), pilot_expires_at=now + 100 * S), now)],
    )
    for lease in (1, 300):
        call(
            f"lease {lease} s",
            [(_settings(lease_seconds=lease), _request(now, _source(_plan(T0))), now)],
        )
    plan = _plan(T0)
    powered = _source(_plan(T0, lease=3600 * S), electric_power_w=(0.5, 2.0, 1.0, 0.0))
    call("continuous power below 1 W: no heating", [(cont, _request(now, powered), now)])
    call("continuous power below 1 W, room below the minimum",
         [(cont, _request(now, powered, room=20.0, manual=20.0), now)])  # fmt: skip
    call("continuous power below 1 W, room 19 below the minimum 20",
         [(cont, _request(now, powered, room=19.0, manual=20.0), now)])  # fmt: skip
    call("pilot power is reported", [(ok, _request(now, powered), now)])
    call("continuous power at the second interval",
         [(cont, _request(now + Q, powered), now + Q)])  # fmt: skip
    call("continuous power exactly 1 W", [(cont, _request(T0 + 2 * Q, powered), T0 + 2 * Q)])
    barred = _source(_plan(T0, bands=_bands(T0, 4, heating_allowed=False)))
    call("heating barred in the band", [(cont, _request(now, barred), now)])
    call("continuous minimum above the band", [(_settings(minimum_temperature_c=20.5, **CONTINUOUS),
                                                _request(now, _source(plan)), now)])  # fmt: skip
    call("continuous minimum above the band, away",
         [(_settings(minimum_temperature_c=20.5, **CONTINUOUS),
           _request(now, _source(plan), presence_correction=away), now)])  # fmt: skip
    call(
        "continuous default int minimum, away",
        [(cont, _request(now, _source(_plan(T0, bands=cold)), presence_correction=away), now)],
    )
    floor = _bands(T0, 4, min_temperature_c=15.0, target_temperature_c=16.0, max_temperature_c=22.0)
    call("pilot absent at manual 16: floor 16",
         [(ok, _request(now, _source(_plan(T0, bands=floor)), manual=16.0, room=16.0,
                        presence=_absent(now - S, absent_since=now - 1800 * S)), now)])  # fmt: skip
    call("continuous tolerance 1.0", [(_settings(occupied_tolerance_c=1.0, **CONTINUOUS),
                                       _request(now, _source(plan)), now)])  # fmt: skip


def _sequences(call: _Steps) -> None:
    ok = _settings()
    cont = _settings(**CONTINUOUS)
    plan = _plan(T0, count=8, lease=3600 * S)
    source = _source(plan)
    steps = [
        T0 + 60 * S,
        T0 + Q + 60 * S,
        T0 + 2 * Q,
        T0 + 3 * Q - datetime.timedelta(microseconds=1),
    ]
    call("one source while the clock moves", [(ok, _request(t, source), t) for t in steps])
    # A repeated stamp with other content conflicts; an older stamp is out of order.
    other = _source(_plan(T0, count=8, lease=3600 * S, plan_id="p2"))
    t1, t2 = T0 + 60 * S, T0 + 120 * S
    call("same stamp, other content", [(ok, _request(t1, source), t1), (ok, _request(t2, other), t2),
                                       (ok, _request(t2 + 60 * S, source), t2 + 60 * S)])  # fmt: skip
    older = _source(_plan(T0 - 60 * S, count=8, lease=3600 * S))
    call("older stamp after a newer one",
         [(ok, _request(t1, source), t1), (ok, _request(t2, older), t2)])  # fmt: skip
    newer = _source(_plan(T0 + 60 * S, count=8, lease=3600 * S, revision=0))
    call("plan revision going back",
         [(ok, _request(t1, source), t1), (ok, _request(t2, newer), t2)])  # fmt: skip
    # A future plan waits as pending, becomes active at its first interval.
    future = _source(
        _plan(T0, start=T0 + Q, count=4, lease=3600 * S), electric_power_w=(1.5, 2.5, 3.5, 4.5)
    )
    call(
        "future plan becomes active",
        [(ok, _request(t, future), t) for t in (T0 + 60 * S, T0 + Q - S, T0 + Q, T0 + Q + 60 * S)],
    )
    # A newer future plan starting later keeps the earlier pending one.
    later = _source(_plan(T0 + 120 * S, start=T0 + 2 * Q, count=4, lease=3600 * S))
    same_start = _source(_plan(T0 + 180 * S, start=T0 + Q, count=4, lease=3600 * S))
    call("pending kept for a later start, replaced by the same start",
         [(ok, _request(T0 + 60 * S, future), T0 + 60 * S),
          (ok, _request(T0 + 120 * S, later), T0 + 120 * S),
          (ok, _request(T0 + 180 * S, same_start), T0 + 180 * S),
          (ok, _request(T0 + Q, same_start), T0 + Q)])  # fmt: skip
    call("pending promoted while a later plan waits",
         [(ok, _request(T0 + 60 * S, future), T0 + 60 * S),
          (ok, _request(T0 + 120 * S, later), T0 + 120 * S),
          (ok, _request(T0 + Q, later), T0 + Q),
          (ok, _request(T0 + 2 * Q, later), T0 + 2 * Q)])  # fmt: skip
    # The active plan stays while a newer source plans ahead, until its lease ends.
    current = _source(_plan(T0, count=4, lease=20 * 60 * S))
    ahead = _source(_plan(T0 + 5 * 60 * S, start=T0 + 2 * Q, count=4, lease=3600 * S))
    call("active plan kept while a later plan waits, until its lease ends",
         [(ok, _request(T0 + 60 * S, current), T0 + 60 * S),
          (ok, _request(T0 + 5 * 60 * S, ahead), T0 + 5 * 60 * S),
          (ok, _request(T0 + 20 * 60 * S, ahead), T0 + 20 * 60 * S),
          (ok, _request(T0 + 2 * Q, ahead), T0 + 2 * Q)])  # fmt: skip
    call("active plan older than the source age",
         [(ok, _request(T0 + 60 * S, _source(_plan(T0, count=12, lease=3 * 3600 * S))), T0 + 60 * S),
          (ok, _request(T0 + 1800 * S, _source(_plan(T0 + 1800 * S - S, start=T0 + 3 * Q, count=12,
                                                     lease=3600 * S))), T0 + 1800 * S),
          (ok, _request(T0 + 1801 * S, _source(_plan(T0 + 1800 * S - S, start=T0 + 3 * Q, count=12,
                                                     lease=3600 * S))), T0 + 1801 * S)])  # fmt: skip
    call("operator revision change clears the plans",
         [(ok, _request(t1, source), t1),
          (ok, _request(t2, _source(_plan(T0 + 120 * S, count=8, lease=3600 * S,
                                          basis_control_revision=8)), revision=8), t2),
          (ok, _request(t2 + 60 * S, source), t2 + 60 * S)])  # fmt: skip
    call(
        "revision change drops a pending plan",
        [
            (ok, _request(T0 + 60 * S, future), T0 + 60 * S),
            (
                ok,
                _request(
                    T0 + Q,
                    _source(
                        _plan(
                            T0 + 120 * S,
                            start=T0 + 2 * Q,
                            count=4,
                            lease=3600 * S,
                            basis_control_revision=8,
                        )
                    ),
                    revision=8,
                ),
                T0 + Q,
            ),
        ],
    )
    call("zone change resets the stamps",
         [(ok, _request(t1, source), t1),
          (_settings(zone_id="hall"),
           _request(t2, _source(_plan(T0 - 600 * S, count=8, lease=3600 * S, zone_id="hall")),
                    zone_id="hall"), t2)])  # fmt: skip
    call("a denial clears the plans", [(ok, _request(t1, source), t1),
                                        (ok, _request(t2, source, power="Off"), t2),
                                        (ok, _request(t2 + S, source), t2 + S)])  # fmt: skip
    # The absence timer: continuous, absence delay 120 s, presence age 90 s.
    quick = _settings(absence_delay_seconds=120, **CONTINUOUS)
    ticks = [T0 + n * S for n in (60, 120, 180, 270, 361, 390, 481)]
    call("absence timer", [(quick, _request(t, source, presence=_absent(t - S)), t) for t in ticks])
    call("absence timer, pilot needs require_comfort False",
         [(_settings(absence_delay_seconds=120),
           _request(t, source, presence=_absent(t - S, require_comfort=None)), t)
          for t in ticks[:3]])  # fmt: skip
    call(
        "a denial resets the absence timer",
        [
            *(
                (quick, _request(t, source, presence=_absent(t - S)), t)
                for t in (T0 + 60 * S, T0 + 120 * S)
            ),
            (quick, _request(T0 + 150 * S, source, power="Off"), T0 + 150 * S),
            (quick, _request(T0 + 180 * S, source, presence=_absent(T0 + 179 * S)), T0 + 180 * S),
        ],
    )
    call(
        "absence timer interrupted by presence",
        [
            (quick, _request(T0 + 60 * S, source, presence=_absent(T0 + 59 * S)), T0 + 60 * S),
            (
                quick,
                _request(T0 + 120 * S, source, presence=_absent(T0 + 119 * S, present=True)),
                T0 + 120 * S,
            ),
            (quick, _request(T0 + 180 * S, source, presence=_absent(T0 + 179 * S)), T0 + 180 * S),
            (quick, _request(T0 + 300 * S, source, presence=_absent(T0 + 299 * S)), T0 + 300 * S),
        ],
    )
    call("absence attested since", [
        (quick, _request(t, source, presence=_absent(t - S, absent_since=since)), t)
        for t, since in ((T0 + 60 * S, T0 - 60 * S), (T0 + 61 * S, T0 - 59 * S),
                         (T0 + 62 * S, T0 + 70 * S), (T0 + 63 * S, T0 + 62 * S))])  # fmt: skip
    short = _settings(absence_delay_seconds=30, **CONTINUOUS)
    call(
        "absence attested after the verification",
        [
            (
                short,
                _request(T0 + 60 * S, source, presence=_absent(T0 - 20 * S, absent_since=T0)),
                T0 + 60 * S,
            )
        ],
    )
    call("presence stale", [(quick, _request(T0 + 60 * S, source, presence=_absent(T0 - 31 * S)),
                             T0 + 60 * S),
                            (quick, _request(T0 + 61 * S, source, presence=_absent(T0 + 92 * S)),
                             T0 + 61 * S)])  # fmt: skip
    away = PresenceCorrection(zone_id=ZONE, kind="away", issued_at=T0, valid_until=T0 + 600 * S)
    comfort = PresenceCorrection(zone_id=ZONE, kind="comfort", issued_at=T0,
                                 valid_until=T0 + 600 * S)  # fmt: skip
    t = T0 + 590 * S
    call("away correction, continuous",
         [(cont, _request(t, source, presence_correction=away), t)])  # fmt: skip
    call("away correction, pilot", [(ok, _request(t, source, presence_correction=away), t)])
    call("away correction while present",
         [(cont, _request(t, source, presence_correction=away,
                          presence=_absent(t - S, present=True)), t)])  # fmt: skip
    call("comfort correction over a verified absence",
         [*((quick, _request(t, source, presence=_absent(t - S)), t)
            for t in (T0 + 60 * S, T0 + 120 * S, T0 + 180 * S)),
          (quick, _request(T0 + 181 * S, source, presence=_absent(T0 + 180 * S),
                           presence_correction=comfort), T0 + 181 * S)])  # fmt: skip
    call("correction at its end", [(cont, _request(T0 + 600 * S, source, presence_correction=away),
                                    T0 + 600 * S)])  # fmt: skip
    call("correction of another zone",
         [(cont, _request(t, source, presence_correction=away.model_copy(update={"zone_id": "x"})),
           t)])  # fmt: skip
    call("correction not yet issued",
         [(cont, _request(T0 - 10 * S, _source(_plan(T0 - 20 * S, count=8, lease=3600 * S)),
                          presence_correction=away), T0 - 10 * S)])  # fmt: skip


def _constructed(call: _Steps) -> None:
    now = T0 + 60 * S
    plan = _plan(T0)
    source = _source(plan)
    ok = _settings()
    for label, fields in (
        ("lease 0 s", {"lease_seconds": 0}),
        ("lease -5 s", {"lease_seconds": -5}),
        ("lease 1.5 s", {"lease_seconds": 1.5}),
        ("lease True", {"lease_seconds": True}),
        ("lease text", {"lease_seconds": "150"}),
        ("lease None", {"lease_seconds": None}),
        ("lease NaN", {"lease_seconds": float("nan")}),
        ("lease 10**15 s", {"lease_seconds": 10**15}),
        ("enabled 1", {"enabled": 1}),
        ("enabled empty text", {"enabled": ""}),
        ("operation other", {"operation": "Continuous"}),
        ("int minimum, continuous", {"operation": "continuous", "minimum_temperature_c": 21}),
        ("text ages", {"operator_max_age_seconds": "90"}),
        ("text tolerance", {"operation": "continuous", "occupied_tolerance_c": "0.3"}),
        ("missing zone", {"zone_id": None}),
    ):  # fmt: skip
        settings = _construct(
            tt.ThermalTrackingSettings, **{"enabled": True, "zone_id": ZONE, **fields}
        )
        call(f"constructed settings: {label}", [(settings, _request(now, source), now)])
    request = _request(now, source)
    operator = request.operator
    for label, update in (
        ("int manual target", {"operator": operator.model_copy(update={"target_temperature_c": 21})}),
        ("bool manual target", {"operator": operator.model_copy(update={"target_temperature_c": True})}),
        ("NaN manual target", {"operator": operator.model_copy(
            update={"target_temperature_c": float("nan")})}),
        ("naive operator time", {"operator": operator.model_copy(
            update={"observed_at": (now - 10 * S).replace(tzinfo=None)})}),
        ("text operator time", {"operator": operator.model_copy(update={"observed_at": "now"})}),
        ("text room", {"room_temperature_c": "21"}),
        ("text pilot deadline", {"pilot_expires_at": "later"}),
        ("int zone", {"zone_id": 1}),
        ("presence 0 present, continuous", {"presence": _construct(
            tt.ThermalTrackingPresence, valid=True, present=0, require_comfort=False,
            verified_at=now - S, absent_since=None)}),
        ("presence 0 valid", {"presence": _construct(tt.ThermalTrackingPresence, valid=1,
                                                     present=0, require_comfort=0,
                                                     verified_at=now - S, absent_since=None)}),
        ("naive presence time", {"presence": _construct(
            tt.ThermalTrackingPresence, valid=True, present=False, require_comfort=False,
            verified_at=(now - S).replace(tzinfo=None), absent_since=None)}),
        ("power list", {"source": source.model_copy(update={"electric_power_w": [5.0, 0.5, 0.5, 0.5]})}),
        ("power short", {"source": source.model_copy(update={"electric_power_w": (5.0,)})}),
        ("power None", {"source": source.model_copy(update={"electric_power_w": None})}),
        ("status int", {"source": source.model_copy(update={"status": 5})}),
        ("naive source stamp", {"source": source.model_copy(
            update={"issued_at": T0.replace(tzinfo=None)})}),
        ("plan with a gap", {"source": source.model_copy(update={"plan": plan.model_copy(
            update={"intervals": (plan.intervals[0], plan.intervals[2])})})}),
        ("plan with no intervals", {"source": source.model_copy(update={"plan": plan.model_copy(
            update={"intervals": ()})})}),
        ("plan intervals a list", {"source": source.model_copy(update={"plan": plan.model_copy(
            update={"intervals": list(plan.intervals)})})}),
        ("band NaN maximum", {"source": source.model_copy(update={"plan": plan.model_copy(
            update={"intervals": tuple(band.model_copy(update={"max_temperature_c": float("nan")})
                                       for band in plan.intervals)})})}),
        ("band heating 0", {"source": source.model_copy(update={"plan": plan.model_copy(
            update={"intervals": tuple(band.model_copy(update={"heating_allowed": 0})
                                       for band in plan.intervals)})})}),
    ):  # fmt: skip
        settings = (_settings(**CONTINUOUS)
                    if any(word in label for word in ("power", "heating", "continuous"))
                    else ok)  # fmt: skip
        at = T0 + Q + 60 * S if label == "power short" else now
        base = request if at == now else _request(at, source)
        call(f"constructed request: {label}", [(settings, base.model_copy(update=update), at)])
    call("constructed request: text pilot deadline, pendulum now",
         [(ok, request.model_copy(update={"pilot_expires_at": "later"}),
           pendulum.instance(now))])  # fmt: skip
    gap = source.model_copy(update={"plan": plan.model_copy(
        update={"intervals": (plan.intervals[0], plan.intervals[2])})})  # fmt: skip
    call("constructed plan with a gap, the clock in the gap",
         [(ok, request.model_copy(update={"source": gap}), now),
          (ok, _request(T0 + Q + S, gap), T0 + Q + S)])  # fmt: skip
    pending_plan = _plan(T0, start=T0 + Q, count=4, lease=3600 * S)
    pending = _source(pending_plan)
    empty = pending.model_copy(update={"plan": pending_plan.model_copy(update={"intervals": ()})})
    second = _source(_plan(T0 + 30 * S, start=T0 + Q, count=4, lease=3600 * S))
    call("constructed pending plan without intervals",
         [(ok, _request(now, empty), now), (ok, _request(now + S, second), now + S)])  # fmt: skip


def _propose_case() -> Case:
    case = Case(
        "thermaltracking/propose",
        propose,
        "Sequences of ThermalTrackingPolicy.propose with the clock moving: every denial, "
        "grants and their leases, the active and pending plans, the absence timer, presence "
        "corrections, and constructed inputs.",
    )
    call = _Steps(case)
    _single_denials(call)
    _grants(call)
    _sequences(call)
    _constructed(call)
    return case


def _maximum_case() -> Case:
    case = Case(
        "thermaltracking/maximum_for_target",
        maximum_for_target,
        "ThermalTrackingSettings.maximum_for_target of manual targets and settings.",
    )
    default = tt.ThermalTrackingSettings()
    low = tt.ThermalTrackingSettings(maximum_preheat_temperature_c=22.0, max_increase_c=3.0)
    raw = tt.ThermalTrackingSettings.model_construct(maximum_preheat_temperature_c=21,
                                                     max_increase_c=0)  # fmt: skip
    for label, settings, manual in (
        ("default, 21.0", default, 21.0),
        ("default, 29.8", default, 29.8),
        ("default, 30.0", default, 30.0),
        ("default, 30.6", default, 30.6),
        ("low preheat, 21.0", low, 21.0),
        ("low preheat, 23.0", low, 23.0),
        ("int manual", low, 21),
        ("constructed int settings, int manual equal", raw, 21),
        ("constructed int settings, float manual equal", raw, 21.0),
        ("bool manual", default, True),
        ("NaN manual", default, float("nan")),
        ("text manual", default, "21"),
        ("big int manual", default, 10**400),
    ):
        case.call(label, encode(settings), encode(manual))
    return case


def _current_case() -> Case:
    case = Case(
        "thermaltracking/current_interval",
        current_interval,
        "_current_interval: the first interval holding the clock, start included, end excluded.",
    )
    plan = _plan(T0)
    for label, now in (
        ("first start", T0),
        ("a microsecond before the first", T0 - datetime.timedelta(microseconds=1)),
        ("second start", T0 + Q),
        ("last end", T0 + 4 * Q),
        ("Berlin", (T0 + Q).astimezone(BERLIN)),
        ("naive", T0.replace(tzinfo=None)),
    ):
        case.call(label, encode(plan), encode(now))
    return case


def record() -> list[Case]:
    """Record the cases of the tracking policy."""
    with _bundled_zone_data(), _frozen_clock():
        return [_propose_case(), _maximum_case(), _current_case()]
