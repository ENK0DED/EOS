"""Golden cases of ``prediction/presence.py``: ``forecast_presence`` and ``PresenceHistory``.

The measured history of a case is a list of segments ``[start, step, count, value,
status]``: ``count`` samples every ``step`` seconds from the epoch second ``start``, with
the value (``None`` for none) and the quality status. ``forecast`` expands them into
``MeasurementSample`` instances whose time is aware in ``sample_zone``. The households are
realistic weeks: away on workdays, out for some hours on the weekend, sensor outages,
reported absences, manual corrections, the changes of the clock.
"""

import asyncio
import tempfile
from pathlib import Path
from types import SimpleNamespace
import math
from typing import Any

from akkudoktoreos.measurement.quality import MeasurementSample, SampleQuality
from akkudoktoreos.prediction.presence import (
    PresenceAbsence,
    PresenceCommonSettings,
    PresenceCorrection,
    PresenceDataRecord,
    PresenceHistory,
    forecast_presence,
)
from akkudoktoreos.utils.datetimeutil import DateTime, to_datetime
from parity.case import Case
from parity.pydantictimecodec import decode, encode
from parity.targets.datetimeutil import _bundled_zone_data, frozen_process

Segment = list[Any]

BERLIN = "Europe/Berlin"
KEY = "motion_living"


def _samples(segments: list[Segment], key: str, zone: str) -> list[MeasurementSample]:
    """The samples of the segments, aware in ``zone``."""
    samples = []
    for start, step, count, value, status in segments:
        for i in range(count):
            samples.append(
                MeasurementSample(
                    date_time=to_datetime(start + i * step, in_timezone=zone),
                    key=key,
                    value=value,
                    quality=SampleQuality(status=status),
                )
            )
    return samples


def forecast(
    segments: list[Segment],
    sample_key: str,
    sample_zone: str,
    measurement_key: str,
    now: Any,
    starts: list[Any],
    timezone_name: str,
    settings: dict[str, Any],
    correction: dict[str, Any] | None,
    absences: list[dict[str, Any]] | None,
    ignore_windows: list[list[str]],
    first_interval_end: Any,
) -> Any:
    """``forecast_presence`` of the expanded samples; the estimates or the error."""
    samples = _samples(segments, sample_key, sample_zone)
    result = forecast_presence(
        samples,
        measurement_key=measurement_key,
        now=decode(now, {}),
        starts=[decode(start, {}) for start in starts],
        timezone_name=timezone_name,
        settings=PresenceCommonSettings.model_validate(settings),
        correction=None if correction is None else PresenceCorrection.model_validate(correction),
        absences=None
        if absences is None
        else [PresenceAbsence.model_validate(item) for item in absences],
        ignore_windows=[(a, b) for a, b in ignore_windows],
        first_interval_end=None if first_interval_end is None else decode(first_interval_end, {}),
    )
    return [encode(estimate.model_dump()) for estimate in result]


# --------------------------------------------------------------------------------------
# Households
# --------------------------------------------------------------------------------------


def _epoch(day: DateTime, clock: float) -> int:
    """Return epoch seconds at the specified local wall clock, including next midnight."""
    return int(
        day.add(days=int(clock // 24)).at(int(clock % 24), round(clock % 1 * 60)).timestamp()
    )


def _away(day: DateTime) -> list[tuple[float, float]]:
    """The local hours a regular household is away on ``day``."""
    weekday = day.weekday()
    if weekday == 2:  # Wednesday: home for lunch
        return [(7.75, 13.0)]
    if weekday < 5:
        return [(7.75, 17.25)]
    if weekday == 5:
        return [(10.0, 12.0)]
    return [(14.0, 18.0)]


def household(
    first_day: DateTime,
    days: int,
    *,
    step: int = 60,
    until: int | None = None,
    outages: tuple[tuple[int, float, float, str], ...] = (),
    away: Any = _away,
) -> list[Segment]:
    """Segments of a household: present (1) at home, absent (0) while away.

    ``outages`` are ``(day index, from hour, to hour, status)``: samples of that status
    without a value (``estimated`` keeps the value). ``until`` ends the history.
    """
    segments: list[Segment] = []

    def add(start: int, end: int, value: float | None, status: str) -> None:
        if until is not None:
            end = min(end, until)
        count = (end - start + step - 1) // step
        if count > 0:
            segments.append([start, step, count, value, status])

    for index in range(days):
        day = first_day.add(days=index)
        periods: list[tuple[float, float, float]] = []
        clock = 0.0
        for begin, end in away(day):
            periods.append((clock, begin, 1.0))
            periods.append((begin, end, 0.0))
            clock = end
        periods.append((clock, 24.0, 1.0))
        for begin, end, value in periods:
            start, stop = _epoch(day, begin), _epoch(day, end)
            for day_index, gap_from, gap_to, status in outages:
                if day_index != index:
                    continue
                gap_start, gap_stop = _epoch(day, gap_from), _epoch(day, gap_to)
                if gap_stop <= start or gap_start >= stop:
                    continue
                add(start, max(start, gap_start), value, "measured")
                kept = value if status == "estimated" else None
                add(max(start, gap_start), min(stop, gap_stop), kept, status)
                start = min(stop, gap_stop)
            add(start, stop, value, "measured")
    return segments


def _at(text: str) -> Any:
    """An encoded aware date-time from an ISO text with its offset."""
    return encode(to_datetime(text))


def _starts(now_text: str, count: int, zone: str = "UTC") -> list[Any]:
    """``count`` quarter hours from the first one at or after ``now``."""
    now = to_datetime(now_text)
    first = math.ceil(now.timestamp() / 900) * 900
    return [encode(to_datetime(first + 900 * i, in_timezone=zone)) for i in range(count)]


def upto(
    now_text: str, days: int = 21, zone: str = BERLIN, *, end: int = 1, **kwargs: Any
) -> list[Segment]:
    """Build a household through the issue day, ending ``end`` seconds after ``now``."""
    now = to_datetime(now_text)
    first = to_datetime(now, in_timezone=zone).start_of("day").subtract(days=days)
    return household(first, days + 1, until=int(now.timestamp()) + end, **kwargs)


def _vacuum(day: DateTime) -> list[tuple[float, float]]:
    """Away as usual, but the robot vacuum runs 10:00-10:30 on workdays (seen as presence)."""
    periods: list[tuple[float, float]] = []
    for begin, end in _away(day):
        if day.weekday() < 5 and begin < 10.0 and end > 10.5:
            periods += [(begin, 10.0), (10.5, end)]
        else:
            periods.append((begin, end))
    return periods


def _forecast_case() -> Case:
    case = Case(
        "presencehistory/forecast",
        forecast,
        "forecast_presence for households: a regular week, absences, corrections, the clock "
        "changes, no history, ignore windows, and every refusal.",
    )

    def call(
        label: str,
        segments: list[Segment],
        now: str,
        *,
        starts: list[Any] | None = None,
        count: int = 12,
        timezone_name: str = BERLIN,
        settings: dict[str, Any] | None = None,
        correction: dict[str, Any] | None = None,
        absences: list[dict[str, Any]] | None = None,
        ignore_windows: list[list[str]] | None = None,
        first_interval_end: Any = None,
        sample_zone: str = "UTC",
        measurement_key: str = KEY,
        now_value: Any = None,
    ) -> None:
        case.call(
            label,
            segments,
            KEY,
            sample_zone,
            measurement_key,
            _at(now) if now_value is None else now_value,
            _starts(now, count) if starts is None else starts,
            timezone_name,
            settings or {},
            correction,
            absences,
            ignore_windows or [],
            first_interval_end,
        )

    morning, ten = "2026-11-23T07:31:17.250000+01:00", "2026-11-23T10:00:00+01:00"
    at_morning, at_ten = upto(morning), upto(ten)
    # A regular week: three weeks of minute samples up to the issue time.
    call("workday morning at home", at_morning, morning, count=96)
    call("workday 10:00, away", at_ten, ten, count=96)
    call(
        "workday 16:50, before the return",
        upto("2026-11-23T16:50:00+01:00"),
        "2026-11-23T16:50:00+01:00",
    )
    call("Wednesday noon", upto("2026-11-25T12:10:00+01:00"), "2026-11-25T12:10:00+01:00")
    call(
        "Saturday morning",
        upto("2026-11-28T09:05:00+01:00"),
        "2026-11-28T09:05:00+01:00",
        count=288,
    )
    call("Sunday afternoon out", upto("2026-11-29T15:00:00+01:00"), "2026-11-29T15:00:00+01:00")
    call("samples aware in Berlin", at_morning, morning, sample_zone=BERLIN, count=8)
    call("starts aware in Berlin", at_ten, ten, starts=_starts(ten, 12, BERLIN))
    call(
        "eight weeks of five-minute samples",
        upto("2026-11-23T08:20:00+01:00", 56, step=300),
        "2026-11-23T08:20:00+01:00",
        settings={"sample_max_age_seconds": 300},
    )
    call(
        "history of 89 days",
        upto("2026-11-23T18:00:00+01:00", 89, step=300),
        "2026-11-23T18:00:00+01:00",
        settings={"history_days": 89, "sample_max_age_seconds": 300},
    )
    call(
        "a recency half-life of 3 days",
        at_morning,
        morning,
        settings={"recency_half_life_days": 3.0},
    )
    call("a coverage of 1", at_ten, ten, settings={"minimum_bucket_coverage": 1.0})
    call(
        "an absence threshold of 0.45",
        at_ten,
        ten,
        settings={"absence_probability_threshold": 0.45},
    )
    call("local correction 900 s", at_ten, ten, settings={"local_correction_seconds": 900})
    call("local correction 4 h", at_ten, ten, settings={"local_correction_seconds": 14400})
    call(
        "in New York",
        upto("2026-11-23T07:31:00-05:00", zone="America/New_York"),
        "2026-11-23T07:31:00-05:00",
        timezone_name="America/New_York",
    )
    call(
        "in UTC",
        upto("2026-11-23T10:00:00+00:00", zone="UTC"),
        "2026-11-23T10:00:00+00:00",
        timezone_name="UTC",
    )

    # The sensor state.
    call("the sensor ends 2 minutes ago: unknown", upto(ten, end=-120), ten)
    call(
        "away 20 minutes: not yet absent",
        upto("2026-11-23T08:05:00+01:00"),
        "2026-11-23T08:05:00+01:00",
    )
    call("away 31 minutes: absent", upto("2026-11-23T08:16:00+01:00"), "2026-11-23T08:16:00+01:00")
    call(
        "an absence delay of 2 h",
        upto("2026-11-23T09:00:00+01:00"),
        "2026-11-23T09:00:00+01:00",
        settings={"absence_delay_seconds": 7200},
    )
    call(
        "an outage breaks the absence chain",
        upto(ten, outages=((21, 8.5, 9.75, "unavailable"),)),
        ten,
    )
    call(
        "estimated samples are no evidence", upto(ten, outages=((21, 9.5, 10.5, "estimated"),)), ten
    )
    call(
        "a week of invalid afternoons",
        upto(morning, outages=tuple((day, 9.0, 21.0, "invalid") for day in range(7, 14))),
        morning,
    )
    nine_fifty = int(to_datetime("2026-11-23T09:50:00+01:00").timestamp())
    flashes = [[nine_fifty, 60, 1, 1.0, "measured"], [nine_fifty + 60, 60, 9, 0.0, "measured"]]
    call("a flash held for 10 minutes", at_ten + flashes, ten)
    call("a flash, hold 0", at_ten + flashes, ten, settings={"occupancy_hold_seconds": 0})
    call("a flash, hold 5 minutes", at_ten + flashes, ten, settings={"occupancy_hold_seconds": 300})
    stamp = int(to_datetime(ten).timestamp())
    duplicate = at_ten + [[stamp - 30, 60, 1, 1.0, "measured"], [stamp - 30, 60, 1, 1.0, "invalid"]]
    call("a replaced sample: the invalid one wins", duplicate, ten)
    call("future samples do not count", at_ten + [[stamp + 60, 60, 30, 1.0, "measured"]], ten)
    call("another key does not count", at_ten, ten, measurement_key="motion_kitchen")
    call(
        "values other than 0 and 1 are invalid",
        at_ten + [[stamp - 120, 60, 2, 0.5, "measured"]],
        ten,
    )

    # Little or no history.
    call("no history at all", [], ten)
    call("no history, no starts", [], ten, starts=[])
    call("a single detection with no history", [[stamp, 60, 1, 1.0, "measured"]], ten)
    for count in (96, 97, 192):
        for state in (0.0, 1.0):
            call(
                f"{count} consecutive slots, constant {state}",
                [[stamp - 900 * count, 900, count + 1, state, "measured"]],
                ten,
                settings={"sample_max_age_seconds": 900, "occupancy_hold_seconds": 0},
            )
    two_days = upto(ten, 2)
    call("unordered segments", list(reversed(two_days)), ten)
    call("all recency weights underflow", two_days, ten, settings={"recency_half_life_days": 1e-8})
    call(
        "equal ignore bounds exclude the entire day",
        two_days,
        ten,
        ignore_windows=[["08:00", "08:00"]],
    )
    call("only this morning", upto(ten, 0), ten)
    call("two days: provisional", two_days, ten)
    call(
        "two days, provisional setback allowed",
        two_days,
        ten,
        settings={"allow_provisional_setback": True},
    )
    call("two days, minimum support 1", two_days, ten, settings={"minimum_support_days": 1})
    sparse = upto(ten, step=120)
    call("samples every 2 minutes cover no quarter hour", sparse, ten)
    call(
        "every 2 minutes with a 3-minute age", sparse, ten, settings={"sample_max_age_seconds": 180}
    )

    # Reported absences.
    evening = "2026-11-23T20:00:00+01:00"
    at_evening = upto(evening)
    holiday = {
        "start": "2026-11-24T06:00:00+01:00",
        "end": "2026-11-26T18:00:00+01:00",
        "label": "Trip",
    }
    call(
        "an absence in the settings",
        at_evening,
        evening,
        count=288,
        settings={"absences": [holiday]},
    )
    call(
        "absences passed instead of the settings",
        at_evening,
        evening,
        count=288,
        settings={"absences": [holiday]},
        absences=[{"start": "2026-11-24T00:00:00", "end": None}],
    )
    call(
        "an empty absence list beats the settings",
        at_evening,
        evening,
        count=48,
        settings={"absences": [holiday]},
        absences=[],
    )
    nine = "2026-11-24T09:00:00+01:00"
    call(
        "a running absence ends tomorrow at 14:07",
        upto(nine),
        nine,
        count=288,
        absences=[{"start": "2026-11-23T07:00:00", "end": "2026-11-25T14:07:00"}],
    )
    call(
        "a return hold of 0",
        upto(nine),
        nine,
        count=288,
        settings={"absence_return_hold_minutes": 0},
        absences=[{"start": "2026-11-23T07:00:00", "end": "2026-11-24T14:00:00"}],
    )
    call(
        "the sensor beats a running absence",
        at_morning,
        morning,
        absences=[{"start": "2026-11-23T07:00:00+01:00"}],
    )
    past = [
        {"start": f"2026-11-{d:02d}T08:00:00+01:00", "end": f"2026-11-{d:02d}T20:00:00+01:00"}
        for d in (9, 10, 11)
    ]
    call("past absences are not learnt", at_morning, morning, absences=past)
    night = "2027-03-28T00:30:00+01:00"
    call(
        "an absence in the spring gap",
        upto(night),
        night,
        absences=[{"start": "2027-03-28T02:30:00", "end": "2027-03-28T03:10:00"}],
    )
    call(
        "an absence that ends in the gap before it starts",
        upto(night),
        night,
        absences=[{"start": "2027-03-28T03:00:00", "end": "2027-03-28T02:30:00"}],
    )

    # Manual corrections.
    def correction(kind: str, issued: str, until_text: str) -> dict[str, Any]:
        return {"zone_id": "living", "kind": kind, "issued_at": issued, "valid_until": until_text}

    call(
        "manual comfort for two hours",
        at_ten,
        ten,
        correction=correction("comfort", "2026-11-23T09:55:00+01:00", "2026-11-23T12:00:00+01:00"),
    )
    call(
        "manual away while the sensor sees someone",
        at_morning,
        morning,
        correction=correction("away", "2026-11-23T07:30:00+01:00", "2026-11-23T10:00:00+01:00"),
    )
    call(
        "manual away while away",
        at_ten,
        ten,
        correction=correction("away", "2026-11-23T09:00:00+01:00", "2026-11-23T20:07:00+01:00"),
    )
    call(
        "an expired correction",
        at_ten,
        ten,
        correction=correction("comfort", "2026-11-23T06:00:00+01:00", "2026-11-23T09:00:00+01:00"),
    )
    call(
        "a correction issued later",
        at_ten,
        ten,
        correction=correction("comfort", "2026-11-23T10:30:00+01:00", "2026-11-23T12:00:00+01:00"),
    )

    # The changes of the clock.
    call("spring: the night of the change", upto(night), night, count=24)
    after = "2027-03-29T07:31:00+02:00"
    call("spring: after the change", upto(after), after)
    autumn = "2026-10-25T01:50:00+02:00"
    call("autumn: the night of the change", upto(autumn), autumn, count=24)
    repeated = "2026-10-25T02:20:00+01:00"
    call("autumn: in the repeated hour", upto(repeated), repeated, count=16)
    week_after = "2026-11-01T07:31:00+01:00"
    call("autumn: a week after", upto(week_after), week_after)

    # Ignore windows: a robot vacuum on workdays while nobody is at home.
    half_past_nine = "2026-11-23T09:30:00+01:00"
    robot = upto(half_past_nine, away=_vacuum)
    call("a robot vacuum counts as presence", robot, half_past_nine, count=12)
    call(
        "a robot vacuum in its ignore window",
        robot,
        half_past_nine,
        count=12,
        ignore_windows=[["10:00", "10:30"]],
    )
    call(
        "an ignore window across midnight",
        robot,
        half_past_nine,
        count=12,
        ignore_windows=[["22:00", "10:30:00"]],
    )
    call(
        "two ignore windows",
        robot,
        half_past_nine,
        count=12,
        ignore_windows=[["T01:00", "0300"], ["10:00", "10:30:00.5"]],
    )
    call(
        "an ignore window with an offset",
        robot,
        half_past_nine,
        count=4,
        ignore_windows=[["10:00+01:00", "10:30"]],
    )
    call(
        "an invalid ignore window",
        robot,
        half_past_nine,
        count=4,
        ignore_windows=[["1:00", "03:00"]],
    )

    # The first interval and the starts.
    five_past = "2026-11-23T10:05:00+01:00"
    at_five_past = upto(five_past)
    call(
        "a partial first interval",
        at_five_past,
        five_past,
        count=4,
        starts=[_at(five_past), *_starts(five_past, 3)],
        first_interval_end=_at("2026-11-23T10:15:00+01:00"),
    )
    call(
        "a first interval end at its limit",
        at_five_past,
        five_past,
        starts=[_at(five_past), _at("2026-11-23T10:20:00+01:00")],
        first_interval_end=_at("2026-11-23T10:20:00+01:00"),
    )
    call("starts every 30 minutes", at_ten, ten, starts=_starts(ten, 40)[::2])
    call("a start at now", at_ten, ten, starts=[_at(ten)])
    call("288 starts", at_ten, ten, count=288)

    # Refusals.
    call(
        "a naive issue time",
        at_ten,
        ten,
        now_value=encode(to_datetime("2026-11-23T10:00:00", in_timezone="UTC", to_naiv=True)),
    )
    call(
        "a naive start",
        at_ten,
        ten,
        starts=[encode(to_datetime("2026-11-23T11:00:00", in_timezone="UTC", to_naiv=True))],
    )
    call("289 starts", at_ten, ten, count=289)
    call("a start before now", at_ten, ten, starts=[_at("2026-11-23T09:59:59+01:00")])
    call(
        "starts out of order",
        at_ten,
        ten,
        starts=[_at("2026-11-23T10:30:00+01:00"), _at("2026-11-23T10:15:00+01:00")],
    )
    call(
        "a repeated start",
        at_ten,
        ten,
        starts=[_at("2026-11-23T10:15:00+01:00"), _at("2026-11-23T10:15:00+01:00")],
    )
    call(
        "a naive first interval end",
        at_five_past,
        five_past,
        count=2,
        first_interval_end=encode(
            to_datetime("2026-11-23T10:15:00", in_timezone="UTC", to_naiv=True)
        ),
    )
    call(
        "a first interval end after the next start",
        at_five_past,
        five_past,
        starts=[_at(five_past), _at("2026-11-23T10:10:00+01:00")],
        first_interval_end=_at("2026-11-23T10:15:00+01:00"),
    )
    call(
        "a first interval end at its start",
        at_five_past,
        five_past,
        starts=[_at("2026-11-23T10:15:00+01:00")],
        first_interval_end=_at("2026-11-23T10:15:00+01:00"),
    )
    call(
        "a first interval end without starts",
        at_five_past,
        five_past,
        starts=[],
        first_interval_end=_at("2026-11-23T10:15:00+01:00"),
    )
    call("an unknown time zone", at_ten, ten, timezone_name="Europe/Atlantis")
    return case


def provider(
    now_us: int,
    ems: Any,
    hours: float | None,
    timezone: str | None,
    settings: dict[str, Any],
    histories: dict[str, list[Segment]],
    stored: str | None,
    corrections: list[dict[str, Any]],
    request: dict[str, Any] | None,
) -> dict[str, Any]:
    """Run the actual provider with local measurements and capture each update_value."""
    reads: list[Any] = []
    writes: list[Any] = []

    async def get_samples(key: str, start: DateTime, end: DateTime) -> list[MeasurementSample]:
        reads.append([key, encode(start), encode(end)])
        return _samples(histories.get(key, []), key, "UTC")

    async def update_value(at: DateTime, values: dict[str, Any]) -> None:
        writes.append([encode(at), values])

    with frozen_process(now_us), tempfile.TemporaryDirectory() as folder:
        if stored is not None:
            (Path(folder) / "presence-absences.json").write_text(stored, encoding="utf-8")
        config = SimpleNamespace(
            presence=PresenceCommonSettings.model_validate(settings),
            prediction=SimpleNamespace(hours=hours),
            general=SimpleNamespace(timezone=timezone, data_folder_path=folder),
        )
        obj: Any = SimpleNamespace(
            config=config,
            ems_start_datetime=decode(ems, {}),
            update_datetime=None,
            measurement=SimpleNamespace(get_samples=get_samples),
            update_value=update_value,
            provider_id=PresenceHistory.provider_id,
            _corrections={},
            _absence_store=None,
        )
        obj.absence_store = lambda: PresenceHistory.absence_store(obj)
        obj.forecast_zone = lambda *args, **kwargs: PresenceHistory.forecast_zone(
            obj, *args, **kwargs
        )
        for correction in corrections:
            PresenceHistory.set_correction(obj, PresenceCorrection.model_validate(correction))
        result = None
        if request is None:
            asyncio.run(PresenceHistory._update_data(obj))
        else:
            estimates = asyncio.run(
                obj.forecast_zone(
                    request["zone"],
                    now=to_datetime(in_timezone="UTC"),
                    starts=[decode(start, {}) for start in request["starts"]],
                    first_interval_end=decode(request.get("end"), {}),
                    publish=request["publish"],
                    absences=[PresenceAbsence.model_validate(a) for a in request["absences"]],
                )
            )
            result = [encode(estimate.model_dump()) for estimate in estimates]
        keys: Any = PresenceDataRecord.configured_data_keys
        return {
            "id": obj.provider_id(),
            "enabled": PresenceHistory.enabled(obj),
            "keys": keys.__func__(obj),
            "reads": reads,
            "writes": writes,
            "updated": encode(obj.update_datetime),
            "estimates": result,
            "store": None if obj._absence_store is None else obj.absence_store().path.name,
        }


def _provider_case() -> Case:
    case = Case(
        "presencehistory/provider",
        provider,
        "PresenceHistory reads and writes by zone, with a frozen clock.",
    )
    now = "2026-11-23T09:00:00Z"
    living = {"measurement_key": KEY}
    rooms = {"living": living, "north-2": {"measurement_key": "hall"}}

    def call(
        label: str,
        *,
        at: str = now,
        ems: str = now,
        hours: float | None = 1,
        timezone: str | None = BERLIN,
        zones: dict[str, Any] | None = None,
        enabled: bool = True,
        stored: str | None = None,
        histories: dict[str, list[Segment]] | None = None,
        corrections: list[dict[str, Any]] | None = None,
        request: dict[str, Any] | None = None,
        **kwargs: Any,
    ) -> None:
        config = {
            "zones": rooms if zones is None else zones,
            "provider": "PresenceHistory" if enabled else None,
            **kwargs,
        }
        case.call(
            label,
            round(to_datetime(at).timestamp() * 1e6),
            _at(ems),
            hours,
            timezone,
            config,
            histories or {},
            stored,
            corrections or [],
            request,
        )

    call("unconfigured", enabled=False, zones={})
    call("disabled with two bindings", enabled=False)
    call("empty histories")
    call("missing timezone", timezone=None)
    call("no horizon", hours=None)
    call("negative horizon", hours=-1)
    call("fractional hour rounds up", hours=0.251)
    call("maximum horizon", hours=96, zones={"living": living})
    call("future EMS start", ems="2026-11-23T12:15:00.001Z")
    call("past EMS start", at="2026-11-23T09:04:59.125Z", history_days=7)
    call("spring change", at="2027-03-28T00:50:00Z", hours=3)
    call("autumn change", at="2026-10-25T00:15:00Z", ems="2026-10-25T00:00:00Z", hours=3)
    samples = {
        KEY: upto(now, 8),
        "hall": [[int(to_datetime(now).timestamp()), 60, 1, 1.0, "measured"]],
    }
    call("one learned zone and one detection", histories=samples)
    call(
        "ignore the hall detection",
        histories=samples,
        zones={"north-2": {"measurement_key": "hall", "ignore_windows": [["09:45", "10:30"]]}},
    )
    trip = {"start": "2026-11-23T09:00:00Z", "zone_ids": ["north-2"]}
    call("only the second zone is away", absences=[trip])
    call("both zones are away", absences=[{"start": now}])
    call(
        "persistent absence",
        stored='{"version":1,"absences":[{"id":"trip","start":"2026-11-23T09:00:00Z","zone_ids":["living"]}]}',
    )
    comfort = {
        "zone_id": "living",
        "kind": "comfort",
        "issued_at": now,
        "valid_until": "2026-11-23T10:00:00Z",
    }
    call("manual comfort while away", absences=[{"start": now}], corrections=[comfort])
    call("replacement correction", corrections=[comfort, {**comfort, "kind": "away"}])
    call("unknown correction zone", corrections=[{**comfort, "zone_id": "missing"}])
    for publish in (True, False):
        call(
            f"thermal request publish={publish}",
            request={
                "zone": "living",
                "publish": publish,
                "starts": _starts(now, 4),
                "end": _at("2026-11-23T09:08:00Z"),
                "absences": [{"start": now, "end": "2026-11-23T09:10:00Z"}, trip],
            },
        )
    call(
        "unknown forecast zone",
        request={"zone": "missing", "publish": False, "starts": [], "absences": []},
    )
    call(
        "offset in ignore window",
        zones={"room": {**living, "ignore_windows": [["10:00+01:00", "11:00"]]}},
    )
    call("invalid local clock", zones={"room": {**living, "ignore_windows": [["25:00", "11:00"]]}})
    return case


def record() -> list[Case]:
    """Record the household forecasts and the provider operations."""
    with _bundled_zone_data():
        return [_provider_case(), _forecast_case()]
