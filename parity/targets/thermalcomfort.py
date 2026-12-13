"""Golden cases of ``thermal/thermalcomfort.py``.

Bands, windows and estimates are encoded model instances (``parity.pydantictimecodec``);
an instance of ``model_construct`` holds values that validation refuses. Each result is
the list of the encoded bands, so that no two results are one object.
"""

import datetime
import zoneinfo
from typing import Any

from akkudoktoreos.prediction.presence import PresenceEstimate
from akkudoktoreos.thermal import thermalcomfort as tc
from akkudoktoreos.thermal.thermalmodels import TemperatureInterval, ThermalComfortBand
from parity.case import Case
from parity.pydantictimecodec import decode, encode
from parity.targets.datetimeutil import _bundled_zone_data, _frozen_clock
from parity.targets.thermalmodels import MODELS, _instances

UTC = datetime.timezone.utc
BERLIN = zoneinfo.ZoneInfo("Europe/Berlin")
T0 = datetime.datetime(2026, 12, 13, 6, tzinfo=UTC)
QUARTER = datetime.timedelta(minutes=15)


def _value(data: Any) -> Any:
    return decode(_instances(data), MODELS)


def apply_comfort_windows(starts: Any, baseline: Any, windows: Any) -> list[Any]:
    """``apply_comfort_windows`` of the decoded arguments, the bands encoded."""
    return [encode(band) for band in tc.apply_comfort_windows(
        _value(starts), _value(baseline), _value(windows))]  # fmt: skip


def comfort_bands_from_presence(
    estimates: Any,
    occupied: Any,
    unoccupied: Any,
    preheat_seconds: Any,
    allow_warm_coasting: Any,
    reported_absence: Any,
) -> list[Any]:
    """``comfort_bands_from_presence`` of the decoded arguments, the bands encoded."""
    bands = tc.comfort_bands_from_presence(
        _value(estimates),
        _value(occupied),
        _value(unoccupied),
        preheat_seconds=_value(preheat_seconds),
        allow_warm_coasting=_value(allow_warm_coasting),
        reported_absence=_value(reported_absence),
    )
    return [encode(band) for band in bands]


def reported_absence_band(occupied: Any, unoccupied: Any, minimum_temperature_c: Any) -> Any:
    """``reported_absence_band`` of the decoded arguments, the band encoded."""
    return encode(
        tc.reported_absence_band(
            _value(occupied), _value(unoccupied), _value(minimum_temperature_c)
        )
    )


def _construct(model: Any, **fields: Any) -> Any:
    """``model.model_construct(**fields)``, for fields that validation refuses."""
    return model.model_construct(**fields)


def _band(low: Any, target: Any, high: Any) -> ThermalComfortBand:
    return ThermalComfortBand(min_temperature_c=low, target_temperature_c=target,
                              max_temperature_c=high)  # fmt: skip


def _raw_band(low: Any, target: Any, high: Any) -> ThermalComfortBand:
    return ThermalComfortBand.model_construct(min_temperature_c=low, target_temperature_c=target,
                                              max_temperature_c=high)  # fmt: skip


def _window(start: datetime.datetime, end: datetime.datetime, *temps: float) -> Any:
    low, target, high = temps or (20.0, 21.0, 22.0)
    return TemperatureInterval(start_datetime=start, end_datetime=end, min_temperature_c=low,
                               target_temperature_c=target, max_temperature_c=high)  # fmt: skip


def _estimates(sources: str, start: datetime.datetime = T0, **more: Any) -> list[Any]:
    """Quarter-hour estimates, one per letter of ``sources``.

    ``c`` requires comfort (history), ``a`` absent (history), ``u`` unknown without comfort,
    ``r`` a reported absence, ``R`` a reported return.
    """
    kinds: dict[str, dict[str, Any]] = {
        "c": {"source": "history", "require_comfort": True},
        "a": {"source": "history", "require_comfort": False},
        "u": {"source": "unknown", "require_comfort": False},
        "r": {"source": "reported_absence", "require_comfort": False},
        "R": {"source": "reported_return", "require_comfort": True},
    }
    return [
        PresenceEstimate(date_time=start + n * QUARTER, probability=0.5, **kinds[s], **more)
        for n, s in enumerate(sources)
    ]


OCCUPIED = _band(20.0, 21.0, 23.0)
AWAY = _band(16.0, 17.0, 19.0)
REPORTED = _band(14.0, 14.3, 21.0)


def _windows_case() -> Case:
    case = Case(
        "thermalcomfort/apply_comfort_windows",
        apply_comfort_windows,
        "Comfort windows over a baseline: the first window holding a slot start, ordering, "
        "quarter-hour alignment and the band validation.",
    )
    starts = [T0 + n * QUARTER for n in range(8)]
    base = [_band(18.0, 19.0, 22.0)] * 8
    w1 = _window(T0 + QUARTER, T0 + 3 * QUARTER)
    w2 = _window(T0 + 3 * QUARTER, T0 + 5 * QUARTER, 19.0, 20.5, 21.0)
    calls: list[tuple[str, Any, Any, Any]] = [
        ("no windows", starts, base, []),
        ("two adjacent windows", starts, base, [w1, w2]),
        ("windows out of order", starts, base, [w2, w1]),
        ("overlapping windows", starts, base,
         [w1, _window(T0 + 2 * QUARTER, T0 + 4 * QUARTER)]),
        ("one second off the quarter", starts, base,
         [_window(T0 + QUARTER, T0 + 2 * QUARTER + datetime.timedelta(seconds=1))]),
        ("a microsecond off", starts, base,
         [_window(T0, T0 + QUARTER + datetime.timedelta(microseconds=1))]),
        ("window in Berlin", [s.astimezone(BERLIN) for s in starts], base, [w1]),
        ("naive starts", [s.replace(tzinfo=None) for s in starts], base, [w1]),
        ("baseline too short", starts, base[:7], [w1]),
        ("empty horizon", [], [], [w1]),
        ("window before the epoch", [datetime.datetime(1969, 12, 31, 23, 45, tzinfo=UTC)],
         base[:1], [_window(datetime.datetime(1969, 12, 31, 23, 45, tzinfo=UTC),
                            datetime.datetime(1970, 1, 1, tzinfo=UTC))]),
        ("constructed window with an int and a bad band", starts[:2], base[:2],
         [TemperatureInterval.model_construct(start_datetime=T0, end_datetime=T0 + QUARTER,
                                              min_temperature_c=22, target_temperature_c=21.0,
                                              max_temperature_c=23.0)]),
        ("a constructed backwards window between two that hold one slot", starts, base,
         [_window(T0, T0 + 4 * QUARTER, 19.0, 19.5, 20.0),
          TemperatureInterval.model_construct(start_datetime=T0 + 4 * QUARTER,
                                              end_datetime=T0 + QUARTER, min_temperature_c=20.0,
                                              target_temperature_c=21.0, max_temperature_c=22.0),
          _window(T0 + QUARTER, T0 + 3 * QUARTER, 21.0, 22.0, 23.0)]),
        ("constructed window with naive bounds", starts[:2], base[:2],
         [TemperatureInterval.model_construct(start_datetime=T0.replace(tzinfo=None),
                                              end_datetime=(T0 + QUARTER).replace(tzinfo=None),
                                              min_temperature_c=20.0, target_temperature_c=21.0,
                                              max_temperature_c=22.0)]),
    ]  # fmt: skip
    for label, slots, baseline, windows in calls:
        case.call(label, encode(slots), encode(baseline), encode(windows))
    return case


def _presence_case() -> Case:
    case = Case(
        "thermalcomfort/comfort_bands_from_presence",
        comfort_bands_from_presence,
        "Bands from quarter-hour presence estimates: comfort, absence, warm coasting, "
        "the warm-up lead, reported absences and the argument checks.",
    )
    mixed = _estimates("ccaaaaccaauurRaa")

    def call(label: str, estimates: list[Any], occupied: Any = OCCUPIED, unoccupied: Any = AWAY,
             preheat: Any = 0, coasting: Any = False, reported: Any = None) -> None:  # fmt: skip
        case.call(label, encode(estimates), encode(occupied), encode(unoccupied),
                  encode(preheat), encode(coasting), encode(reported))  # fmt: skip

    call("no absence band", mixed, unoccupied=None)
    call("no estimates", [], unoccupied=None)
    call("absence band", mixed)
    call("warm coasting", mixed, coasting=True)
    call("warm coasting with a lower occupied maximum", mixed, occupied=_band(17.0, 18.0, 18.5),
         coasting=True)  # fmt: skip
    for lead in (900, 899, 1800, 3600, 86400):
        call(f"lead {lead} s", mixed, preheat=lead)
    call("lead and coasting", mixed, preheat=1800, coasting=True)
    call("reported band only", mixed, unoccupied=None, reported=REPORTED)
    call("reported band and absence band, lead", mixed, preheat=1800, reported=REPORTED)
    call("warm-up band refused: absence minimum above the occupied target", mixed,
         unoccupied=_band(21.5, 22.0, 23.0), preheat=900)  # fmt: skip
    call("288 estimates", _estimates("a" * 287 + "c"), preheat=3600)
    call("289 estimates", _estimates("a" * 289))
    gap = _estimates("aaa")
    gap[2] = PresenceEstimate(date_time=T0 + 3 * QUARTER, source="history", require_comfort=False)
    call("a gap", gap)
    call("a duplicate", [gap[0], gap[0]])
    call("estimates in Berlin across the spring change",
         _estimates("aacaa", datetime.datetime(2026, 3, 29, 1, 30, tzinfo=BERLIN)
                    .astimezone(UTC)), preheat=900)  # fmt: skip
    call("Berlin offsets in the estimates",
         [PresenceEstimate(date_time=(datetime.datetime(2026, 3, 29, 0, 30, tzinfo=UTC)
                                      + n * QUARTER).astimezone(BERLIN),
                           source="history", require_comfort=s == "c")
          for n, s in enumerate("aacaa")], preheat=900)  # fmt: skip
    leads: tuple[tuple[str, Any], ...] = (
        ("negative lead", -1),
        ("bool lead", True),
        ("float lead", 900.0),
        ("lead 10**15 s", 10**15),
        ("lead 2**63 s", 2**63),
        ("lead 10**400 s", 10**400),
        ("lead 10**15 s, no absence band", 10**15),
    )
    for label, lead in leads:
        call(label, mixed, preheat=lead,
             unoccupied=None if "no absence" in label else AWAY)  # fmt: skip
    call("int coasting flag", mixed, coasting=1)
    constructed = [
        _construct(PresenceEstimate, date_time=T0, source="history", require_comfort=0),
        _construct(PresenceEstimate, date_time=T0 + QUARTER, source="unknown",
                                         require_comfort=""),
        _construct(PresenceEstimate, date_time=(T0 + 2 * QUARTER).replace(tzinfo=None),
                                         source="other", require_comfort=None),
        _construct(PresenceEstimate, date_time=T0 + 3 * QUARTER, source="history",
                                         require_comfort="yes"),
    ]  # fmt: skip
    call("constructed estimates", constructed, preheat=900)
    call("constructed estimate with a text date", [_construct(PresenceEstimate, 
        date_time="2026-12-13T06:00:00Z", source="history", require_comfort=False)])  # fmt: skip
    call("constructed int bands", mixed, occupied=_raw_band(20, 21, 23),
         unoccupied=_raw_band(16, 17, 23), preheat=900, coasting=True)  # fmt: skip
    call("constructed NaN maximum", mixed, unoccupied=_raw_band(16.0, 17.0, float("nan")),
         preheat=900, coasting=True)  # fmt: skip
    return case


def _reported_case() -> Case:
    case = Case(
        "thermalcomfort/reported_absence_band",
        reported_absence_band,
        "The band of a running reported absence from the occupied band, the absence band and "
        "an explicit minimum.",
    )
    calls: list[tuple[str, Any, Any, Any]] = [
        ("absence band, no minimum", OCCUPIED, AWAY, None),
        ("absence band and a minimum", OCCUPIED, AWAY, 15.0),
        ("absence band and a minimum above it", OCCUPIED, _band(10.0, 11.0, 12.0), 15.0),
        ("default minimum", OCCUPIED, None, None),
        ("minimum above the occupied minimum", OCCUPIED, None, 25.0),
        ("int minimum", OCCUPIED, None, 10),
        ("bool minimum", OCCUPIED, None, True),
        ("text minimum", OCCUPIED, None, "15"),
        ("occupied minimum below the default", _band(12.0, 13.0, 20.0), None, None),
        ("occupied target below the minimum plus 0.3", _band(14.0, 14.1, 20.0), None, None),
        ("equal int and float", _raw_band(14, 20.0, 22.0), None, 14.0),
        ("equal float and int", _raw_band(14.0, 20.0, 22.0), None, 14),
        ("NaN minimum", OCCUPIED, None, float("nan")),
        (
            "bool target tied with the minimum: max keeps the first",
            _raw_band(1.0, 20.0, 22.0),
            _raw_band(0.5, True, 5.0),
            1.0,
        ),
        ("bool occupied minimum tied: min keeps the first", _raw_band(True, 20.0, 22.0), None, 1.0),
    ]
    for label, occupied, unoccupied, minimum in calls:
        case.call(label, encode(occupied), encode(unoccupied), encode(minimum))
    return case


def record() -> list[Case]:
    """Record the cases of the comfort bands."""
    with _bundled_zone_data(), _frozen_clock():
        return [_windows_case(), _presence_case(), _reported_case()]
