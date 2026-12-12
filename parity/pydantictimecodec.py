"""Python values and pydantic outcomes with dates, in the form of a golden case.

``parity/pydanticcodec.py`` writes the values a pydantic model receives and returns; this
module adds the date, time, duration and zone objects of the models of EOS. A date object
is a tagged list, the other values are those of ``pydanticcodec``:

- ``datetime.datetime`` and its subclasses:
  ``["datetime", "<class>", [year, month, day, hour, minute, second, microsecond], fold, zone]``
  with the class ``stdlib``, ``pendulum`` or ``pydantic`` (``pydantic_extra_types``).
- ``datetime.date``: ``["date", "<class>", [year, month, day]]``.
- ``datetime.time``: ``["time", "<class>", [hour, minute, second, microsecond], fold, zone]``,
  the class ``stdlib``, ``pendulum`` or ``eos`` (``utils/datetimeutil.py:Time``).
- ``datetime.timedelta`` and pendulum's ``Duration``:
  ``["duration", "<class>", days, seconds, microseconds, years, months]`` with the class
  ``timedelta``, ``pendulum`` or ``pydantic``; ``days`` is that of the ``timedelta`` (it
  includes ``365 * years + 30 * months``). pendulum's ``Interval`` has no form: no field of
  EOS receives one.
- a zone (``zone`` above, also alone as ``["zone", zone]``): ``None``, ``["Timezone", key]``,
  ``["ZoneInfo", key]``, ``["FixedTimezone", offset, name]``, ``["timezone", offset in
  microseconds, name or None]`` (``None`` for the default name) and ``["TzInfo", seconds]``
  (``pydantic_core.TzInfo``, which pydantic-core puts into the date-times it parses).

Any other value raises ``TypeError``, as in ``pydanticcodec``.
"""

import datetime
import zoneinfo
from typing import Any

import pendulum
from pendulum.tz.timezone import FixedTimezone, Timezone
from pydantic import BaseModel, ValidationError
from pydantic_extra_types import pendulum_dt

from akkudoktoreos.utils import datetimeutil as dtu
from parity import pydanticcodec

_DATETIME_CLASSES: dict[str, type] = {
    "stdlib": datetime.datetime,
    "pendulum": pendulum.DateTime,
    "pydantic": pendulum_dt.DateTime,
}
_DATE_CLASSES: dict[str, type] = {
    "stdlib": datetime.date,
    "pendulum": pendulum.Date,
    "pydantic": pendulum_dt.Date,
}
_TIME_CLASSES: dict[str, type] = {
    "stdlib": datetime.time,
    "pendulum": pendulum.Time,
    "eos": dtu.Time,
}
_DURATION_CLASSES: dict[str, type] = {
    "timedelta": datetime.timedelta,
    "pendulum": pendulum.Duration,
    "pydantic": pendulum_dt.Duration,
}


def _class_name(value: Any, classes: dict[str, type]) -> str:
    for name, cls in classes.items():
        if type(value) is cls:
            return name
    raise TypeError(f"no golden form for a value of type {type(value).__qualname__}: {value!r}")


def _us(delta: datetime.timedelta) -> int:
    return (delta.days * 86400 + delta.seconds) * 1_000_000 + delta.microseconds


def encode_zone(tz: Any) -> Any:
    """Return the golden form of a ``tzinfo`` (``None`` for none)."""
    if tz is None:
        return None
    if type(tz) is Timezone:
        return ["Timezone", tz.key]
    if type(tz) is zoneinfo.ZoneInfo:
        return ["ZoneInfo", tz.key]
    if type(tz) is FixedTimezone:
        return ["FixedTimezone", tz.offset, tz.name]
    if type(tz) is datetime.timezone:
        name = tz.tzname(None)
        default = datetime.timezone(tz.utcoffset(None)).tzname(None)
        return ["timezone", _us(tz.utcoffset(None)), None if name == default else name]
    if type(tz).__name__ == "TzInfo" and type(tz).__module__ == "pydantic_core._pydantic_core":
        return ["TzInfo", int(tz.utcoffset(None).total_seconds())]
    raise TypeError(f"no golden form for the zone {tz!r}")


def decode_zone(desc: Any) -> Any:
    """Return the ``tzinfo`` of a golden form."""
    if desc is None:
        return None
    kind, *items = desc
    if kind == "Timezone":
        return pendulum.timezone(items[0])
    if kind == "ZoneInfo":
        return zoneinfo.ZoneInfo(items[0])
    if kind == "FixedTimezone":
        return FixedTimezone(items[0], items[1])
    if kind == "timezone":
        offset = datetime.timedelta(microseconds=items[0])
        return (
            datetime.timezone(offset) if items[1] is None else datetime.timezone(offset, items[1])
        )
    if kind == "TzInfo":
        from pydantic_core import TzInfo

        return TzInfo(items[0])
    raise ValueError(f"unknown zone {desc!r}")


def _date_object(value: Any) -> Any:
    """Return the golden form of a date object, or ``NotImplemented`` for other values."""
    if isinstance(value, datetime.datetime):
        return [
            "datetime",
            _class_name(value, _DATETIME_CLASSES),
            [
                value.year,
                value.month,
                value.day,
                value.hour,
                value.minute,
                value.second,
                value.microsecond,
            ],
            value.fold,
            encode_zone(value.tzinfo),
        ]
    if isinstance(value, datetime.date):
        return ["date", _class_name(value, _DATE_CLASSES), [value.year, value.month, value.day]]
    if isinstance(value, datetime.time):
        return [
            "time",
            _class_name(value, _TIME_CLASSES),
            [value.hour, value.minute, value.second, value.microsecond],
            value.fold,
            encode_zone(value.tzinfo),
        ]
    if isinstance(value, datetime.timedelta):
        years = getattr(value, "years", 0)
        months = getattr(value, "months", 0)
        return [
            "duration",
            _class_name(value, _DURATION_CLASSES),
            value.days,
            value.seconds,
            value.microseconds,
            years,
            months,
        ]
    if isinstance(value, datetime.tzinfo):
        return ["zone", encode_zone(value)]
    return NotImplemented


def encode(value: Any) -> Any:
    """Return ``value`` in the tagged form of ``pydanticcodec`` with the date objects above."""
    date = _date_object(value)
    if date is not NotImplemented:
        return date
    kind = type(value)
    if kind is list:
        return ["list", *(encode(item) for item in value)]
    if kind is tuple:
        return ["tuple", *(encode(item) for item in value)]
    if kind is dict:
        if all(type(key) is str and key not in pydanticcodec._RESERVED_KEYS for key in value):
            return {key: encode(item) for key, item in value.items()}
        return ["dict", *([encode(key), encode(item)] for key, item in value.items())]
    if isinstance(value, BaseModel):
        extra = value.__pydantic_extra__
        return [
            "model",
            kind.__name__,
            {key: encode(item) for key, item in value.__dict__.items()},
            sorted(value.model_fields_set),
            None if extra is None else encode(extra),
        ]
    return pydanticcodec.encode(value)


def decode(value: Any, models: dict[str, type[BaseModel]]) -> Any:
    """Return the Python value of an encoded input."""
    if isinstance(value, dict):
        return {key: decode(item, models) for key, item in value.items()}
    if not isinstance(value, list):
        return value
    tag, *items = value
    if tag == "datetime":
        fields, fold, zone = items[1:]
        cls = _DATETIME_CLASSES[items[0]]
        return cls(*fields, tzinfo=decode_zone(zone), fold=fold)
    if tag == "date":
        return _DATE_CLASSES[items[0]](*items[1])
    if tag == "time":
        fields, fold, zone = items[1:]
        if items[0] == "eos":
            return dtu.Time._create_from_pendulum_time(
                pendulum.Time(*fields).replace(tzinfo=decode_zone(zone))
            )
        return _TIME_CLASSES[items[0]](*fields, tzinfo=decode_zone(zone), fold=fold)
    if tag == "duration":
        days, seconds, microseconds, years, months = items[1:]
        if items[0] == "timedelta":
            return datetime.timedelta(days=days, seconds=seconds, microseconds=microseconds)
        return _DURATION_CLASSES[items[0]](
            days=days - 365 * years - 30 * months,
            seconds=seconds,
            microseconds=microseconds,
            years=years,
            months=months,
        )
    if tag == "zone":
        return decode_zone(items[0])
    if tag == "list":
        return [decode(item, models) for item in items]
    if tag == "tuple":
        return tuple(decode(item, models) for item in items)
    if tag == "dict":
        return {decode(key, models): decode(item, models) for key, item in items}
    return pydanticcodec.decode(value, {}, models)


def error_outcome(error: ValidationError) -> dict[str, Any]:
    """Return what a caller sees of a ``ValidationError``."""
    return {
        "title": error.title,
        "count": error.error_count(),
        "errors": encode(error.errors()),
        "str": str(error),
        "json": error.json(),
    }


def instance_outcome(instance: BaseModel) -> dict[str, Any]:
    """Return the ``repr``, fields set, value and dumps of a validated model.

    ``dump_python_json`` is ``model_dump(mode="json")``.
    """
    return {
        "repr": repr(instance),
        "fields_set": sorted(instance.model_fields_set),
        "value": encode(instance),
        "dump": encode(BaseModel.model_dump(instance)),
        "dump_python_json": encode(BaseModel.model_dump(instance, mode="json")),
        "dump_json": BaseModel.model_dump_json(instance),
    }
