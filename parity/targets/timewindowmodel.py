"""Golden cases of the time windows of ``akkudoktoreos.config.configabc`` as pydantic models.

``rust/crates/eos-timewindow-model`` declares ``TimeWindow``, ``ValueTimeWindow``,
``TimeWindowSequence`` (generic over the window type), ``TimeWindowSequence[ValueTimeWindow]``,
``ValueTimeWindowSequence`` and ``CycleTimeWindowSequence`` on ``eos-pydantic`` and
``eos-pydantic-time``; the logic of their methods is that of ``eos-timewindow``, whose own
cases (``parity/targets/timewindow.py``) call the methods on validated windows. These cases
record what the models add: validation from Python values and JSON with every error text,
the validators in pydantic's order, ``model_dump`` and ``model_dump_json`` in every mode
(pydantic's and the override of ``PydanticBaseModel``), assignment with
``validate_assignment``, ``model_construct``, copies and equality, and the methods on
instances that only ``model_construct`` or an assignment can make.

Each call runs in a modelled process (``parity/targets/datetimeutil.py``): the frozen clock
2024-06-15 10:20:30.123456 UTC, the zone data of the ``tzdata`` package and pendulum's local
zone of ``ctx``. ``calendar.day_name`` is that of the C locale, which the recorder pins
(``LC_ALL=C.UTF-8``), unless a call passes ``day_names`` (the names of another ``LC_TIME``,
set as glibc has them). Values cross in the form of ``parity/pydantictimecodec.py``.
"""

import datetime
import warnings
from collections.abc import Iterator
from contextlib import contextmanager
from typing import Any, Optional
from unittest import mock

import numpy as np
import pandas as pd
import pendulum
from loguru import logger
from pydantic import BaseModel, ValidationError
from pydantic_extra_types import pendulum_dt

from akkudoktoreos.config import configabc
from akkudoktoreos.optimization import reserve
from akkudoktoreos.utils import datetimeutil as dtu
from parity.case import Case
from parity.pydanticcodec import attempt
from parity.pydantictimecodec import decode, encode, error_outcome
from parity.targets import pydanticmodels
from parity.targets.datetimeutil import _bundled_zone_data, _context, _ctx, _frozen_clock
from parity.targets.pydantictime import BERLIN_CTX, UTC_CTX
from parity.targets.timewindow import GERMAN_PROCESS, _process_day_names

GENERIC = configabc.TimeWindowSequence[configabc.ValueTimeWindow]
# The parametrization tests/test_configabc.py uses.
WINDOWS_GENERIC = configabc.TimeWindowSequence[configabc.TimeWindow]

# The clock late in the evening, 2024-06-15 23:30 UTC: Sunday already in Berlin.
LATE_NOW = 1_718_494_200_000_000
LATE_BERLIN_CTX = _ctx("Europe/Berlin", tz="Europe/Berlin", now=LATE_NOW)
LATE_UTC_CTX = _ctx("UTC", now=LATE_NOW)

MODELS: dict[str, type[BaseModel]] = {
    cls.__name__: cls
    for cls in (
        configabc.TimeWindow,
        configabc.ValueTimeWindow,
        configabc.TimeWindowSequence,
        WINDOWS_GENERIC,
        GENERIC,
        configabc.ValueTimeWindowSequence,
        configabc.CycleTimeWindowSequence,
    )
}


@contextmanager
def _quiet() -> Iterator[None]:
    """Silence the warnings pydantic gives when it serializes a value of another type."""
    with warnings.catch_warnings():
        warnings.simplefilter("ignore")
        yield


def describe(model: str) -> dict[str, Any]:
    """``describe_class`` of ``parity/targets/pydanticmodels.py`` for the model ``model``.

    Defaults are encoded in the form of ``parity/pydantictimecodec.py`` (the default of
    ``duration`` is a ``Duration``).
    """
    with mock.patch.object(pydanticmodels, "encode", encode):
        return pydanticmodels.describe_class(MODELS[model])


def outcome(instance: BaseModel) -> dict[str, Any]:
    """What a caller sees of a model instance, each observation on its own.

    ``dump``, ``dump_json_mode`` and ``dump_json`` are pydantic's (``BaseModel.model_dump``,
    ``model_dump(mode="json")``, ``BaseModel.model_dump_json``), ``eos_dump_json`` the
    override of ``PydanticBaseModel`` (``json.dumps(model_dump(), default=str)``). Each is
    ``{"ok": ...}`` or ``{"raised": [class, message]}``. The private ``_uuid`` is random and
    left out.
    """
    with _quiet():
        return _observed(instance)


def _observed(instance: BaseModel) -> dict[str, Any]:
    return {
        "repr": attempt(lambda: repr(instance)),
        "fields_set": sorted(instance.model_fields_set),
        "value": encode(instance),
        "dump": attempt(lambda: encode(BaseModel.model_dump(instance))),
        "dump_json_mode": attempt(lambda: encode(BaseModel.model_dump(instance, mode="json"))),
        "dump_json": attempt(lambda: BaseModel.model_dump_json(instance)),
        "eos_dump_json": attempt(lambda: instance.model_dump_json()),
    }


def _validated(model: str, data: Any, kind: str) -> BaseModel:
    cls = MODELS[model]
    if kind == "python":
        return cls.model_validate(decode(data, MODELS))
    if kind == "strict":
        return cls.model_validate(decode(data, MODELS), strict=True)
    if kind == "json":
        return cls.model_validate_json(data)
    if kind == "json_strict":
        return cls.model_validate_json(data, strict=True)
    if kind == "init":
        return cls(**decode(data, MODELS))
    raise ValueError(f"unknown kind {kind!r}")


def validate(
    ctx: dict[str, Any],
    model: str,
    data: Any,
    kind: str,
    day_names: Optional[list[str]] = None,
) -> dict[str, Any]:
    """Validate ``data`` with the model named ``model`` in the process of ``ctx``.

    ``kind`` is ``python`` (``model_validate``), ``strict`` (``strict=True``), ``json``
    (``model_validate_json`` of the text ``data``), ``json_strict`` or ``init``
    (``Model(**data)``). Returns ``{"ok": outcome}``
    or ``{"error": ...}`` of the ``ValidationError``; any other exception is the outcome of
    the call.
    """
    with _context(ctx), _process_day_names(day_names):
        try:
            instance = _validated(model, data, kind)
        except ValidationError as error:
            return {"error": error_outcome(error)}
        return {"ok": outcome(instance)}


def construct(ctx: dict[str, Any], model: str, data: Any) -> dict[str, Any]:
    """``Model.model_construct(**data)``: no validator runs."""
    with _context(ctx):
        return outcome(MODELS[model].model_construct(**decode(data, MODELS)))


def validate_day_of_week_with_locale(
    ctx: dict[str, Any],
    model: str,
    data: Any,
    day_names: Optional[list[str]] = None,
    fields_set: Optional[list[str]] = None,
) -> dict[str, Any]:
    """The model validator called on ``model_construct(**data)``; the instance after it.

    ``fields_set`` is ``_fields_set`` of ``model_construct`` (``None``: the keys of
    ``data``).
    """
    with _context(ctx), _process_day_names(day_names):
        given = None if fields_set is None else set(fields_set)
        instance = MODELS[model].model_construct(given, **decode(data, MODELS))
        returned = instance.validate_day_of_week_with_locale()  # type: ignore[attr-defined]
        return {"same": returned is instance, "instance": outcome(instance)}


def assign(
    ctx: dict[str, Any],
    model: str,
    data: Any,
    name: str,
    value: Any,
    day_names: Optional[list[str]] = None,
) -> dict[str, Any]:
    """Validate ``data``, then ``setattr(instance, name, value)`` with validation.

    Returns the instance after the assignment and the ``ValidationError`` it raised
    (``None`` without one); any other exception is the outcome of the call.
    """
    with _context(ctx), _process_day_names(day_names):
        instance = MODELS[model].model_validate(decode(data, MODELS))
        error = None
        try:
            setattr(instance, name, decode(value, MODELS))
        except ValidationError as raised:
            error = error_outcome(raised)
        return {"error": error, "instance": outcome(instance)}


def equal(ctx: dict[str, Any], model: str, data: Any, update: Any) -> dict[str, Any]:
    """Copies and equality of a validated instance.

    ``copy`` and ``deep`` are ``model_copy()`` and ``model_copy(deep=True)``, ``other`` a
    second validation of ``data`` (another random ``_uuid``), ``updated``
    ``model_copy(update=update)``, which validates nothing.
    """
    with _context(ctx):
        cls = MODELS[model]
        first = cls.model_validate(decode(data, MODELS))
        updated = first.model_copy(update=decode(update, MODELS))
        return {
            "copy": first.model_copy() == first,
            "deep": first.model_copy(deep=True) == first,
            "other": cls.model_validate(decode(data, MODELS)) == first,
            "updated": outcome(updated),
            "updated_equal": updated == first,
        }


def _result(value: Any) -> Any:
    """Return a method's result in the golden form.

    pendulum's ``Interval`` is ``["interval", start, end, days, seconds, microseconds]``
    (the fields of the ``timedelta``), a tuple a list, any other value in the form of
    ``parity/pydantictimecodec.py``.
    """
    if isinstance(value, pendulum.Interval):
        delta = datetime.timedelta
        return [
            "interval",
            encode(value.start),
            encode(value.end),
            delta.days.__get__(value),
            delta.seconds.__get__(value),
            delta.microseconds.__get__(value),
        ]
    if isinstance(value, tuple):
        return [_result(item) for item in value]
    return encode(value)


def method(
    ctx: dict[str, Any], model: str, data: Any, construct: bool, name: str, args: list[Any]
) -> Any:
    """Call ``getattr(instance, name)(*args)`` and return the result of :func:`_result`.

    The instance is ``model_validate(data)`` or, with ``construct``,
    ``model_construct(**data)``.
    """
    with _context(ctx):
        cls = MODELS[model]
        given = decode(data, MODELS)
        instance = cls.model_construct(**given) if construct else cls.model_validate(given)
        return _result(getattr(instance, name)(*[decode(arg, MODELS) for arg in args]))


class _CapturedPandas:
    """``pd`` of ``configabc`` for ``to_series``: hands back what the Series is built from."""

    @staticmethod
    def DatetimeIndex(data: Any) -> list[Any]:  # noqa: N802 - the name of pandas
        return list(data)

    @staticmethod
    def Series(values: Any, index: Any, dtype: Any) -> tuple[list[Any], Any]:  # noqa: N802
        return list(values), index


def _to_series(instance: Any, args: list[Any]) -> tuple[dict[str, Any], dict[str, Any]]:
    """``to_series`` up to the ``pd.Series``, as ``timewindow.to_series`` records it.

    Returns the ``timestamps`` and ``values`` the method hands to pandas, and the Series
    pandas builds from them.
    """
    with mock.patch.object(configabc, "pd", _CapturedPandas):
        values, timestamps = instance.to_series(*args)
    try:
        series = pd.Series(values, index=pd.DatetimeIndex(timestamps), dtype=np.float64)
        built: dict[str, Any] = {
            "ok": {
                "index": [str(stamp) for stamp in series.index],
                "dtype": str(series.index.dtype),
                "values": series.to_numpy(),
            }
        }
    except Exception as error:  # noqa: BLE001 - every exception is an observation
        built = {"raised": [type(error).__name__, str(error)]}
    given = {
        "timestamps": [encode(stamp) for stamp in timestamps],
        "values": np.array(values, dtype=np.float64),
    }
    return given, built


def _day_of(item: Any) -> Any:
    """``day_of_week`` of a window after a call (``None`` for an item that is no model)."""
    if isinstance(item, BaseModel):
        return encode(item.__dict__.get("day_of_week"))
    return None


def sequence_method(
    ctx: dict[str, Any], model: str, data: Any, construct: bool, name: str, args: list[Any]
) -> Any:
    """Call a method of a sequence and return its result and the windows after it.

    The sequence is ``model_validate(data)`` or, with ``construct``,
    ``model_construct(**data)``. A window in the result or in the sequence after the call
    is ``{"window": i}``, the place of the object in ``windows`` before the call
    (``add_window`` adds the place ``len(windows)``); a tuple is ``{"tuple": [...]}``, a
    list ``{"list": [...]}``, an array stays an array and any other value is
    :func:`_result`. ``result`` is ``{"ok": ...}`` or ``{"raised": [class, message]}``, and
    ``windows`` and ``days`` (the ``day_of_week`` of each window, which the validation of
    ``cycle_to_array`` normalizes in place) are the state after the call, also after an
    error. ``to_series`` gives the parts of :func:`_to_series`, the Series as the
    entry ``series``.
    """
    with _context(ctx):
        cls = MODELS[model]
        given = decode(data, MODELS)
        instance: Any = cls.model_construct(**given) if construct else cls.model_validate(given)
        objects = list(instance.windows)
        call_args = [decode(arg, MODELS) for arg in args]
        if name == "add_window":
            objects.append(call_args[0])

        def node(value: Any) -> Any:
            for i, item in enumerate(objects):
                if value is item:
                    return {"window": i}
            if isinstance(value, tuple):
                return {"tuple": [node(item) for item in value]}
            if isinstance(value, list):
                return {"list": [node(item) for item in value]}
            if isinstance(value, np.ndarray):
                return value
            return _result(value)

        series = None

        def call() -> Any:
            nonlocal series
            if name == "to_series":
                given, series = _to_series(instance, call_args)
                return given
            returned = getattr(instance, name)(*call_args)
            if name == "__iter__":
                returned = list(returned)
            return node(returned)

        outcome = {
            "result": attempt(call),
            "windows": [node(item) for item in instance.windows],
            "days": [_day_of(item) for item in instance.windows],
        }
        if series is not None:
            outcome["series"] = series
        return outcome


# ---------------------------------------------------------------- inputs


def _objects() -> dict[str, Any]:
    berlin = pendulum.timezone("Europe/Berlin")
    return {
        "eos aware": dtu.Time(8, 30, tzinfo=berlin),
        "stdlib fold": datetime.time(8, 30, fold=1, tzinfo=datetime.timezone.utc),
        "stdlib naive fold": datetime.time(8, 30, 15, 7, fold=1),
        "pendulum time": pendulum.Time(8, 30, tzinfo=berlin),
        "timedelta": datetime.timedelta(hours=2, microseconds=5),
        "pendulum months": pendulum.Duration(months=2, days=3, hours=4),
        "pydantic duration": pendulum_dt.Duration(hours=-3),
        "stdlib date": datetime.date(2024, 3, 1),
        "pendulum date": pendulum.Date(2024, 3, 1),
        "datetime": pendulum.datetime(2024, 3, 1, 7, 45, tz="Europe/Berlin"),
    }


def _window_inputs() -> list[tuple[str, dict[str, Any]]]:
    obj = _objects()
    s = {"start_time": "08:00"}
    return [
        ("minimal", {**s}),
        ("full", {"start_time": "22:00", "duration": "3 hours", "end_time": "01:00",
                  "day_of_week": 4, "date": "2024-03-01", "month": 3, "locale": "de"}),
        ("start aware text", {"start_time": "08:00:00+02:00"}),
        ("start seconds", {"start_time": "08:15:30.123456"}),
        ("start eos aware", {"start_time": obj["eos aware"]}),
        ("start stdlib fold", {"start_time": obj["stdlib fold"]}),
        ("start stdlib naive fold", {"start_time": obj["stdlib naive fold"]}),
        ("start pendulum time", {"start_time": obj["pendulum time"]}),
        ("start datetime", {"start_time": obj["datetime"]}),
        ("start bad", {"start_time": "25:00"}),
        ("start none", {"start_time": None}),
        ("start int", {"start_time": 8}),
        ("start missing", {"duration": "1 hour"}),
        ("duration text", {**s, "duration": "2 hours 30 minutes"}),
        ("duration iso", {**s, "duration": "PT1H30M"}),
        ("duration iso years", {**s, "duration": "P1Y2M3D"}),
        ("duration int", {**s, "duration": 3600}),
        ("duration float", {**s, "duration": 1.5}),
        ("duration bool", {**s, "duration": True}),
        ("duration zero", {**s, "duration": 0}),
        ("duration negative", {**s, "duration": -60}),
        ("duration two days", {**s, "duration": "2 days"}),
        ("duration timedelta", {**s, "duration": obj["timedelta"]}),
        ("duration pendulum months", {**s, "duration": obj["pendulum months"]}),
        ("duration pydantic", {**s, "duration": obj["pydantic duration"]}),
        ("duration list", {**s, "duration": [1, 2, 3, 4]}),
        ("duration short list", {**s, "duration": [1, 2]}),
        ("duration list bytes days", {**s, "duration": [b"x", 1, 2, 3]}),
        ("duration list set days", {**s, "duration": [{1}, 1, 2, 3]}),
        ("duration list bytes hours", {**s, "duration": [1, b"x", 2, 3]}),
        ("duration list bytes minutes", {**s, "duration": [1, 2, b"x", 3]}),
        ("duration list set seconds", {**s, "duration": [1, b"x", 2, {1}]}),
        ("duration list text before bytes", {**s, "duration": [1, "x", 2, b"x"]}),
        ("duration list text days", {**s, "duration": ["x", b"x", 2, 3]}),
        ("duration list none hours", {**s, "duration": [1, None, b"x", 3]}),
        ("duration tuple bytes", {**s, "duration": (b"x",)}),
        ("duration set", {**s, "duration": {1}}),
        ("duration bad", {**s, "duration": "soon"}),
        ("duration none", {**s, "duration": None}),
        ("duration dict", {**s, "duration": {"hours": 1}}),
        ("duration bytes", {**s, "duration": b"1 hour"}),
        ("duration infinite", {**s, "duration": float("inf")}),
        ("duration nan", {**s, "duration": float("nan")}),
        ("end text", {**s, "end_time": "12:00"}),
        ("end aware", {**s, "end_time": "12:00+01:00"}),
        ("end none", {**s, "end_time": None}),
        ("end bad", {**s, "end_time": "noon"}),
        ("day int", {**s, "day_of_week": 6}),
        ("day 7", {**s, "day_of_week": 7}),
        ("day -1", {**s, "day_of_week": -1}),
        ("day true", {**s, "day_of_week": True}),
        ("day big", {**s, "day_of_week": 2**70}),
        ("day float", {**s, "day_of_week": 1.0}),
        ("day fraction", {**s, "day_of_week": 1.5}),
        ("day name", {**s, "day_of_week": "Monday"}),
        ("day upper", {**s, "day_of_week": "SUNDAY"}),
        ("day digits", {**s, "day_of_week": "3"}),
        ("day bytes", {**s, "day_of_week": b"tuesday"}),
        ("day german no locale", {**s, "day_of_week": "montag"}),
        ("day german", {**s, "day_of_week": "Mittwoch", "locale": "de"}),
        ("day french region", {**s, "day_of_week": "dimanche", "locale": "fr_CA"}),
        ("day unknown locale", {**s, "day_of_week": "x", "locale": "xx"}),
        ("day bad locale", {**s, "day_of_week": "x", "locale": "1x"}),
        ("day empty locale", {**s, "day_of_week": "lundi", "locale": ""}),
        ("day int unknown locale", {**s, "day_of_week": 2, "locale": "xx"}),
        ("date text", {**s, "date": "2024-03-01"}),
        ("date stdlib", {**s, "date": obj["stdlib date"]}),
        ("date pendulum", {**s, "date": obj["pendulum date"]}),
        ("date bad", {**s, "date": "2024-02-30"}),
        ("month 0", {**s, "month": 0}),
        ("month 13", {**s, "month": 13}),
        ("month text", {**s, "month": "5"}),
        ("month float", {**s, "month": 5.0}),
        ("month fraction", {**s, "month": 5.5}),
        ("locale int", {**s, "locale": 5}),
        ("errors everywhere", {"start_time": "bad", "duration": "soon", "end_time": "x",
                               "day_of_week": 1.5, "date": "x", "month": 0, "locale": 1}),
        ("error before raise", {"start_time": "bad", "duration": float("inf")}),
        ("field error skips the day", {**s, "month": 0, "day_of_week": 9}),
        ("extra", {**s, "colour": "red"}),
    ]  # fmt: skip


def _value_inputs() -> list[tuple[str, dict[str, Any]]]:
    s = {"start_time": "08:00", "duration": "1 hour"}
    return [
        ("value none", {**s}),
        ("value", {**s, "value": 0.288}),
        ("value int", {**s, "value": 2}),
        ("value text", {**s, "value": "1.5"}),
        ("value true", {**s, "value": True}),
        ("value negative", {**s, "value": -1.0}),
        ("value negative zero", {**s, "value": -0.0}),
        ("value nan", {**s, "value": float("nan")}),
        ("value inf", {**s, "value": float("inf")}),
        ("value and month", {**s, "value": -2, "month": 13}),
        ("value and day", {**s, "value": 1.0, "day_of_week": "x"}),
    ]  # fmt: skip


def _sequence_inputs() -> list[tuple[str, dict[str, Any]]]:
    window = configabc.TimeWindow.model_validate({"start_time": "08:00", "duration": "1 hour"})
    valued = configabc.ValueTimeWindow.model_validate({"start_time": "09:00", "value": 1.0})
    return [
        ("empty", {}),
        ("windows", {"windows": [{"start_time": "08:00"},
                                 {"start_time": "22:00", "duration": "2 hours", "value": 1}]}),
        ("bad window", {"windows": [{"start_time": "x", "duration": "soon"}]}),
        ("not a list", {"windows": "x"}),
        ("none", {"windows": None}),
        ("tuple", {"windows": ({"start_time": "08:00"},)}),
        ("window instance", {"windows": [window]}),
        ("value window instance", {"windows": [valued]}),
        ("negative value", {"windows": [{"start_time": "08:00", "value": -1}]}),
        ("day name", {"windows": [{"start_time": "08:00", "day_of_week": "Friday"}]}),
        ("extra", {"windows": [], "colour": "red"}),
    ]  # fmt: skip


def config_dump(ctx: dict[str, Any], model: str, text: str) -> dict[str, Any]:
    """The dumps ``config/config.py`` writes of an instance validated from the JSON ``text``.

    ``changed`` and ``backup`` are ``model_dump`` with the keywords of
    ``config/config.py:180`` and ``:1392``, ``saved`` is ``model_dump_json`` with those of
    ``:1586`` (the overrides of ``PydanticBaseModel``).
    """
    with _context(ctx), _quiet():
        instance: Any = MODELS[model].model_validate_json(text)
        return {
            "changed": attempt(lambda: encode(instance.model_dump(
                exclude_defaults=True, exclude_computed_fields=True))),
            "backup": attempt(lambda: encode(instance.model_dump(
                exclude_none=True, exclude_defaults=True, exclude_computed_fields=True))),
            "saved": attempt(lambda: instance.model_dump_json(
                exclude_computed_fields=True, exclude_defaults=True, exclude_none=True,
                by_alias=True)),
        }  # fmt: skip


def _config_dump_case() -> Case:
    case = Case(
        "timewindow_model/time_window/config_dump",
        config_dump,
        "The dumps of config/config.py (exclude_defaults, exclude_none, by_alias, without"
        " computed fields) of every JSON input of the validate case that validates.",
    )
    inputs = [("TimeWindow", label, data) for label, data in _window_inputs()]
    inputs += [("ValueTimeWindow", label, data) for label, data in _value_inputs()]
    for model in MODELS:
        if "Sequence" in model:
            inputs += [(model, label, data) for label, data in _sequence_inputs()]
    for model, label, data in inputs:
        text = _json_text(data)
        if text is not None and _validates(model, text):
            case.call(f"{model} {label}", UTC_CTX, model, text)
    return case


def _validates(model: str, text: str) -> bool:
    """Whether ``model_validate_json(text)`` returns an instance (in the UTC process)."""
    try:
        with _context(UTC_CTX), _quiet():
            MODELS[model].model_validate_json(text)
    except Exception:  # noqa: BLE001 - only inputs that validate are dumped
        return False
    return True


def _json_text(data: dict[str, Any]) -> Optional[str]:
    import json

    try:
        return json.dumps(data)
    except (TypeError, ValueError):
        return None


def _nested(depth: int) -> Any:
    """``None`` inside ``depth`` lists of one item."""
    value: Any = None
    for _ in range(depth):
        value = [value]
    return value


def transform_to_duration(
    ctx: dict[str, Any], value: Any, depth: int = 0, place: Optional[int] = None
) -> Any:
    """Call ``TimeWindow.transform_to_duration`` on ``value``.

    With ``depth``, :func:`_nested` of that depth is the value (``place`` ``None``) or
    replaces the item ``place`` of the list ``value``: deep values are built in the call,
    so the golden file stays flat.
    """
    with _context(ctx):
        given = decode(value, MODELS)
        if depth:
            nested = _nested(depth)
            if place is None:
                given = nested
            else:
                given = list(given)
                given[place] = nested
        return encode(configabc.TimeWindow.transform_to_duration(given))


def require_naive_time(ctx: dict[str, Any], value: Any) -> Any:
    """Call the after-validator ``TimeWindow.require_naive_time`` on ``value`` directly."""
    with _context(ctx):
        return encode(configabc.TimeWindow.require_naive_time(decode(value, MODELS)))


def _naive_time_case() -> Case:
    case = Case(
        "timewindow_model/time_window/require_naive_time",
        require_naive_time,
        "The after-validator of start_time and end_time called directly on any value: None"
        " and a naive time as they are, the zone of an aware time or date-time dropped (its"
        " fold and class kept), the AttributeError of tzinfo for any other value.",
    )
    berlin = pendulum.timezone("Europe/Berlin")
    utc = datetime.timezone.utc
    for label, value in [
        ("none", None),
        ("str", "08:00"),
        ("int", 5),
        ("naive eos time", dtu.Time(8, 30)),
        ("aware eos time", dtu.Time(8, 30, tzinfo=berlin)),
        ("aware stdlib time with fold", datetime.time(8, 30, 1, 2, tzinfo=utc, fold=1)),
        ("aware pendulum date-time with fold",
         pendulum.datetime(2024, 10, 27, 2, 30, tz="Europe/Berlin", fold=1)),
        ("aware stdlib date-time", datetime.datetime(2024, 3, 1, 7, 45, tzinfo=utc)),
        ("naive date-time", pendulum.naive(2024, 3, 1, 7, 45)),
        ("date", pendulum.Date(2024, 3, 1)),
        ("stdlib date", datetime.date(2024, 3, 1)),
        ("duration", pendulum_dt.Duration(hours=1)),
        ("window", configabc.TimeWindow.model_validate({"start_time": "08:00"})),
    ]:  # fmt: skip
        case.call(label, UTC_CTX, encode(value))
    return case


def _transform_case() -> Case:
    case = Case(
        "timewindow_model/time_window/transform_to_duration",
        transform_to_duration,
        "The before-validator of duration called directly: lists of four whose components"
        " fail in Python's order (the + of days, then seconds, minutes, hours and days in"
        " timedelta, then the range), and values nested 1,000 lists deep, which the"
        " validator must not walk.",
    )
    inf, nan = float("inf"), float("nan")
    calls: list[tuple[str, Any, int, Optional[int]]] = [
        ("nested 1000", None, 1000, None),
        ("nested 1000 as hours", [1, 0, 0, 0], 1000, 1),
        ("nested 1000 as days", [1, 0, 0, 0], 1000, 0),
        ("nested 1000 as seconds after a bytes hours", [1, b"x", 0, 0], 1000, 3),
        ("a dict of a list", {"a": [1, [2]]}, 0, None),
    ]
    components: list[tuple[str, Any]] = [
        ("bytes hours, inf seconds", [1, b"x", 0, inf]),
        ("bytes hours, nan seconds", [1, b"x", 0, nan]),
        ("inf days, bytes hours", [inf, b"x", 0, 0]),
        ("1e20 days", [1e20, 0, 0, 0]),
        ("1e20 days, bytes hours", [1e20, b"x", 0, 0]),
        ("1e20 seconds", [0, 0, 0, 1e20]),
        ("list hours, 1e20 seconds", [0, [1], 0, 1e20]),
        ("list minutes, inf seconds", [0, 0, [1], inf]),
        ("str hours, inf seconds", [0, "x", 0, inf]),
        ("str seconds", [0, 0, 0, "x"]),
        ("str days, inf seconds", ["x", 0, 0, inf]),
        ("inf days, str hours", [inf, "x", 0, 0]),
        ("nan minutes, inf seconds", [0, 0, nan, inf]),
        ("big minutes, bytes seconds", [0, 0, 10**30, b"x"]),
        ("big days", [10**30, 0, 0, 0]),
        ("list days", [[1], 0, 0, 0]),
        ("tuple days", [(1,), 0, 0, 0]),
        ("dict days", [{1: 2}, 0, 0, 0]),
        ("set days", [{1}, 0, 0, 0]),
        ("None days", [None, 0, 0, 0]),
        ("timedelta days", [datetime.timedelta(1), 0, 0, 0]),
        ("duration days", [pendulum.duration(1), 0, 0, 0]),
        ("bool days", [True, 0, 0, 0]),
        ("floats", [0.5, 1.5, 2.5, 3.5]),
        ("tuple of four", (1, 2, 3, 4)),
    ]
    calls += [(label, value, 0, None) for label, value in components]
    for label, value, depth, place in calls:
        case.call(label, UTC_CTX, encode(value), depth, place)
    return case


def _validate_case() -> Case:
    case = Case(
        "timewindow_model/time_window/validate",
        validate,
        "TimeWindow and ValueTimeWindow from Python values (in the UTC and the Berlin process),"
        " strictly, from JSON (lax, strict) and as Model(**data); every field"
        " and validator with its errors, and the dumps of each instance.",
    )
    inputs = [("TimeWindow", label, data) for label, data in _window_inputs()]
    inputs += [("ValueTimeWindow", label, data) for label, data in _value_inputs()]
    for model in MODELS:
        if "Sequence" in model:
            inputs += [(model, label, data) for label, data in _sequence_inputs()]
    for model, label, data in inputs:
        for ctx in (UTC_CTX, BERLIN_CTX):
            zone = "UTC" if ctx is UTC_CTX else "Berlin"
            case.call(f"{model} {zone} python {label}", ctx, model, encode(data), "python")
        case.call(f"{model} UTC strict {label}", UTC_CTX, model, encode(data), "strict")
        text = _json_text(data)
        if text is not None:
            for kind in ("json", "json_strict"):
                case.call(f"{model} UTC {kind} {label}", UTC_CTX, model, text, kind)
    s = {"start_time": "08:00"}
    for label, data in (
        ("german process", {**s, "day_of_week": "Dienstag"}),
        ("german process english name", {**s, "day_of_week": "tuesday"}),
        ("german process locale", {**s, "day_of_week": "mardi", "locale": "fr"}),
    ):
        case.call(f"TimeWindow UTC python {label}", UTC_CTX, "TimeWindow", encode(data),
                  "python", GERMAN_PROCESS)  # fmt: skip
    duplicate = ["Monday", "Tuesday", "Monday", "Thursday", "Friday", "Saturday", "Sunday"]
    case.call("TimeWindow UTC python duplicate process name", UTC_CTX, "TimeWindow",
              encode({**s, "day_of_week": "monday"}), "python", duplicate)  # fmt: skip
    case.call("TimeWindow UTC init minimal", UTC_CTX, "TimeWindow", encode(s), "init")
    case.call("TimeWindow UTC python not a dict", UTC_CTX, "TimeWindow", encode([1]), "python")
    case.call("TimeWindow UTC json not an object", UTC_CTX, "TimeWindow", "[1]", "json")
    case.call("TimeWindow UTC json broken", UTC_CTX, "TimeWindow", '{"start_time": ', "json")
    return case


def _construct_case() -> Case:
    obj = _objects()
    case = Case(
        "timewindow_model/time_window/construct",
        construct,
        "model_construct of TimeWindow and ValueTimeWindow with values no validator saw: repr,"
        " fields set and every dump (the serializers of Time and of the duration on them).",
    )
    for model, label, data in (
        ("TimeWindow", "nothing", {}),
        ("TimeWindow", "start only", {"start_time": dtu.Time(8)}),
        ("TimeWindow", "zoned start", {"start_time": obj["eos aware"]}),
        ("TimeWindow", "text start", {"start_time": "08:00"}),
        ("TimeWindow", "text duration", {"start_time": dtu.Time(8), "duration": "x"}),
        ("TimeWindow", "negative duration",
         {"start_time": dtu.Time(8), "duration": pendulum_dt.Duration(hours=-2)}),
        ("TimeWindow", "timedelta duration",
         {"start_time": dtu.Time(8), "duration": datetime.timedelta(hours=1)}),
        ("TimeWindow", "pendulum duration",
         {"start_time": dtu.Time(8), "duration": pendulum.Duration(hours=1, minutes=2)}),
        ("TimeWindow", "zero timedelta",
         {"start_time": dtu.Time(8), "duration": datetime.timedelta()}),
        ("TimeWindow", "int duration", {"start_time": dtu.Time(8), "duration": 5}),
        ("TimeWindow", "day name", {"start_time": dtu.Time(8), "day_of_week": "lundi"}),
        ("TimeWindow", "day float", {"start_time": dtu.Time(8), "day_of_week": 1.5}),
        ("TimeWindow", "month 13", {"start_time": dtu.Time(8), "month": 13}),
        ("TimeWindow", "stdlib date", {"start_time": dtu.Time(8), "date": obj["stdlib date"]}),
        ("TimeWindow", "stdlib time", {"start_time": obj["stdlib fold"]}),
        ("TimeWindow", "extra", {"start_time": dtu.Time(8), "colour": "red"}),
        ("ValueTimeWindow", "negative value", {"start_time": dtu.Time(8), "value": -1.0}),
        ("ValueTimeWindow", "text value", {"start_time": dtu.Time(8), "value": "x"}),
    ):  # fmt: skip
        case.call(f"{model} {label}", UTC_CTX, model, encode(data))
    return case


def _int_windows() -> Any:
    """A ``TimeWindowSequence`` of ``model_construct`` whose ``windows`` is an int."""
    fields: dict[str, Any] = {"windows": 5}
    return configabc.TimeWindowSequence.model_construct(**fields)


def _day_validator_case() -> Case:
    case = Case(
        "timewindow_model/time_window/validate_day_of_week_with_locale",
        validate_day_of_week_with_locale,
        "The model validator called on instances of model_construct: every type of day_of_week"
        " and of locale, the assignment it makes (validated) and the instance after it.",
    )
    t = dtu.Time(8)
    for label, data, names in (
        ("none", {"start_time": t}, None),
        ("int", {"start_time": t, "day_of_week": 3}, None),
        ("int out of range", {"start_time": t, "day_of_week": 7}, None),
        ("true", {"start_time": t, "day_of_week": True}, None),
        ("big int", {"start_time": t, "day_of_week": 2**70}, None),
        ("name", {"start_time": t, "day_of_week": "tuesday"}, None),
        ("name without start", {"day_of_week": "tuesday"}, None),
        ("german name", {"start_time": t, "day_of_week": "Freitag", "locale": "de"}, None),
        ("german process", {"start_time": t, "day_of_week": "Freitag"}, GERMAN_PROCESS),
        ("unknown name", {"start_time": t, "day_of_week": "x"}, None),
        ("unknown locale", {"start_time": t, "day_of_week": "x", "locale": "xx"}, None),
        ("locale int", {"start_time": t, "day_of_week": "x", "locale": 5}, None),
        ("locale zero", {"start_time": t, "day_of_week": "x", "locale": 0}, None),
        ("locale empty", {"start_time": t, "day_of_week": "x", "locale": ""}, None),
        ("locale zero duration", {"start_time": t, "day_of_week": "x",
                                  "locale": pendulum_dt.Duration()}, None),
        ("locale zero timedelta", {"start_time": t, "day_of_week": "x",
                                   "locale": datetime.timedelta(0)}, None),
        ("locale timedelta", {"start_time": t, "day_of_week": "x",
                              "locale": datetime.timedelta(seconds=1)}, None),
        ("locale empty sequence", {"start_time": t, "day_of_week": "x",
                                   "locale": configabc.TimeWindowSequence()}, None),
        ("locale sequence", {"start_time": t, "day_of_week": "x",
                             "locale": configabc.TimeWindowSequence(
                                 windows=[configabc.TimeWindow.model_validate(
                                     {"start_time": "08:00"})])}, None),
        ("locale sequence of an int", {"start_time": t, "day_of_week": "x",
                                       "locale": _int_windows()}, None),
        ("float", {"start_time": t, "day_of_week": 1.5}, None),
        ("bytes", {"start_time": t, "day_of_week": b"monday"}, None),
        ("list", {"start_time": t, "day_of_week": [1]}, None),
    ):  # fmt: skip
        case.call(label, UTC_CTX, "TimeWindow", encode(data), names)
    case.call("name, day not in the fields set", UTC_CTX, "TimeWindow",
              encode({"start_time": t, "day_of_week": "tuesday"}), None, ["start_time"])  # fmt: skip
    return case


def _assign_case() -> Case:
    obj = _objects()
    case = Case(
        "timewindow_model/time_window/assign",
        assign,
        "setattr on a validated TimeWindow and ValueTimeWindow (validate_assignment of"
        " PydanticBaseModel): each field validator, the model validator, a failed assignment"
        " that keeps its value, and the instance after it.",
    )
    s = {"start_time": "08:00", "duration": "2 hours"}
    for model, label, name, value, names in (
        ("TimeWindow", "day name", "day_of_week", "friday", None),
        ("TimeWindow", "day bad name", "day_of_week", "xx", None),
        ("TimeWindow", "day 9", "day_of_week", 9, None),
        ("TimeWindow", "day german process", "day_of_week", "Freitag", GERMAN_PROCESS),
        ("TimeWindow", "duration text", "duration", "3 hours", None),
        ("TimeWindow", "duration none", "duration", None, None),
        ("TimeWindow", "duration infinite", "duration", float("inf"), None),
        ("TimeWindow", "start aware", "start_time", "09:00+01:00", None),
        ("TimeWindow", "start object", "start_time", obj["stdlib fold"], None),
        ("TimeWindow", "start bad", "start_time", "x", None),
        ("TimeWindow", "end", "end_time", "10:00", None),
        ("TimeWindow", "month 13", "month", 13, None),
        ("TimeWindow", "month 2", "month", 2, None),
        ("TimeWindow", "locale", "locale", "de", None),
        ("TimeWindow", "extra", "colour", "red", None),
        ("ValueTimeWindow", "value", "value", 3, None),
        ("ValueTimeWindow", "value negative", "value", -3, None),
    ):  # fmt: skip
        case.call(f"{model} {label}", UTC_CTX, model, encode(s), name, encode(value), names)
    return case


def _equal_case() -> Case:
    case = Case(
        "timewindow_model/time_window/equal",
        equal,
        "model_copy (shallow, deep, with update) and == of validated windows: PydanticBaseModel"
        " gives each validated instance its own _uuid, so two validations are never equal.",
    )
    for model, label, data, update in (
        ("TimeWindow", "same", {"start_time": "08:00"}, {}),
        ("TimeWindow", "update day", {"start_time": "08:00"}, {"day_of_week": "monday"}),
        ("TimeWindow", "update duration", {"start_time": "08:00", "duration": "1 hour"},
         {"duration": pendulum_dt.Duration(hours=2)}),
        ("ValueTimeWindow", "update value", {"start_time": "08:00", "value": 1.0},
         {"value": 1.0}),
        ("TimeWindowSequence", "sequence", {"windows": [{"start_time": "08:00"}]}, {}),
        (GENERIC.__name__, "generic", {"windows": [{"start_time": "08:00"}]},
         {"windows": []}),
        (WINDOWS_GENERIC.__name__, "windows generic", {"windows": [{"start_time": "08:00"}]},
         {}),
        ("CycleTimeWindowSequence", "cycles", {"windows": [{"start_time": "08:00",
                                                            "value": 1}]}, {}),
    ):  # fmt: skip
        case.call(f"{model} {label}", UTC_CTX, model, encode(data), encode(update))
    return case


def _describe_case() -> Case:
    case = Case(
        "timewindow_model/describe",
        describe,
        "What model_fields, model_config and the decorators state of each class: types,"
        " defaults, constraints, json_schema_extra, the validators and the serializer.",
    )
    for model in MODELS:
        case.call(model, model)
    return case


def _method_windows() -> list[tuple[str, bool, dict[str, Any]]]:
    """Windows of the method cases: validated (``False``) and constructed (``True``)."""
    berlin = pendulum.timezone("Europe/Berlin")
    hours = pendulum_dt.Duration
    t = dtu.Time(8)
    h1 = {"start_time": t, "duration": hours(hours=1)}
    validated: list[tuple[str, dict[str, Any]]] = [
        ("day", {"start_time": "08:00", "duration": "2 hours"}),
        ("overnight", {"start_time": "22:00", "duration": "4 hours"}),
        ("end time", {"start_time": "22:00", "end_time": "01:00"}),
        ("end before duration end", {"start_time": "08:00", "duration": "3 hours",
                                     "end_time": "09:00"}),
        ("two days", {"start_time": "08:00", "duration": "2 days 3 hours"}),
        ("zero", {"start_time": "08:00"}),
        ("monday", {"start_time": "08:00", "duration": "2 hours", "day_of_week": "monday"}),
        ("sunday", {"start_time": "23:00", "duration": "2 hours", "day_of_week": 6}),
        ("date", {"start_time": "01:00", "duration": "3 hours", "date": "2024-03-31"}),
        ("month", {"start_time": "01:30", "duration": "2 hours", "month": 10}),
        ("gap", {"start_time": "02:30", "duration": "1 hour"}),
        ("aware start", {"start_time": "08:00+05:00", "duration": "1 hour"}),
        ("german saturday", {"start_time": "10:00", "duration": "1 hour",
                             "day_of_week": "Samstag", "locale": "de"}),
    ]  # fmt: skip
    constructed: list[tuple[str, dict[str, Any]]] = [
        ("text start", {"start_time": "08:00", "duration": hours(hours=2)}),
        ("no start", {"duration": hours(hours=2)}),
        ("none start", {"start_time": None, "duration": hours(hours=2)}),
        ("text duration", {"start_time": t, "duration": "x"}),
        ("none duration", {"start_time": t, "duration": None}),
        ("int duration", {"start_time": t, "duration": 5}),
        ("negative", {"start_time": t, "duration": hours(hours=-2)}),
        ("zoned start", {"start_time": dtu.Time(8, 30, tzinfo=berlin),
                         "duration": hours(hours=1)}),
        ("zoned end", {"start_time": dtu.Time(22), "end_time": dtu.Time(1, tzinfo=berlin)}),
        ("text end", {**h1, "end_time": "x"}),
        ("text end and duration", {"start_time": t, "duration": "x", "end_time": "x"}),
        ("late, text end", {"start_time": dtu.Time(23), "duration": hours(hours=1),
                            "end_time": "x"}),
        ("text start and duration", {"start_time": "x", "duration": "x"}),
        ("french day", {**h1, "day_of_week": "lundi"}),
        ("float day", {**h1, "day_of_week": 5.0}),
        ("fraction day", {**h1, "day_of_week": 5.5}),
        ("true day", {**h1, "day_of_week": True}),
        ("false day", {**h1, "day_of_week": False}),
        ("big day", {**h1, "day_of_week": 2**70}),
        ("list day", {**h1, "day_of_week": [5]}),
        ("text date", {**h1, "date": "2024-06-15"}),
        ("datetime date", {**h1, "date": pendulum.datetime(2024, 6, 15)}),
        ("stdlib date", {**h1, "date": datetime.date(2024, 6, 15)}),
        ("month 13", {**h1, "month": 13}),
        ("float month", {**h1, "month": 6.0}),
        ("text month", {**h1, "month": "6"}),
        ("datetime start", {"start_time": pendulum.datetime(2024, 1, 1, 8, 15, tz="UTC"),
                            "duration": hours(hours=1)}),
        ("stdlib start", {"start_time": datetime.time(8, 0, fold=1),
                          "duration": datetime.timedelta(hours=1)}),
        ("pendulum duration", {"start_time": t,
                               "duration": pendulum.Duration(days=1, hours=1)}),
        ("text start, date never", {"start_time": "x", "duration": hours(hours=1),
                                    "date": "x"}),
        ("text start, monday", {"start_time": "x", "duration": hours(hours=1),
                                "day_of_week": 0}),
        ("text start, long", {"start_time": "x", "duration": hours(days=3),
                              "day_of_week": 3}),
        ("text start, sunday", {"start_time": "x", "duration": hours(hours=1),
                                "day_of_week": 6}),
    ]  # fmt: skip
    return [(label, False, data) for label, data in validated] + [
        (label, True, data) for label, data in constructed
    ]


def _method_case() -> Case:
    case = Case(
        "timewindow_model/time_window/method",
        method,
        "The methods of TimeWindow on validated windows (DST days, midnight, zero and"
        " multi-day durations, today of the frozen clock) and on windows of model_construct"
        " holding what no validator lets through: zoned times, negative and foreign"
        " durations, day names of another locale, strings where a time belongs.",
    )
    berlin = "Europe/Berlin"
    times = [
        ("berlin morning", pendulum.datetime(2024, 6, 15, 8, 30, tz=berlin)),
        ("berlin night", pendulum.datetime(2024, 6, 15, 23, 30, tz=berlin)),
        ("after midnight", pendulum.datetime(2024, 6, 16, 0, 30, tz=berlin)),
        ("gap day", pendulum.datetime(2024, 3, 31, 3, 15, tz=berlin)),
        ("fold", pendulum.datetime(2024, 10, 27, 2, 30, tz=berlin, fold=1)),
        ("utc monday", pendulum.datetime(2024, 6, 17, 9, 0, tz="UTC")),
        ("naive", pendulum.naive(2024, 6, 15, 8, 30)),
        ("stdlib", datetime.datetime(2024, 6, 15, 8, 30)),
    ]
    references: list[tuple[str, Any]] = [
        ("today", None),
        ("berlin noon", pendulum.datetime(2024, 6, 15, 12, tz=berlin)),
        ("spring day", pendulum.datetime(2024, 3, 31, tz=berlin)),
        ("autumn day", pendulum.datetime(2024, 10, 27, tz=berlin)),
        ("utc monday", pendulum.datetime(2024, 6, 17, tz="UTC")),
        ("stdlib", datetime.datetime(2024, 6, 15, 12)),
        ("year end", pendulum.datetime(9999, 12, 31, tz="UTC")),
    ]
    one = pendulum_dt.Duration(hours=1)
    three = pendulum_dt.Duration(hours=3)
    for label, construct, data in _method_windows():
        model = "ValueTimeWindow" if label == "day" else "TimeWindow"
        if label == "day":
            data = {**data, "value": 2.5}
        calls: list[tuple[str, str, list[Any]]] = []
        for name, moment in times:
            calls.append((f"contains {name}", "contains", [moment]))
        for name, moment in times[:4]:
            calls.append((f"contains {name} for 1 hour", "contains", [moment, one]))
        calls.append(("contains for 3 hours (timedelta)", "contains",
                      [times[0][1], datetime.timedelta(hours=3)]))  # fmt: skip
        for name, reference in references:
            refs = [] if reference is None else [reference]
            calls.append((f"earliest 1 hour {name}", "earliest_start_time", [one, *refs]))
            calls.append((f"latest 1 hour {name}", "latest_start_time", [one, *refs]))
            calls.append((f"available {name}", "available_duration", refs))
            if reference is not None:
                calls.append((f"window {name}", "_window_start_end", refs))
                calls.append((f"matches {name}", "_matches_start_date", refs))
        for name, reference in references[:2]:
            refs = [] if reference is None else [reference]
            calls.append((f"earliest 3 hours {name}", "earliest_start_time", [three, *refs]))
            calls.append((f"latest 3 hours {name}", "latest_start_time", [three, *refs]))
            calls.append((f"can fit 1 hour {name}", "can_fit_duration", [one, *refs]))
            calls.append((f"can fit 3 hours {name}", "can_fit_duration", [three, *refs]))
        kind = "constructed" if construct else "validated"
        contexts = {"Berlin": BERLIN_CTX, "UTC": UTC_CTX, "Berlin late": LATE_BERLIN_CTX,
                    "UTC late": LATE_UTC_CTX}  # fmt: skip
        for call_label, name, args in calls:
            zones = list(contexts) if "today" in call_label else ["Berlin"]
            for zone in zones:
                ctx = contexts[zone]
                case.call(f"{kind} {label}: {call_label} ({zone})", ctx, model, encode(data),
                          construct, name, [encode(arg) for arg in args])  # fmt: skip
    return case


def _sequences() -> list[tuple[str, str, bool, dict[str, Any]]]:
    """Sequences of the method cases: (label, model, constructed, data)."""
    hours = pendulum_dt.Duration
    day = {"start_time": "08:00", "duration": "2 hours"}
    night = {"start_time": "22:00", "duration": "4 hours"}
    monday = {"start_time": "10:00", "duration": "1 hour", "day_of_week": 0}
    late = {"start_time": "18:00", "end_time": "20:00"}

    def built(model: type[BaseModel], **fields: Any) -> BaseModel:
        return model.model_validate(fields)

    def raw(**fields: Any) -> BaseModel:
        return configabc.TimeWindow.model_construct(**fields)

    t8 = dtu.Time(8)
    valid = built(configabc.TimeWindow, **day)
    valued = built(configabc.ValueTimeWindow, **night, value=2.5)
    return [
        ("empty", "TimeWindowSequence", False, {"windows": []}),
        ("three", "TimeWindowSequence", False, {"windows": [day, night, monday]}),
        ("four", "TimeWindowSequence", False, {"windows": [late, monday, day, night]}),
        ("windows in the generic class", WINDOWS_GENERIC.__name__, False,
         {"windows": [day, night, monday]}),
        ("a value window in the windows generic class", WINDOWS_GENERIC.__name__, False,
         {"windows": [valued, day]}),
        ("value windows in the generic class", GENERIC.__name__, False,
         {"windows": [{**day, "value": 1.5}, {**night, "value": 0.5}]}),
        ("a value window in the base class", "TimeWindowSequence", False,
         {"windows": [valued, day]}),
        ("text start second", "TimeWindowSequence", True,
         {"windows": [valid, raw(start_time="x", duration=hours(hours=1))]}),
        ("text start first", "TimeWindowSequence", True,
         {"windows": [raw(start_time="x", duration=hours(hours=1)), valid]}),
        ("text duration second", "TimeWindowSequence", True,
         {"windows": [valid, raw(start_time=t8, duration="x")]}),
        ("never reached", "TimeWindowSequence", True,
         {"windows": [valid, raw(start_time="x", duration=hours(hours=1), date="x")]}),
        ("a str and an int", "TimeWindowSequence", True, {"windows": [valid, "x", 5]}),
        ("a str first", "TimeWindowSequence", True, {"windows": ["x", valid]}),
        ("a constructed tuple", "TimeWindowSequence", True,
         {"windows": (valid, built(configabc.TimeWindow, **night))}),
        ("a constructed empty tuple", "TimeWindowSequence", True, {"windows": ()}),
        ("a constructed tuple with a str", "TimeWindowSequence", True,
         {"windows": (valid, "x")}),
        ("a validated tuple", "TimeWindowSequence", False, {"windows": (day, night)}),
    ]  # fmt: skip


def _sequence_case() -> Case:
    case = Case(
        "timewindow_model/sequence/sequence_method",
        sequence_method,
        "The methods of TimeWindowSequence and TimeWindowSequence[ValueTimeWindow] on"
        " validated sequences and on sequences of model_construct that hold windows of"
        " model_construct or values that are no windows: the result, the windows it names"
        " and the windows after the call.",
    )
    berlin = "Europe/Berlin"
    one = pendulum_dt.Duration(hours=1)
    times = [
        ("morning", pendulum.datetime(2024, 6, 15, 8, 30, tz=berlin)),
        ("night", pendulum.datetime(2024, 6, 16, 0, 30, tz=berlin)),
        ("monday", pendulum.datetime(2024, 6, 17, 10, 30, tz=berlin)),
        ("evening", pendulum.datetime(2024, 6, 15, 19, 0, tz=berlin)),
        ("stdlib", datetime.datetime(2024, 6, 15, 8, 30)),
    ]
    references: list[tuple[str, Any]] = [
        ("today", None),
        ("berlin noon", pendulum.datetime(2024, 6, 15, 12, tz=berlin)),
        ("monday", pendulum.datetime(2024, 6, 17, tz=berlin)),
        ("naive", pendulum.naive(2024, 6, 15, 12)),
        ("stdlib", datetime.datetime(2024, 6, 15, 12)),
    ]
    grids = [
        ("day", pendulum.datetime(2024, 6, 15, tz=berlin), pendulum.datetime(2024, 6, 16, 2,
         tz=berlin), pendulum_dt.Duration(hours=2)),
        ("unaligned", pendulum.datetime(2024, 6, 15, 7, 50, tz=berlin),
         pendulum.datetime(2024, 6, 15, 9, tz=berlin), pendulum_dt.Duration(minutes=25)),
    ]  # fmt: skip
    for label, model, construct, data in _sequences():
        calls: list[tuple[str, str, list[Any]]] = []
        for name, moment in times:
            calls.append((f"contains {name}", "contains", [moment]))
        calls.append(("contains morning for 1 hour", "contains", [times[0][1], one]))
        for name, reference in references:
            refs = [] if reference is None else [reference]
            calls += [
                (f"earliest {name}", "earliest_start_time", [one, *refs]),
                (f"latest {name}", "latest_start_time", [one, *refs]),
                (f"can fit {name}", "can_fit_duration", [one, *refs]),
                (f"available {name}", "available_duration", refs),
                (f"applicable {name}", "get_applicable_windows", refs),
                (f"for duration {name}", "find_windows_for_duration", [one, *refs]),
                (f"start times {name}", "get_all_possible_start_times", [one, *refs]),
                (f"sort {name}", "sort_windows_by_start_time", refs),
            ]
        for name, start, end, interval in grids:
            for method in ("to_array", "to_series"):
                for align in (True, False):
                    calls.append((f"{method} {name} {align}", method,
                                  [start, end, interval, True, "context", align]))  # fmt: skip
        calls.append(("to_array boundary", "to_array", [*grids[0][1:], True, "x", True]))
        calls += [
            ("len", "__len__", []),
            ("iter", "__iter__", []),
            ("clear", "clear_windows", []),
            (
                "add a window",
                "add_window",
                [configabc.TimeWindow.model_validate({"start_time": "06:00"})],
            ),
            ("add a str", "add_window", ["y"]),
        ]
        for index in (0, 1, -1, -3, 5, -9):
            calls.append((f"getitem {index}", "__getitem__", [index]))
            calls.append((f"remove {index}", "remove_window", [index]))
        for call_label, name, args in calls:
            zones = ["Berlin", "UTC"] if "today" in call_label else ["Berlin"]
            for zone in zones:
                ctx = BERLIN_CTX if zone == "Berlin" else UTC_CTX
                case.call(f"{label}: {call_label} ({zone})", ctx, model, encode(data),
                          construct, name, [encode(arg) for arg in args])  # fmt: skip
    return case


def _value_sequences() -> list[tuple[str, str, bool, bool, dict[str, Any]]]:
    """Sequences of the value cases: (label, model, constructed, numbers, data).

    ``numbers`` says that every value is a float, an int, a bool or ``None``: only those
    get the calls of the grids and the cycles (what numpy and ``int()`` make of a str is
    not ported).
    """
    hours = pendulum_dt.Duration
    day = {"start_time": "08:00", "duration": "2 hours"}
    night = {"start_time": "22:00", "duration": "4 hours"}
    monday = {"start_time": "10:00", "duration": "1 hour", "day_of_week": 0}
    late = {"start_time": "18:00", "end_time": "20:00"}
    noon = {"start_time": "12:00", "duration": "1 hour"}

    def valued(fields: dict[str, Any], value: Any, **update: Any) -> BaseModel:
        window = configabc.ValueTimeWindow.model_validate(fields)
        return window.model_copy(update={"value": value, **update})

    def raw(**fields: Any) -> BaseModel:
        return configabc.ValueTimeWindow.model_construct(**fields)

    text_start = raw(start_time="x", duration=hours(hours=1), value=1.0)
    text_start_two = raw(start_time="x", duration=hours(hours=1), value=2.0)
    window = configabc.TimeWindow.model_validate(day)
    value, cycle = "ValueTimeWindowSequence", "CycleTimeWindowSequence"

    def midnight(value: float, day_of_week: Any, **fields: Any) -> BaseModel:
        return raw(start_time=dtu.Time(0), duration=hours(hours=1), value=value,
                   day_of_week=day_of_week, **fields)  # fmt: skip

    failed = valued(day, 1.0)
    try:
        setattr(failed, "day_of_week", 9)  # noqa: B010 - the validated assignment
    except ValidationError:
        pass
    return [
        ("values", value, False, True, {"windows": [{**day, "value": 1.5},
         {**night, "value": None}, {**monday, "value": 0.0}, {**late, "value": 3.25}]}),
        ("cycles", cycle, False, True, {"windows": [{**day, "value": 0.0},
         {**night, "value": 1.0}, {**monday, "value": 1.75}, {**late, "value": None},
         {**noon, "value": 1e20}]}),
        ("no cycles", cycle, False, True, {"windows": [{**day, "value": None}]}),
        ("empty cycles", cycle, False, True, {"windows": []}),
        ("the base class", "TimeWindowSequence", False, False, {"windows": [day]}),
        ("constructed numbers", cycle, True, True, {"windows": [valued(day, 3),
         valued(night, True), valued(late, -2.5), valued(noon, None)]}),
        ("a zero int and an empty str", value, True, False,
         {"windows": [valued(day, 0), valued(night, "")]}),
        ("a text value", cycle, True, False, {"windows": [valued(day, "x")]}),
        ("a zero duration value", value, True, False,
         {"windows": [valued(day, pendulum_dt.Duration())]}),
        ("a zero timedelta value", value, True, False,
         {"windows": [valued(day, datetime.timedelta(0))]}),
        ("a timedelta value", value, True, False,
         {"windows": [valued(day, datetime.timedelta(microseconds=1))]}),
        ("a month duration value", value, True, False,
         {"windows": [valued(day, pendulum.Duration(months=1))]}),
        ("an empty sequence value", value, True, False,
         {"windows": [valued(day, configabc.TimeWindowSequence())]}),
        ("a sequence value", value, True, False,
         {"windows": [valued(day, configabc.TimeWindowSequence(windows=[window]))]}),
        ("a sequence of an int as value", value, True, False,
         {"windows": [valued(day, _int_windows())]}),
        ("a time value", value, True, False, {"windows": [valued(day, dtu.Time(0))]}),
        ("a nan value", cycle, True, True, {"windows": [valued(day, 1.0),
         valued(night, float("nan"))]}),
        ("an inf value", cycle, True, True, {"windows": [valued(day, float("inf"))]}),
        ("a time window", cycle, True, True, {"windows": [window, valued(night, 1.0)]}),
        ("a text start", cycle, True, True, {"windows": [text_start, valued(day, 1.0)]}),
        ("a text start of another cycle", cycle, True, True,
         {"windows": [valued(day, 1.0), valued(late, 1.0), text_start_two]}),
        ("a text month", cycle, True, True, {"windows": [valued(day, 2.0, month="x"),
         valued(night, 1.0), valued(late, 2.0)]}),
        ("a str item", value, True, True, {"windows": [valued(day, 2.0), "x"]}),
        ("a str item of cycles", cycle, True, True, {"windows": [valued(day, 2.0), "x"]}),
        ("a Monday name", cycle, True, True, {"windows": [midnight(1.0, "Monday")]}),
        ("a Monday name and an invalid day of another cycle", cycle, True, True,
         {"windows": [midnight(2.0, "nope"), midnight(1.0, "monday")]}),
        ("a German Monday", cycle, True, True,
         {"windows": [midnight(1.0, "Montag", locale="de")]}),
        ("weekday 7", cycle, True, True, {"windows": [midnight(1.0, 7)]}),
        ("weekday nope", cycle, True, True, {"windows": [midnight(1.0, "nope")]}),
        ("weekday 2.5", cycle, True, True, {"windows": [midnight(1.0, 2.5)]}),
        ("two invalid days of one cycle", cycle, True, True,
         {"windows": [midnight(1.0, "Monday"), midnight(1.0, 7), midnight(1.0, "nope")]}),
        ("a failed assignment", cycle, True, True, {"windows": [failed]}),
        ("a text start without value", cycle, True, True,
         {"windows": [raw(start_time="x", duration=hours(hours=1), value=None)]}),
    ]  # fmt: skip


def _value_case() -> Case:
    case = Case(
        "timewindow_model/value_sequence/sequence_method",
        sequence_method,
        "The methods of ValueTimeWindowSequence and CycleTimeWindowSequence on validated"
        " sequences and on sequences of model_construct whose values the validator refuses"
        " (ints, bools, negative, NaN, inf, str), with windows of model_construct and items"
        " that are no value windows.",
    )
    berlin = "Europe/Berlin"
    times = [
        ("morning", pendulum.datetime(2024, 6, 15, 8, 30, tz=berlin)),
        ("night", pendulum.datetime(2024, 6, 16, 0, 30, tz=berlin)),
        ("monday", pendulum.datetime(2024, 6, 17, 10, 30, tz=berlin)),
        ("evening", pendulum.datetime(2024, 6, 15, 19, 0, tz=berlin)),
        ("stdlib", datetime.datetime(2024, 6, 15, 12, 30)),
    ]
    day = pendulum.datetime(2024, 6, 15, tz=berlin)
    grids = [
        ("day", day, day.add(days=1, hours=2), pendulum_dt.Duration(hours=2)),
        ("unaligned", day.add(hours=7, minutes=50), day.add(hours=9),
         pendulum_dt.Duration(minutes=25)),
        ("no interval", day, day.add(hours=2), pendulum_dt.Duration()),
        ("end before start", day.add(hours=10), day.add(hours=6), pendulum_dt.Duration(hours=1)),
        ("end at start", day.add(hours=8, minutes=30), day.add(hours=8, minutes=30),
         pendulum_dt.Duration(hours=1)),
        ("monday", day.add(days=2), day.add(days=2, hours=3), pendulum_dt.Duration(hours=1)),
    ]  # fmt: skip
    year_end = pendulum.datetime(9999, 12, 31, tz="UTC")
    matrices: list[tuple[str, Any, Any, Any]] = [
        ("aligned end at start", day.add(hours=8), day.add(hours=8), pendulum_dt.Duration(hours=1)),
        ("stdlib", datetime.datetime(2025, 1, 1), datetime.datetime(2025, 1, 1, 1),
         pendulum_dt.Duration(hours=1)),
        ("year end, two days", year_end, year_end.add(hours=1), pendulum_dt.Duration(days=2)),
    ]  # fmt: skip
    for label, model, construct, numbers, data in _value_sequences():
        calls: list[tuple[str, str, list[Any]]] = []
        for name, moment in times:
            calls.append((f"value {name}", "get_value_for_datetime", [moment]))
        if numbers:
            for name, start, end, interval in grids[:2]:
                for method in ("to_array", "to_series"):
                    for dropna in (True, False):
                        for align in (True, False):
                            calls.append((f"{method} {name} {dropna} {align}", method,
                                          [start, end, interval, dropna, "context", align]))  # fmt: skip
            calls.append(("to_array boundary", "to_array", [*grids[0][1:], True, "x", True]))
            calls.append(("num_cycles", "num_cycles", []))
            calls.append(("cycle_indices", "cycle_indices", []))
            calls.extend(
                (f"cycle_windows {position}", "cycle_windows", [position])
                for position in (0, 1, 2, -1)
            )
            for number in (0, 1, 2, -2, 3):
                for name, start, end, interval in [*grids[:3], grids[5]]:
                    calls.append((f"cycle {number} {name}", "cycle_to_array",
                                  [number, start, end, interval, True, "context", True]))  # fmt: skip
            calls.append(("cycle 1 day unaligned", "cycle_to_array",
                          [1, *grids[0][1:], True, "context", False]))  # fmt: skip
            for name, start, end, interval in [*grids, *matrices]:
                calls.append((f"matrix {name}", "cycles_to_matrix", [start, end, interval]))
        for call_label, name, args in calls:
            case.call(f"{label}: {call_label}", BERLIN_CTX, model, encode(data), construct,
                      name, [encode(arg) for arg in args])  # fmt: skip
    return case


WINDOW_FIELDS = ("start_time", "duration", "end_time", "day_of_week", "date", "month", "locale",
                 "value")  # fmt: skip


def reserve_window_percent(
    ctx: dict[str, Any],
    model: str,
    data: Any,
    construct: bool,
    bridge: str,
    reserve_percent: Optional[float],
    slot0: Any,
    start_slot: int,
    end_slot: int,
    slot_seconds: float,
) -> dict[str, Any]:
    """The fields of the windows and ``reserve_window_percent`` of ``optimization/reserve.py``.

    ``fields`` are ``getattr(window, name, None)`` of :data:`WINDOW_FIELDS` for each window
    (without ``value`` for ``plain``), what a conversion of the sequence to the plain types
    must keep; ``bridge`` names the conversion the replay takes (``plain``, ``values``,
    ``cycles`` or ``reserve``; its ``value`` is ``float(value)`` as the reserve reads it).
    ``bridged`` is False, and nothing else is recorded, when a window has a field the plain
    types do not hold (:func:`_bridged`).
    """
    with _context(ctx):
        cls = MODELS[model]
        given = decode(data, MODELS)
        instance: Any = cls.model_construct(**given) if construct else cls.model_validate(given)
        if not all(_bridged(window, bridge) for window in instance.windows):
            return {"bridged": False}
        names = WINDOW_FIELDS[:-1] if bridge == "plain" else WINDOW_FIELDS
        fields = [[encode(_field(window, name, bridge)) for name in names]
                  for window in instance.windows]  # fmt: skip
        percent = reserve.reserve_window_percent(
            instance, reserve_percent, decode(slot0, MODELS), start_slot, end_slot, slot_seconds
        )
        return {"bridged": True, "fields": fields, "reserve": percent}


def _field(window: Any, name: str, bridge: str) -> Any:
    """``getattr(window, name, None)``, a ``value`` of the reserve bridge as ``float()``."""
    field = getattr(window, name, None)
    if bridge == "reserve" and name == "value" and field is not None:
        return float(field)
    return field


def _small_int(value: Any) -> bool:
    """Whether ``value`` is an int (no bool) of the range of a Rust ``i64``."""
    return type(value) is int and -(2**63) <= value < 2**63


def _bridged(window: Any, bridge: str) -> bool:
    """Whether the plain types of eos-timewindow hold every field of ``window``.

    The plain window holds a ``Time`` start and end (no date-time), a ``timedelta``
    duration, a ``date`` (no date-time), a weekday as an int or a str, a month as an int
    and a locale as a str. The value window of ``values`` and ``cycles`` holds a float or
    ``None`` value; the reserve takes any int, bool or float, and ``None`` for a window
    without value. A conversion gives no sequence for a window it cannot hold.
    """
    if not isinstance(window, configabc.TimeWindow):
        return False
    fields = window.__dict__
    end, date = fields.get("end_time"), fields.get("date")
    day, month, locale = fields.get("day_of_week"), fields.get("month"), fields.get("locale")
    plain = (
        isinstance(fields.get("start_time"), datetime.time)
        and (end is None or isinstance(end, datetime.time))
        and isinstance(fields.get("duration"), datetime.timedelta)
        and (date is None or isinstance(date, datetime.date))
        and not isinstance(date, datetime.datetime)
        and (day is None or type(day) is str or _small_int(day))
        and (month is None or _small_int(month))
        and (locale is None or type(locale) is str)
    )
    value = fields.get("value")
    if bridge in ("values", "cycles"):
        return plain and "value" in fields and (value is None or type(value) is float)
    if bridge == "reserve":
        return plain and (value is None or type(value) in (bool, float) or _small_int(value))
    return plain


def _bridge_case() -> Case:
    case = Case(
        "timewindow_model/bridge/reserve_window_percent",
        reserve_window_percent,
        "The windows of sequence models as the plain types of eos-timewindow take them: every"
        " field of every window in order, and the reserve of optimization/reserve.py (the"
        " first window that contains a slot gives its value, a window without value the"
        " configured percentage).",
    )
    value_window = configabc.ValueTimeWindow.model_validate(
        {"start_time": "08:00", "duration": "1 hour", "value": 73}
    )
    monday = configabc.ValueTimeWindow.model_construct(
        start_time=dtu.Time(10), duration=pendulum_dt.Duration(hours=1), value=1.0,
        day_of_week="Monday",
    )  # fmt: skip
    full = {"start_time": "07:00", "end_time": "09:30", "duration": "3 hours", "day_of_week": 0,
            "date": "2025-01-06", "month": 1, "locale": "de"}  # fmt: skip
    sequences: list[tuple[str, str, bool, list[str], dict[str, Any]]] = [
        ("a value window and a window", "TimeWindowSequence", False, ["reserve"],
         {"windows": [value_window, {"start_time": "09:00", "duration": "1 hour"}]}),
        ("overlapping values", "ValueTimeWindowSequence", False, ["values", "reserve"],
         {"windows": [{"start_time": "08:00", "duration": "2 hours", "value": 50},
                      {"start_time": "09:00", "duration": "2 hours", "value": 10},
                      {"start_time": "12:00", "duration": "1 hour"}]}),
        ("cycles", "CycleTimeWindowSequence", False, ["cycles", "reserve"],
         {"windows": [{"start_time": "08:00", "duration": "1 hour", "value": 0},
                      {**full, "value": 1.5}]}),
        ("a constructed weekday name", "CycleTimeWindowSequence", True, ["cycles", "reserve"],
         {"windows": [monday]}),
        ("windows", "TimeWindowSequence", False, ["plain", "reserve"],
         {"windows": [{"start_time": "08:00", "duration": "1 hour"}, full]}),
    ]  # fmt: skip

    def constructed(cls: Any, **fields: Any) -> Any:
        given = {"start_time": dtu.Time(8), "duration": pendulum_dt.Duration(hours=2)}
        return cls.model_construct(**{**given, **fields})

    foreign: list[tuple[str, dict[str, Any]]] = [
        ("a float weekday", {"day_of_week": 0.0}),
        ("a bool weekday", {"day_of_week": False}),
        ("a weekday beyond i64", {"day_of_week": 2**70}),
        ("a bool month", {"month": True}),
        ("a float month", {"month": 1.0}),
        ("an int locale", {"locale": 5}),
        ("a date-time start", {"start_time": pendulum.datetime(2025, 1, 6, 8, tz="UTC")}),
        ("a date-time end", {"end_time": pendulum.datetime(2025, 1, 6, 9, tz="UTC")}),
        ("a date-time date", {"date": pendulum.datetime(2025, 1, 6, tz="UTC")}),
    ]
    for label, fields in foreign:
        sequences.append((f"{label} of a window", "TimeWindowSequence", True,
                          ["plain", "reserve"],
                          {"windows": [constructed(configabc.TimeWindow, **fields)]}))  # fmt: skip
        sequences.append((label, "ValueTimeWindowSequence", True, ["values", "reserve"],
                          {"windows": [constructed(configabc.ValueTimeWindow, value=1.0,
                                                   **fields)]}))  # fmt: skip
    for label, value in [("an int value", 2), ("a bool value", True),
                         ("a value beyond i64", 2**70)]:  # fmt: skip
        sequences.append((label, "ValueTimeWindowSequence", True, ["values", "reserve"],
                          {"windows": [constructed(configabc.ValueTimeWindow,
                                                   value=value)]}))  # fmt: skip
    plain_item = constructed(configabc.TimeWindow, duration=pendulum_dt.Duration(hours=1))
    sequences.append(("a window without value", "ValueTimeWindowSequence", True,
                      ["values", "reserve"],
                      {"windows": [plain_item, constructed(configabc.ValueTimeWindow,
                                                           value=1.0)]}))  # fmt: skip
    slot0 = pendulum.datetime(2025, 1, 6, 7, tz="UTC")
    for label, model, construct, bridges, data in sequences:
        for bridge in bridges:
            for percent in (20.0, None):
                case.call(f"{label}: {bridge} {percent}", UTC_CTX, model, encode(data), construct,
                          bridge, percent, encode(slot0), 0, 7, 3600.0)  # fmt: skip
    return case


def record() -> list[Case]:
    """Record the cases of the time window models."""
    logger.disable("akkudoktoreos")
    try:
        with _bundled_zone_data(), _frozen_clock():
            return [
                _describe_case(),
                _validate_case(),
                _transform_case(),
                _naive_time_case(),
                _config_dump_case(),
                _construct_case(),
                _day_validator_case(),
                _assign_case(),
                _equal_case(),
                _method_case(),
                _sequence_case(),
                _value_case(),
                _bridge_case(),
            ]
    finally:
        logger.enable("akkudoktoreos")
