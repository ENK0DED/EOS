"""Golden cases of the date, time, duration and zone field types of the models of EOS.

``rust/crates/eos-pydantic-time`` gives, for every such annotation a model of
``akkudoktoreos`` uses, the validation, errors and dumps of pydantic 2.14.4 /
pydantic-core 2.50.5 (with speedate 0.18.0) and of ``pydantic_extra_types.pendulum_dt``
2.11.2. One small model per annotation, ``x`` of the type and ``y`` of its ``Optional``,
gets every kind of input: ISO strings in each form and near-miss, with and without zone,
fractions of every length, numbers as timestamps, date objects of each class, ``None``
and wrong types, as ``model_validate`` (lax and strict) and ``model_validate_json`` (lax
and strict).

Each call runs in a modelled process (``parity/targets/datetimeutil.py``): the frozen
clock 2024-06-15 10:20:30.123456 UTC, the zone data of the ``tzdata`` package, and the local
zone of ``ctx`` (``UTC``, or ``Europe/Berlin`` for pendulum and the C library). Values are
passed and returned in the form of ``parity/pydantictimecodec.py``.
"""

import datetime
import enum
import json
import math
import warnings
import zoneinfo
from typing import Any, Optional, Union

import pendulum
from pendulum.tz.timezone import FixedTimezone
from pydantic import AwareDatetime, BaseModel, ValidationError, field_serializer, field_validator
from pydantic_extra_types import pendulum_dt

from akkudoktoreos.config.config import GeneralSettings
from akkudoktoreos.core.pydantic import PydanticDateTimeDataFrame
from akkudoktoreos.thermal.thermalmodels import UTCDatetime
from akkudoktoreos.utils import datetimeutil as dtu
from akkudoktoreos.utils.datetimeutil import Date, DateTime, Duration, Time
from parity.case import Case
from parity.pydantictimecodec import decode, encode, error_outcome, instance_outcome
from parity.targets.datetimeutil import _bundled_zone_data, _context, _ctx, _frozen_clock


class DateTimeField(BaseModel):
    """``DateTime`` of ``datetimeutil`` (``pydantic_extra_types.pendulum_dt.DateTime``)."""

    x: DateTime
    y: Optional[DateTime] = None


class DurationField(BaseModel):
    """``Duration`` of ``datetimeutil`` (``pydantic_extra_types.pendulum_dt.Duration``)."""

    x: Duration
    y: Optional[Duration] = None


class DateField(BaseModel):
    """``Date`` of ``datetimeutil`` (``pydantic_extra_types.pendulum_dt.Date``)."""

    x: Date
    y: Optional[Date] = None


class TimeField(BaseModel):
    """``Time`` of ``datetimeutil``, EOS's own class."""

    x: Time
    y: Optional[Time] = None


class TimeListField(BaseModel):
    """``Time`` inside containers: its serializer writes each item."""

    x: list[Time]
    y: Optional[dict[str, Time]] = None


class DatetimeField(BaseModel):
    """``datetime.datetime``."""

    x: datetime.datetime
    y: Optional[datetime.datetime] = None


class AwareField(BaseModel):
    """``pydantic.AwareDatetime``."""

    x: AwareDatetime
    y: Optional[AwareDatetime] = None


class UTCField(BaseModel):
    """``UTCDatetime`` of ``thermal/thermalmodels.py``."""

    x: UTCDatetime
    y: Optional[UTCDatetime] = None


class IntOrDatetimeField(BaseModel):
    """``int | datetime``: pydantic's smart union picks the exact match of either type."""

    x: Union[int, datetime.datetime]
    y: Optional[Union[int, datetime.datetime]] = None


class ZoneOverrideField(BaseModel):
    """A zone name checked as ``GeneralSettings.timezone_override`` is (``config/config.py``)."""

    x: Optional[str]
    y: Optional[str] = None

    @field_validator("x", "y", mode="after")
    @classmethod
    def check(cls, value: Optional[str]) -> Optional[str]:
        """``GeneralSettings.validate_timezone_override``."""
        return GeneralSettings.validate_timezone_override(value)


class ZoneKeyField(BaseModel):
    """A zone name checked as ``PydanticDateTimeDataFrame.tz`` is (``core/pydantic.py``)."""

    x: Optional[str]
    y: Optional[str] = None

    @field_validator("x", "y", mode="after")
    @classmethod
    def check(cls, value: Optional[str]) -> Optional[str]:
        """``PydanticDateTimeDataFrame.validate_timezone``."""
        return PydanticDateTimeDataFrame.validate_timezone(value)


class AnyField(BaseModel):
    """``Any``: values are dumped by pydantic-core's inference serializer."""

    x: Any


# The calls of ``CountField``'s serializer since ``dumps`` began.
_SERIALIZER_CALLS: list[None] = []


class CountField(BaseModel):
    """A plain field serializer that counts its calls: each dump calls it once."""

    x: datetime.datetime

    @field_serializer("x")
    def count(self, value: datetime.datetime) -> int:
        """Return how often the serializer ran since ``dumps`` began."""
        _SERIALIZER_CALLS.append(None)
        return len(_SERIALIZER_CALLS)


class Secret(BaseModel):
    """A field serializer that replaces any value: the dump never sees the value."""

    x: Any

    @field_serializer("x")
    def mask(self, value: Any) -> str:
        """Return ``masked``."""
        return "masked"


class NestedField(BaseModel):
    """A model-typed field: a model instance with date fields is an input."""

    x: DatetimeField
    y: Optional[DateTimeField] = None


class Hour(int, enum.Enum):
    """An enum with ``int`` mixed in."""

    NOON = 12


class Text(enum.StrEnum):
    """A ``StrEnum``."""

    TIME = "12:34"
    STAMP = "2024-01-01T00:00:00Z"
    BAD = "not a time"


class Label(str, enum.Enum):
    """An enum with ``str`` mixed in."""

    DAY = "2024-01-01"
    BAD = "not a time"


class Plain(enum.Enum):
    """An enum without a mixed-in type: pydantic does not read its value."""

    NOON = 12


ENUMS: dict[str, type[enum.Enum]] = {cls.__name__: cls for cls in (Hour, Text, Label, Plain)}


# Folder of the cases of each model below ``pydantic/time``.
FOLDERS: dict[str, str] = {
    "DateTimeField": "pendulum_datetime",
    "DurationField": "pendulum_duration",
    "DateField": "pendulum_date",
    "TimeField": "time",
    "DatetimeField": "datetime",
    "AwareField": "aware_datetime",
    "UTCField": "utc_datetime",
    "IntOrDatetimeField": "int_or_datetime",
    "ZoneOverrideField": "zone_override_field",
    "ZoneKeyField": "zone_key_field",
}

MODELS: dict[str, type[BaseModel]] = {
    cls.__name__: cls
    for cls in (
        DateTimeField,
        DurationField,
        DateField,
        TimeField,
        TimeListField,
        DatetimeField,
        AwareField,
        UTCField,
        IntOrDatetimeField,
        ZoneOverrideField,
        ZoneKeyField,
        AnyField,
        NestedField,
        CountField,
        Secret,
    )
}

UTC_CTX = _ctx("UTC")
BERLIN_CTX = _ctx("Europe/Berlin", tz="Europe/Berlin")
# The clock in winter, 2024-01-15 10:20:30.123456 UTC (EOS's Time compares on today's date).
WINTER_CTX = _ctx("UTC", now=1_705_314_030_123_456)


def validate(ctx: dict[str, Any], model: str, data: Any, kind: str) -> dict[str, Any]:
    """Validate ``data`` with the model named ``model`` in the process of ``ctx``.

    ``kind`` is ``python`` (``model_validate``), ``strict`` (``model_validate(strict=True)``),
    ``json`` (``model_validate_json`` of the text ``data``) or ``json_strict``.
    """
    return validate_in(MODELS, ctx, model, data, kind)


def validate_in(
    models: dict[str, type[BaseModel]], ctx: dict[str, Any], model: str, data: Any, kind: str
) -> dict[str, Any]:
    """``validate`` with the model named ``model`` of ``models``."""
    cls = models[model]
    with _context(ctx):
        try:
            if kind == "python":
                instance = cls.model_validate(decode(data, models, ENUMS))
            elif kind == "strict":
                instance = cls.model_validate(decode(data, models, ENUMS), strict=True)
            elif kind == "json":
                instance = cls.model_validate_json(data)
            else:
                instance = cls.model_validate_json(data, strict=True)
        except ValidationError as error:
            return {"error": error_outcome(error)}
        return {"ok": instance_outcome(instance)}


def dumps(ctx: dict[str, Any], model: str, data: Any) -> dict[str, Any]:
    """Validate ``data``, then dump in mode json and as JSON text, each with its error.

    ``python_json`` is ``model_dump(mode="json")``, ``json`` is ``model_dump_json()``; an
    error is ``["raises", class, message]``. The calls of ``CountField``'s serializer are
    counted from 0 for each call of ``dumps``.
    """
    cls = MODELS[model]
    _SERIALIZER_CALLS.clear()
    with _context(ctx):
        instance = cls.model_validate(decode(data, MODELS, ENUMS))
        outcome: dict[str, Any] = {}
        try:
            outcome["python_json"] = encode(BaseModel.model_dump(instance, mode="json"))
        except ValueError as error:
            outcome["python_json"] = ["raises", type(error).__name__, str(error)]
        try:
            outcome["json"] = BaseModel.model_dump_json(instance)
        except ValueError as error:
            outcome["json"] = ["raises", type(error).__name__, str(error)]
        return outcome


def all_dumps(ctx: dict[str, Any], model: str, data: Any, construct: bool) -> dict[str, Any]:
    """Validate ``data`` (or pass it to ``model_construct``), then dump in every mode.

    ``python`` is ``model_dump()``, ``python_json`` ``model_dump(mode="json")`` and ``json``
    ``model_dump_json()``, each with its error as ``["raises", class, message]``. With
    ``construct``, ``model_construct(**data)`` puts values of any type into the fields, so
    the serializers of the field types see them; pydantic's warnings about such values are
    not part of the outcome.
    """
    cls = MODELS[model]
    with _context(ctx), warnings.catch_warnings():
        warnings.simplefilter("ignore")
        values = decode(data, MODELS, ENUMS)
        instance = cls.model_construct(**values) if construct else cls.model_validate(values)
        outcome: dict[str, Any] = {}
        for key, dump in (
            ("python", lambda: encode(BaseModel.model_dump(instance))),
            ("python_json", lambda: encode(BaseModel.model_dump(instance, mode="json"))),
            ("json", lambda: BaseModel.model_dump_json(instance)),
        ):
            try:
                outcome[key] = dump()
            except ValueError as error:
                outcome[key] = ["raises", type(error).__name__, str(error)]
        return outcome


# The classes of the annotations of ``eos-pydantic-time``, by the name it gives each.
ANNOTATIONS: dict[str, type] = {
    "DateTime": DateTime,
    "Duration": Duration,
    "Date": Date,
    "Time": Time,
    "datetime": datetime.datetime,
    "AwareDatetime": AwareDatetime,
}


def annotation_class_repr(name: str) -> dict[str, str]:
    """``repr(cls)``, ``cls.__module__`` and ``cls.__qualname__`` of an annotation's class."""
    cls = ANNOTATIONS[name]
    return {"repr": repr(cls), "module": cls.__module__, "qualname": cls.__qualname__}


def value_class_repr(ctx: dict[str, Any], value: Any) -> str:
    """``repr(type(value))`` of a decoded date, time, duration or zone object."""
    with _context(ctx):
        return repr(type(decode(value, MODELS, ENUMS)))


def values_equal(ctx: dict[str, Any], first: Any, second: Any) -> bool:
    """``first == second`` of two decoded values, which may raise."""
    with _context(ctx):
        return bool(decode(first, MODELS, ENUMS) == decode(second, MODELS, ENUMS))


def round_trip(ctx: dict[str, Any], model: str, data: Any) -> dict[str, Any]:
    """Validate ``data``, then validate both dumps again and compare with ``==``.

    Returns the outcome of each validation of a dump and whether it equals the first
    instance.
    """
    return round_trip_in(MODELS, ctx, model, data)


def round_trip_in(
    models: dict[str, type[BaseModel]], ctx: dict[str, Any], model: str, data: Any
) -> dict[str, Any]:
    """``round_trip`` with the model named ``model`` of ``models``.

    The dumps are pydantic's (``BaseModel.model_dump``, ``BaseModel.model_dump_json``), also
    for a model that overrides them.
    """
    cls = models[model]
    with _context(ctx):
        first = cls.model_validate(decode(data, models, ENUMS))
        out: dict[str, Any] = {}
        for name, again in (
            ("python", lambda: cls.model_validate(BaseModel.model_dump(first))),
            ("json", lambda: cls.model_validate_json(BaseModel.model_dump_json(first))),
        ):
            try:
                instance = again()
            except ValidationError as error:
                out[name] = {"error": error_outcome(error)}
                continue
            out[name] = {"ok": instance_outcome(instance), "equal": instance == first}
        return out


def equal(ctx: dict[str, Any], model: str, first: Any, second: Any) -> bool:
    """Validate ``first`` and ``second`` with the model named ``model`` and compare with ``==``.

    A comparison that raises (``utcoffset()`` of a zone of 24 hours) raises here.
    """
    cls = MODELS[model]
    with _context(ctx):
        a = cls.model_validate(decode(first, MODELS, ENUMS))
        b = cls.model_validate(decode(second, MODELS, ENUMS))
        return a == b


def validate_timezone_override(value: Optional[str]) -> Optional[str]:
    """``GeneralSettings.validate_timezone_override`` of ``config/config.py``."""
    return GeneralSettings.validate_timezone_override(value)


def validate_timezone(value: Optional[str]) -> Optional[str]:
    """``PydanticDateTimeDataFrame.validate_timezone`` of ``core/pydantic.py``."""
    return PydanticDateTimeDataFrame.validate_timezone(value)


def _json_object(text: str) -> str:
    """Return the JSON text ``{"x": <text>}``."""
    return '{"x": ' + text + "}"


def _zones() -> dict[str, Any]:
    return {
        "berlin": pendulum.timezone("Europe/Berlin"),
        "utc": pendulum.timezone("UTC"),
        "zoneinfo": zoneinfo.ZoneInfo("Europe/Berlin"),
        "fixed": FixedTimezone(5400, "+01:30"),
        "timezone": datetime.timezone(datetime.timedelta(hours=-3)),
        "named": datetime.timezone(datetime.timedelta(hours=2), "XYZ"),
        "stdutc": datetime.timezone.utc,
    }


def _seconds_zone(seconds: float) -> datetime.timezone:
    return datetime.timezone(datetime.timedelta(seconds=seconds))


def _objects() -> list[tuple[str, Any]]:
    """Date, time, duration and zone objects of every class EOS passes."""
    zone = _zones()
    from pydantic_core import TzInfo

    return [
        ("stdlib naive", datetime.datetime(2024, 3, 31, 2, 30, 15, 250)),
        ("stdlib naive fold", datetime.datetime(2024, 10, 27, 2, 30, fold=1)),
        ("stdlib utc", datetime.datetime(2024, 1, 1, 12, 0, tzinfo=zone["stdutc"])),
        ("stdlib -03:00", datetime.datetime(2024, 1, 1, 12, 0, 0, 5, tzinfo=zone["timezone"])),
        ("stdlib named", datetime.datetime(2024, 7, 1, 12, 0, tzinfo=zone["named"])),
        ("stdlib zoneinfo", datetime.datetime(2024, 7, 1, 12, 0, tzinfo=zone["zoneinfo"])),
        ("stdlib berlin gap", datetime.datetime(2024, 3, 31, 2, 30, tzinfo=zone["berlin"])),
        ("stdlib TzInfo", datetime.datetime(2024, 1, 1, 0, 0, tzinfo=TzInfo(-1800))),
        ("pendulum berlin", pendulum.datetime(2024, 10, 27, 2, 30, tz="Europe/Berlin")),
        (
            "pendulum berlin fold 0",
            pendulum.DateTime(2024, 10, 27, 2, 30, tzinfo=zone["berlin"], fold=0),
        ),
        ("pendulum fixed", pendulum.DateTime(2024, 1, 1, 0, 0, 0, 999999, tzinfo=zone["fixed"])),
        ("pendulum naive", pendulum.DateTime(2024, 1, 1, 6, 0)),
        ("pydantic utc", pendulum_dt.DateTime(2024, 2, 29, 23, 59, 59, tzinfo=zone["utc"])),
        ("stdlib year 1", datetime.datetime(1, 1, 1, tzinfo=zone["stdutc"])),
        ("stdlib year 9999", datetime.datetime(9999, 12, 31, 23, 59, 59, 999999)),
        ("date", datetime.date(2024, 2, 29)),
        ("pendulum date", pendulum.Date(2024, 1, 1)),
        ("pydantic date", pendulum_dt.Date(1999, 12, 31)),
        ("time", datetime.time(12, 30)),
        ("time aware", datetime.time(12, 30, 0, 1, tzinfo=zone["timezone"])),
        ("pendulum time", pendulum.Time(23, 59, 59, 999999)),
        ("pendulum time berlin", pendulum.Time(8, 0, tzinfo=zone["berlin"])),
        (
            "eos time",
            dtu.Time._create_from_pendulum_time(pendulum.Time(6, 15).replace(tzinfo=zone["utc"])),
        ),
        ("timedelta", datetime.timedelta(days=1, seconds=3661, microseconds=500)),
        ("timedelta negative", datetime.timedelta(seconds=-1)),
        ("timedelta zero", datetime.timedelta(0)),
        ("timedelta max", datetime.timedelta.max),
        ("pendulum zero", pendulum.Duration()),
        # total_seconds() * 1e6 of the fraction is 0.99999999991...: rounded, not cut.
        ("pendulum 1.000001 s", pendulum.Duration(seconds=1, microseconds=1)),
        ("pendulum duration", pendulum.Duration(years=1, months=2, days=10, minutes=5)),
        ("pendulum negative", pendulum.Duration(days=-3, hours=-4)),
        ("pydantic duration", pendulum_dt.Duration(weeks=2, seconds=1, microseconds=7)),
        ("pendulum signed parts", pendulum.Duration(seconds=-1, microseconds=-2)),
        # Years and months beyond 64 bits of days that cancel to minus one day.
        (
            "pendulum extreme",
            pendulum.Duration(years=758085372892173354, months=-(2**63), days=29),
        ),
        # The largest days speedate writes, reached only after rounding total_seconds().
        (
            "pendulum days limit",
            pendulum.Duration(days=999999999, seconds=86399, microseconds=999999),
        ),
        ("stdlib +59.5 s", datetime.datetime(2024, 1, 1, tzinfo=_seconds_zone(59.5))),
        ("stdlib fixed 100 h", datetime.datetime(2024, 2, 29, tzinfo=FixedTimezone(360000))),
        ("stdlib fixed above i32", datetime.datetime(2024, 2, 29, tzinfo=FixedTimezone(2**31))),
        (
            "stdlib fixed below i32",
            datetime.datetime(2024, 2, 29, tzinfo=FixedTimezone(-(2**31) - 1)),
        ),
        ("int enum", Hour.NOON),
        ("str enum time", Text.TIME),
        ("str enum stamp", Text.STAMP),
        ("str mixin", Label.DAY),
        # f-strings of the messages write `Label.BAD` here and the content for `Text`.
        ("str enum bad", Text.BAD),
        ("str mixin bad", Label.BAD),
        ("plain enum", Plain.NOON),
        ("zone", zone["berlin"]),
    ]


NUMBERS: list[Any] = [
    0, 1, -1, 86399, 86400, 1704067200, 20_000_000_000, 20_000_000_001, -20_000_000_001,
    1_704_067_200_123, 253402300799, 253402300800, -62167219200, -62167219201,
    -62135596800, 2**63 - 1, -(2**63), 2**64, -(2**70), 1704067200.5, 1704067200.123456789,
    0.5, -0.5, 1e-7, 20_000_000_000.5, 1.7e12 + 0.25, 1e20, -1e20, math.nan, math.inf,
    -math.inf, -0.0, True, False,
    # The last second and millisecond of 9999 as milliseconds, and the first beyond.
    253402300799000, 253402300799999, 253402300800000,
]  # fmt: skip

OTHERS: list[Any] = [
    None, [], [12, 30], {}, {"hour": 1}, b"2024-01-01T00:00:00Z", b"",
    # Tuples: to_time pads to four items and drops the rest.
    (12, 34, 56, 123456, b"x"), (12, 34), (), (25, 0), (12, 34, 56, 123456, "Europe/Berlin", 1),
]  # fmt: skip

DATETIME_STRINGS: list[str] = [
    "2024-01-01T00:00:00", "2024-01-01T00:00:00Z", "2024-01-01t00:00:00z",
    "2024-01-01 00:00:00+01:00", "2024-01-01_00:00", "2024-01-01T00:00+0100",
    "2024-01-01T00:00:00−01:00", "2024-01-01T00:00:00−", "2024-01-01T00:00:00-23:59",
    "2024-01-01T00:00:00+24:00", "2024-01-01T00:00:00+01:60", "2024-01-01T00:00:00+01",
    "2024-01-01T00:00:00+1:00", "2024-01-01T00:00:00 +01:00", "2024-01-01T00:00:00Zjunk",
    "2024-01-01T00:00:00.1", "2024-01-01T00:00:00.12", "2024-01-01T00:00:00.123",
    "2024-01-01T00:00:00.1234", "2024-01-01T00:00:00.12345", "2024-01-01T00:00:00.123456",
    "2024-01-01T00:00:00.1234567", "2024-01-01T00:00:00.123456789012Z",
    "2024-01-01T00:00:00,5+02:00", "2024-01-01T00:00:00.", "2024-01-01T00:00:00.Z",
    "2024-01-01T23:59:60", "2024-01-01T24:00:00", "2024-01-01T00:60", "2024-01-01T00:00:61",
    "2024-01-01T00:0", "2024-01-01T0", "2024-01-01T", "2024-01-01X00:00",
    "2024-02-29T12:00:00", "2023-02-29T12:00:00", "2024-02-30", "2024-04-31", "2024-13-01",
    "2024-00-10", "2024-01-00", "2024-01-01", "2024-01-01Z", "2024-01-1", "2024-1-01",
    "20240101", "20240101T120000", "2024-W01-1", "2024-001", "2024-06", "2024",
    "0000-01-01T00:00:00", "0000-01-01", "0001-01-01T00:00:00Z", "9999-12-31T23:59:59.999999",
    "2024-03-31T02:30:00", "2024-10-27T02:30:00+01:00", "2024-06-15T10:20:30.123456+02:00",
    " 2024-01-01T00:00:00", "2024-01-01T00:00:00 ", "", "now", "today", "12:00", "12:00:00Z",
    "1704067200", "1704067200.5", "1704067200.", ".5", "-.5", "+1704067200", "-1",
    "1704067200123", "20000000001", "1e9", "1.5e3", "1_704_067_200", "99999999999999999999",
    "99999999999999999999.5", "1704067200.1234567", "nan", "inf", "0x10",
    "2024-01-01T12:00:00 Europe/Berlin", "P1D", "PT1H", "2024-01-01/2024-01-02",
    "2024-01-01T00:00:00/P1D", "Mon, 01 Jan 2024 12:00:00", "January 1st 2024",
    "٢٠٢٤-01-01T00:00:00", "garbage",
    # UTC conversion beyond both ends of the calendar.
    "0001-01-01T00:00:00+00:01", "9999-12-31T23:59:59-00:01", "0001-01-01T00:00:00-00:01",
    "9999-12-31T23:59:59.999999+00:01",
]  # fmt: skip

DURATION_STRINGS: list[str] = [
    "P1D", "PT1H", "PT1M", "PT1S", "PT0.5S", "PT1.000001S", "P1Y2M3DT4H5M6.789S", "P1W",
    "P2W3D", "-P1D", "-PT1H30M", "--P1D", "P", "-P", "PT", "P0D", "PT0S", "P1DT", "PT36H",
    "P1.5D", "PT1.5H", "P1M", "P1Y", "-P1Y2M", "P1D/P2D", "PT1H/2024-01-01T00:00:00",
    "2024-01-01T00:00:00/2024-01-02T12:00:00", "2024-01-01", "12:00", "1 day", "86400", "",
    "p1d", "P1d", "PT1H ", " PT1H", "P-1D", "PT-1H", "P1DT1H1M1.5S", "P99999999D",
    "P1Y1Y", "PT1M1H", "1:00:00", "now",
    # Negated intervals: Interval.__neg__ swaps the ends.
    "-2024-01-01/2024-01-03", "-2024-02-28/2024-03-01", "-2023-02-28/2023-03-01",
    "-2024-12-31T23:00:00/2025-01-01T01:30:00", "--2024-01-01/2024-01-03",
    "-PT1H/2024-01-01T00:00:00", "-2024-01-31/P1M", "-2024-01-31/2024-03-01",
    "-2023-01-15T10:00:00/2024-03-01T00:00:00", "-2024-03-31/2024-02-29",
]  # fmt: skip

DATE_STRINGS: list[str] = [
    "2024-01-01", "2024-02-29", "2023-02-29", "2024-13-01", "0000-01-01", "0001-01-01",
    "9999-12-31", "2024-01-01T12:00:00+05:00", "2024-01-01T23:30:00-05:00", "2024-W01-1",
    "2024-001", "20240101", "2024-06", "2024", "12:00", "now", "today", "", "P1D",
    "2024-01-01/2024-01-02", "1704067200", "Mon, 01 Jan 2024", "garbage", " 2024-01-01",
]  # fmt: skip

TIME_STRINGS: list[str] = [
    "12:00", "12:00:00", "12:00:00.5", "12:00:00.123456", "23:59:59.9999999", "00:00",
    "24:00", "12:60", "25:00", "12", "1200", "12h", "12:00 Europe/Berlin",
    "12:00 UTC", "12:00:00Z", "12:00+02:00", "12:00 +02:00", "12:00-0530", "T12:00",
    "12:00 PM", "noon", "2024-01-01T12:00:00", "2024-01-01T12:00:00+01:00", "", "now",
    "12:00 Mars/Olympus", "12:00:00.123456 UTC", "06:15:00.000000 Europe/Berlin",
]  # fmt: skip

ZONE_NAMES: list[Optional[str]] = [
    None, "Europe/Berlin", "europe/berlin", "UTC", "utc", "Etc/UTC", "GMT", "Z", "CET",
    "US/Eastern", "Asia/Kolkata", "Mars/Olympus", "", " Europe/Berlin", "Europe/Berlin ",
    "../etc/passwd", "/Europe/Berlin", "Europe//Berlin", "Europe/Berlin/", "+01:00", "local",
    "Europe\\Berlin", "\x00",
]  # fmt: skip


def _strings_for(model: str) -> list[str]:
    if model in ("ZoneOverrideField", "ZoneKeyField"):
        return [name for name in ZONE_NAMES if name is not None]
    if model == "DurationField":
        return DURATION_STRINGS
    if model == "DateField":
        return DATE_STRINGS
    if model == "TimeField":
        return TIME_STRINGS
    return DATETIME_STRINGS


def _json_number(value: Any) -> str:
    """The JSON text of a number (jiter reads ``NaN``, ``Infinity`` and ``-Infinity``)."""
    if type(value) is bool:
        return "true" if value else "false"
    if type(value) is float and math.isnan(value):
        return "NaN"
    if type(value) is float and math.isinf(value):
        return "Infinity" if value > 0 else "-Infinity"
    return json.dumps(value)


# A duration whose years and days cancel out: ``days - 365 * years`` exceeds 64 bits.
_WIDE_YEARS = 25269512429739112


def _model_objects(model: str) -> list[tuple[str, Any]]:
    """Inputs of one model only, given in lax mode in the UTC process."""
    if model == "TimeField":
        # ``Time._validate`` writes the input with an f-string: enum members inside a
        # container appear as their ``repr``; ``None`` alone has a message of its own.
        members = [Hour.NOON, Label.DAY, Text.TIME, Plain.NOON]
        out: list[tuple[str, Any]] = [("list of None", [None])]
        for member in members:
            name = f"{type(member).__name__}.{member.name}"
            out += [
                (f"list of {name}", [member]),
                (f"dict of {name}", {"a": member}),
                (f"list of a tuple of {name}", [(member,)]),
            ]
        return out
    if model in ("DatetimeField", "AnyField"):
        wide = pendulum.Duration(years=_WIDE_YEARS, days=-365 * _WIDE_YEARS)
        return [("pendulum years beyond the days", wide)]
    return []


def _validate_case(model: str, description: str) -> Case:
    """The case ``validate`` of one model: every input of every kind."""
    case = Case(f"pydantic/time/{FOLDERS[model]}/validate", validate, description)
    strings = _strings_for(model)
    objects = _objects()

    def call(label: str, ctx: dict[str, Any], data: Any, kind: str) -> None:
        zone = "UTC" if ctx is UTC_CTX else "Berlin"
        case.call(f"{model} {zone} {kind} {label}", ctx, model, data, kind)

    for ctx in (UTC_CTX, BERLIN_CTX):
        for index, text in enumerate(strings):
            call(f"str #{index} {text!r:.50}", ctx, {"x": text}, "python")
        for label, value in objects:
            call(f"object {label}", ctx, {"x": encode(value)}, "python")
    for index, number in enumerate(NUMBERS):
        call(f"number #{index} {number!r}", UTC_CTX, {"x": encode(number)}, "python")
    for index, other in enumerate(OTHERS):
        call(f"other #{index} {other!r}", UTC_CTX, {"x": encode(other)}, "python")
    for label, value in _model_objects(model):
        call(f"object {label}", UTC_CTX, {"x": encode(value)}, "python")
    for index, text in enumerate(strings[::3]):
        call(f"str #{index} {text!r:.50}", UTC_CTX, {"x": text}, "strict")
    for label, value in objects:
        call(f"object {label}", UTC_CTX, {"x": encode(value)}, "strict")
    for index, number in enumerate(NUMBERS[::4]):
        call(f"number #{index} {number!r}", UTC_CTX, {"x": encode(number)}, "strict")
    for index, other in enumerate(OTHERS):
        call(f"other #{index} {other!r}", UTC_CTX, {"x": encode(other)}, "strict")
    for kind in ("json", "json_strict"):
        for index, text in enumerate(strings if kind == "json" else strings[::3]):
            call(f"str #{index} {text!r:.50}", UTC_CTX, _json_object(json.dumps(text)), kind)
        for index, number in enumerate(NUMBERS if kind == "json" else NUMBERS[::4]):
            literal = _json_number(number)
            call(f"number #{index} {literal}", UTC_CTX, _json_object(literal), kind)
        for text in ("null", "[]", "{}", '"\\ud800"', "[1704067200]"):
            call(f"other {text}", UTC_CTX, _json_object(text), kind)
    # The optional field, a missing field and a value that is not a dict.
    first = strings[0] if model != "TimeField" else "12:00"
    call("y None", UTC_CTX, {"x": first, "y": None}, "python")
    call("y set", UTC_CTX, {"x": first, "y": first}, "python")
    call("y wrong", UTC_CTX, {"x": first, "y": encode([1])}, "python")
    call("missing", UTC_CTX, {}, "python")
    call("not a dict", UTC_CTX, encode([1]), "python")
    call("json y null", UTC_CTX, '{"x": ' + json.dumps(first) + ', "y": null}', "json")
    return case


def _instance_case() -> Case:
    """Model instances with date fields as input: a model-typed field and ``model_validate``."""
    case = Case(
        "pydantic/time/nested_field/validate",
        validate,
        "Instances of models with date fields, held in a model-typed field and given to "
        "model_validate: pydantic keeps an instance of the class as it is.",
    )
    utc = DatetimeField(x=datetime.datetime(2024, 1, 1, 12, 0, 0, 500000, tzinfo=datetime.UTC))
    berlin = DateTimeField(x=pendulum.datetime(2024, 10, 27, 2, 30, tz="Europe/Berlin"))
    calls = [
        ("NestedField", "instance in x", {"x": encode(utc)}),
        ("NestedField", "instances in x and y", {"x": encode(utc), "y": encode(berlin)}),
        ("NestedField", "dict in x", {"x": {"x": "2024-01-01T12:00:00Z"}}),
        ("NestedField", "instance of another model in x", {"x": encode(berlin)}),
        ("NestedField", "instance", encode(NestedField(x=utc, y=berlin))),
        ("DatetimeField", "instance", encode(utc)),
        ("DateTimeField", "instance", encode(berlin)),
        ("DatetimeField", "instance of another model", encode(berlin)),
        # The JSON of the error writes the input with Secret's serializer.
        (
            "DatetimeField",
            "instance with a field serializer",
            {
                "x": encode(
                    Secret(x=pendulum.Duration(days=999999999, seconds=86399, microseconds=999999))
                )
            },
        ),
    ]
    for kind in ("python", "strict"):
        for model, label, data in calls:
            case.call(f"{model} UTC {kind} {label}", UTC_CTX, model, data, kind)
    return case


def _values_equal_case() -> Case:
    """``==`` of containers holding date-times whose ``utcoffset()`` raises."""
    case = Case(
        "pydantic/time/values_equal",
        values_equal,
        "== of dicts and lists: entries compare in the order of the left side, and the "
        "error of a comparison propagates.",
    )

    def raising() -> Any:
        # A fresh zone of 24 hours for each side: == calls utcoffset(), which raises.
        return encode(datetime.datetime(2024, 1, 1, tzinfo=FixedTimezone(86400)))

    pairs = [
        ("dict", {"x": raising()}, {"x": raising()}),
        ("dict, a differing entry first", {"a": 1, "x": raising()}, {"a": 2, "x": raising()}),
        ("dict, the raising entry first", {"x": raising(), "a": 1}, {"x": raising(), "a": 2}),
        (
            "dict, the right side in another order",
            {"a": 1, "x": raising()},
            {"x": raising(), "a": 1},
        ),
        ("dict, a missing key", {"x": raising()}, {"y": raising()}),
        ("dict, another length", {"x": raising()}, {"x": raising(), "a": 1}),
        ("dict in a list", ["list", {"x": raising()}], ["list", {"x": raising()}]),
        ("list in a dict", {"x": ["list", raising()]}, {"x": ["list", raising()]}),
    ]
    for label, first, second in pairs:
        case.call(label, UTC_CTX, first, second)
    return case


def _equal_case() -> Case:
    """``==`` of two instances of a model, by the clock (winter, summer) and across midnight."""
    case = Case(
        "pydantic/time/equal",
        equal,
        "Two inputs validated with one model and compared with ==: EOS's Time compares "
        "aware times in UTC on today's date.",
    )
    pairs = [
        ("12:00 Europe/Berlin", "10:00 UTC"),
        ("12:00 Europe/Berlin", "11:00 UTC"),
        ("12:00 Europe/Berlin", "12:00 Europe/London"),
        ("13:00 Europe/Berlin", "12:00 Europe/London"),
        ("00:30 Europe/Berlin", "22:30 UTC"),
        ("00:30 Europe/Berlin", "23:30 UTC"),
        ("23:30 America/New_York", "03:30 UTC"),
        ("23:30 America/New_York", "04:30 UTC"),
        ("12:00", "12:00 UTC"),
        ("12:00:00.000001 UTC", "12:00 UTC"),
    ]

    def naive() -> Any:
        return encode(dtu.Time._create_from_pendulum_time(pendulum.Time(11, 22)))

    pendulum_time = encode(pendulum.Time(11, 22))
    for ctx, clock in ((UTC_CTX, "summer"), (WINTER_CTX, "winter"), (BERLIN_CTX, "summer Berlin")):
        for first, second in pairs:
            case.call(
                f"TimeField {clock} {first!r} {second!r}",
                ctx,
                "TimeField",
                {"x": first},
                {"x": second},
            )
        case.call(
            f"TimeField {clock} naive objects", ctx, "TimeField", {"x": naive()}, {"x": naive()}
        )
        case.call(
            f"TimeField {clock} naive and pendulum",
            ctx,
            "TimeField",
            {"x": naive()},
            {"x": pendulum_time},
        )
        case.call(
            f"TimeField {clock} naive and text", ctx, "TimeField", {"x": naive()}, {"x": "11:22"}
        )
    for model in ("DateTimeField", "DatetimeField"):
        case.call(
            f"{model} +24:00 objects",
            UTC_CTX,
            model,
            {"x": encode(datetime.datetime(2024, 1, 1, tzinfo=FixedTimezone(86400)))},
            {"x": encode(datetime.datetime(2024, 1, 1, tzinfo=FixedTimezone(86400)))},
        )
        case.call(
            f"{model} offsets",
            UTC_CTX,
            model,
            {"x": "2024-01-01T01:00:00+01:00"},
            {"x": "2024-01-01T00:00:00Z"},
        )

    def raising() -> Any:
        return encode(datetime.datetime(2024, 1, 1, tzinfo=FixedTimezone(86400)))

    # A dict in a model, and a dict in a list in a model: the error propagates.
    for label, wrap in (
        ("dict", lambda v: {"x": v}),
        ("list of a dict", lambda v: ["list", {"x": v}]),
    ):
        case.call(
            f"AnyField +24:00 objects in a {label}",
            UTC_CTX,
            "AnyField",
            {"x": wrap(raising())},
            {"x": wrap(raising())},
        )
    return case


def _class_repr_cases() -> list[Case]:
    """The class reprs of the annotations and of every object class the codec builds."""
    annotations = Case(
        "pydantic/time/annotation_class_repr",
        annotation_class_repr,
        "repr, __module__ and __qualname__ of the class of each annotation: the classes of "
        "pendulum_dt that datetimeutil exports, EOS's Time, datetime and AwareDatetime.",
    )
    for name in ANNOTATIONS:
        annotations.call(name, name)
    values = Case(
        "pydantic/time/value_class_repr",
        value_class_repr,
        "repr(type(value)) of the date, time, duration and zone objects of every class.",
    )
    zone = _zones()
    from pydantic_core import TzInfo

    objects = [
        *_objects(),
        *((f"zone {name}", tz) for name, tz in zone.items()),
        ("zone TzInfo", TzInfo(3600)),
        ("zone fixed 3600", FixedTimezone(3600)),
    ]
    for label, value in objects:
        values.call(label, UTC_CTX, encode(value))
    return [annotations, values]


def _time_list_case() -> Case:
    """``list[Time]`` and ``dict[str, Time]``: the serializer of ``Time`` for each item."""
    case = Case(
        "pydantic/time/time_list/all_dumps",
        all_dumps,
        "Time in a list and in the values of a dict: Time._serialize writes each item, in "
        "every dump mode.",
    )
    for ctx in (UTC_CTX, BERLIN_CTX):
        zone = "UTC" if ctx is UTC_CTX else "Berlin"
        case.call(
            f"TimeListField {zone} items",
            ctx,
            "TimeListField",
            {
                "x": encode(["12:00", "06:15:00.000000 Europe/Berlin", "12:00+02:00"]),
                "y": encode({"a": "08:30"}),
            },
            False,
        )
        case.call(f"TimeListField {zone} empty", ctx, "TimeListField", {"x": encode([])}, False)
    return case


def _construct_case() -> Case:
    """Values of every class in the fields of ``Time`` and ``Duration``."""
    case = Case(
        "pydantic/time/construct/all_dumps",
        all_dumps,
        "model_construct puts values of every class into fields of Time and Duration: "
        "Time._serialize reads tzinfo and calls format, the serializer of pendulum_dt.Duration "
        "calls to_iso8601_string in mode json, and both raise AttributeError for a value "
        "without them.",
    )
    from pydantic_core import TzInfo

    eos_time = dtu.Time._create_from_pendulum_time(pendulum.Time(12, 0))
    values: list[tuple[str, Any]] = [
        ("None", None),
        ("int", 5),
        ("str", "12:00"),
        ("list of eos time", [eos_time]),
        # str(TzInfo(-1800)) is "-00:30": Time._serialize writes the offset with ZZ.
        ("pendulum TzInfo", pendulum.DateTime(2024, 1, 1, 12, 0, 0, 5, tzinfo=TzInfo(-1800))),
        *_objects(),
    ]
    for model in ("TimeField", "DurationField"):
        for label, value in values:
            case.call(f"{model} {label}", UTC_CTX, model, {"x": encode(value)}, True)
    # The items of a list: None is an item the serializer receives too.
    items: list[tuple[str, Any]] = [
        ("None", None),
        ("int", 5),
        ("eos time", eos_time),
        ("pendulum time", pendulum.Time(8, 0)),
        ("stdlib time", datetime.time(12, 30)),
        ("pendulum datetime", pendulum.datetime(2024, 1, 1, 12, 30, tz="Europe/Berlin")),
    ]
    for label, value in items:
        case.call(
            f"TimeListField list of {label}",
            UTC_CTX,
            "TimeListField",
            {"x": encode([value])},
            True,
        )
    return case


def record() -> list[Case]:
    """Record the cases of the date field types."""
    with _bundled_zone_data(), _frozen_clock():
        cases = [
            _validate_case(
                "DateTimeField",
                "DateTime of datetimeutil (pendulum_dt): pydantic-core's datetime parser in the "
                "handler of the wrap validator, then pendulum.parse(strict=True) and "
                "DateTime.instance.",
            ),
            _validate_case(
                "DurationField",
                "Duration of datetimeutil (pendulum_dt): the wrap validator that never calls its "
                "handler, pendulum.parse(exact=True), and the ISO 8601 text of the JSON dump.",
            ),
            _validate_case(
                "DateField",
                "Date of datetimeutil (pendulum_dt): pendulum.parse and Date(year, month, day).",
            ),
            _validate_case(
                "TimeField",
                "Time of datetimeutil: Time._validate (to_time) after any_schema and the plain "
                "serializer Time._serialize, also in mode python.",
            ),
            _validate_case(
                "DatetimeField",
                "datetime.datetime: speedate 0.18.0 as pydantic-core 2.50.5 calls it, the "
                "fallback to a date, timestamps by magnitude, TzInfo.",
            ),
            _validate_case(
                "AwareField", "pydantic.AwareDatetime: datetime_schema(tz_constraint='aware')."
            ),
            _validate_case(
                "UTCField",
                "UTCDatetime of thermal/thermalmodels.py: AwareDatetime and UTC.convert.",
            ),
            _validate_case(
                "IntOrDatetimeField",
                "int | datetime: the smart union of pydantic-core with the datetime validator.",
            ),
            _validate_case(
                "ZoneOverrideField",
                "A zone name with the field validator of GeneralSettings.timezone_override.",
            ),
            _validate_case(
                "ZoneKeyField",
                "A zone name with the field validator of PydanticDateTimeDataFrame.tz.",
            ),
        ]
        trips = Case(
            "pydantic/time/round_trip",
            round_trip,
            "Validate, dump in both modes, validate the dump again and compare with ==.",
        )
        samples = {
            "DateTimeField": ["2024-01-01T00:00:00.5+01:30", "2024-10-27T02:30:00", "12:00"],
            "DurationField": ["P1Y2M3DT4H5M6.789S", "-PT1H30M", "P0D", "PT0.000001S"],
            "DateField": ["2024-02-29", "2024-01-01T23:30:00-05:00"],
            "TimeField": ["12:00", "06:15:00.000000 Europe/Berlin", "12:00+02:00"],
            "DatetimeField": ["2024-01-01T00:00:00.5+01:30", "2024-01-01", "1704067200"],
            "AwareField": ["2024-01-01T00:00:00-23:59", "2024-01-01T00:00:00Z"],
            "UTCField": ["2024-10-27T02:30:00+01:00", "2024-01-01T00:00:00.000001-01:00"],
        }
        for model, texts in samples.items():
            for ctx in (UTC_CTX, BERLIN_CTX):
                zone = "UTC" if ctx is UTC_CTX else "Berlin"
                for text in texts:
                    trips.call(f"{model} {zone} {text!r}", ctx, model, {"x": text, "y": text})
        # A fresh zone of 24 hours: == of the dumps raises in utcoffset().
        fixed = FixedTimezone(86400)
        wall = datetime.datetime(2024, 10, 27, 2, 30, 0, 987654, tzinfo=fixed)
        for model in ("DateTimeField", "DatetimeField"):
            trips.call(f"{model} UTC object +24:00", UTC_CTX, model, {"x": encode(wall)})
        # A Berlin wall time in the fold: its JSON dump has a fixed offset, and == of an
        # ambiguous time with one of another zone is False (PEP 495), for both folds.
        berlin = zoneinfo.ZoneInfo("Europe/Berlin")
        for fold in (0, 1):
            ambiguous = datetime.datetime(2024, 10, 27, 2, 30, 0, 987654, tzinfo=berlin, fold=fold)
            trips.call(
                f"DatetimeField UTC object Berlin fold {fold}",
                UTC_CTX,
                "DatetimeField",
                {"x": encode(ambiguous)},
            )
        # A naive EOS Time: its dump has no zone, and validating it again attaches the local
        # zone in both dump modes: 11:22 UTC in UTC (not equal), 11:22 Europe/Berlin in
        # Berlin (equal).
        naive = dtu.Time._create_from_pendulum_time(pendulum.Time(11, 22))
        for ctx, zone in ((UTC_CTX, "UTC"), (BERLIN_CTX, "Berlin")):
            trips.call(
                f"TimeField {zone} object naive eos time", ctx, "TimeField", {"x": encode(naive)}
            )
        cases.append(trips)
        cases.append(_equal_case())
        cases.append(_values_equal_case())
        any_dumps = Case(
            "pydantic/time/any_field/dumps",
            dumps,
            "Date objects in an Any field: the inference serializer, also where it raises.",
        )
        limit = pendulum.Duration(days=999999999, seconds=86399, microseconds=999999)
        any_objects = [
            *_objects(),
            *_model_objects("AnyField"),
            # A failure inside a list, and two failures in one list: the first in the order
            # of the dump is raised.
            ("list pendulum days limit", [limit]),
            ("list bytes and pendulum days limit", [b"\xff", limit]),
        ]
        for label, value in any_objects:
            any_dumps.call(f"AnyField object {label}", UTC_CTX, "AnyField", {"x": encode(value)})
        cases.append(any_dumps)
        serializer_dumps = Case(
            "pydantic/time/field_serializer/dumps",
            dumps,
            "A plain field serializer that counts its calls: each dump calls it once.",
        )
        serializer_dumps.call("CountField UTC date", UTC_CTX, "CountField", {"x": "2024-01-01"})
        # A control the replay compares: the validation fails before any dump.
        serializer_dumps.call(
            "CountField UTC not a date", UTC_CTX, "CountField", {"x": "not a date"}
        )
        cases.append(serializer_dumps)
        cases.append(_time_list_case())
        cases.extend(_class_repr_cases())
        cases.append(_construct_case())
        cases.append(_instance_case())
        for function in (validate_timezone_override, validate_timezone):
            zones = Case(
                f"pydantic/time/zones/{function.__name__}",
                function,
                "A zone name held in a str field and checked by a field validator.",
            )
            for name in ZONE_NAMES:
                zones.call(f"{name!r:.40}", name)
            cases.append(zones)
        return cases
