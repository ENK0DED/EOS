"""Recording target: the time windows of ``akkudoktoreos.config.configabc``.

The cases call the reference with descriptors of date-times, times, dates and durations
(see ``parity.targets.datetimeutil``) and in the context of ``datetimeutil``: a frozen
clock, the bundled zone data and pendulum's local zone of the call. A window is passed as
the dict of its fields (descriptors), built by pydantic in the wrapper; a window that a
method returns is recorded as its index in the sequence.

The constructor cases record what pydantic returns: the fields of the window, or the
first entry of its ``ValidationError`` (location, type, message). Exceptions that pydantic
does not wrap are recorded as exceptions. ``calendar.day_name`` (the weekday names of the
process locale, ``LC_TIME``) is C's unless a call names other names.
"""

import calendar
import contextlib
import datetime
import importlib.metadata
import os
import sys
from pathlib import Path
from typing import Any, Callable, Iterator, Optional
from unittest import mock

import numpy as np
import pandas as pd
import pendulum
import pydantic
from babel import localedata
from babel.dates import get_day_names
from loguru import logger

from akkudoktoreos.config import configabc
from parity.case import Case
from parity.targets import datetimeutil as dtu_target
from parity.targets.datetimeutil import _ctx, _dt, _tz, decode, encode

VERSIONS = {"babel": "2.19.0", "pydantic": "2.14.4"}

# The weekday names of a process whose LC_TIME is German (glibc's de_DE): the C locale
# is the only one the recording machine has, so the names are set as glibc has them.
GERMAN_PROCESS = ["Montag", "Dienstag", "Mittwoch", "Donnerstag", "Freitag", "Samstag", "Sonntag"]


def _check_versions() -> None:
    for name, version in VERSIONS.items():
        installed = importlib.metadata.version(name)
        if installed != version:
            raise RuntimeError(f"{name} {installed} is installed, the cases need {version}")


# ---------------------------------------------------------------- descriptors


def _time(
    fields: tuple[int, ...], cls: str = "eos", tz: Optional[dict[str, Any]] = None
) -> dict[str, Any]:
    return {"kind": "time", "class": cls, "fields": list(fields), "tz": tz}


def _date(fields: tuple[int, int, int], cls: str = "pendulum") -> dict[str, Any]:
    return {"kind": "date", "class": cls, "fields": list(fields)}


def _dur(cls: str = "pendulum", **fields: Any) -> dict[str, Any]:
    return {"kind": "duration", "class": cls, **fields}


def _window(desc: dict[str, Any]) -> configabc.TimeWindow:
    """Build a window from the descriptors of its fields; with ``value`` a ValueTimeWindow."""
    kwargs = {key: decode(value) for key, value in desc.items()}
    if "value" in kwargs:
        return configabc.ValueTimeWindow(**kwargs)
    return configabc.TimeWindow(**kwargs)


def _encode_window(window: configabc.TimeWindow) -> dict[str, Any]:
    node = {
        "start_time": encode(window.start_time),
        "duration": encode(window.duration),
        "end_time": encode(window.end_time),
        "day_of_week": window.day_of_week,
        "date": encode(window.date),
        "month": window.month,
        "locale": window.locale,
    }
    if isinstance(window, configabc.ValueTimeWindow):
        node["value"] = window.value
    return node


def _first_error(error: pydantic.ValidationError) -> dict[str, Any]:
    entry = error.errors()[0]
    return {
        "kind": "validation_error",
        "loc": list(entry["loc"]),
        "type": entry["type"],
        "msg": entry["msg"],
    }


@contextlib.contextmanager
def _process_day_names(day_names: Optional[list[str]]) -> Iterator[None]:
    if day_names is None:
        yield
        return
    with mock.patch.object(calendar, "day_name", list(day_names)):
        yield


def _int(value: int) -> Any:
    """An int of the codec (64 bits), else its decimal digits."""
    if -(2**63) <= value < 2**63:
        return value
    return {"kind": "bigint", "repr": str(value)}


# ---------------------------------------------------------------- wrappers


def time_window(
    ctx: dict[str, Any], fields: dict[str, Any], day_names: Optional[list[str]] = None
) -> Any:
    """``TimeWindow(**fields)`` (``ValueTimeWindow`` with ``value``)."""

    def run() -> Any:
        with _process_day_names(day_names):
            try:
                return _encode_window(_window(fields))
            except pydantic.ValidationError as error:
                return _first_error(error)

    return dtu_target._call(ctx, run)


def require_naive_time(ctx: dict[str, Any], value: Any) -> Any:
    """``TimeWindow.require_naive_time(value)``; a ``fold`` of the descriptor is set."""

    def run() -> Any:
        time = decode(value)
        if isinstance(value, dict) and "fold" in value:
            # datetime.time.replace keeps the class and sets the fold (pendulum's sets 0).
            time = datetime.time.replace(time, fold=value["fold"])
        return configabc.TimeWindow.require_naive_time(time)

    return dtu_target._call(ctx, run)


def transform_to_duration(ctx: dict[str, Any], value: Any) -> Any:
    """``TimeWindow.transform_to_duration(value)``."""
    return dtu_target._call(ctx, lambda: configabc.TimeWindow.transform_to_duration(decode(value)))


def serialize_duration(ctx: dict[str, Any], value: Any) -> Any:
    """``window.serialize_duration(value)`` of a window of no interest."""
    window = configabc.TimeWindow(start_time=decode(_time((0, 0))))
    return dtu_target._call(ctx, lambda: window.serialize_duration(decode(value)))


def validate_day_of_week_with_locale(
    ctx: dict[str, Any],
    day_of_week: Any,
    locale: Optional[str],
    day_names: Optional[list[str]] = None,
) -> Any:
    """The model validator on a window built without validation; the new ``day_of_week``."""

    def run() -> Any:
        window = configabc.TimeWindow.model_construct(
            start_time=decode(_time((0, 0))), day_of_week=day_of_week, locale=locale
        )
        with _process_day_names(day_names):
            # pydantic leaves the function on the class; its stubs see the decorator proxy.
            validator: Any = configabc.TimeWindow.validate_day_of_week_with_locale
            validator(window)
        return window.day_of_week

    return dtu_target._call(ctx, run)


# How a recorded message writes Babel's folder of locale data (``localedata._dirname``).
LOCALE_DATA = "<locale-data>"


def day_names(ctx: dict[str, Any], locale: list[str]) -> Any:
    """``get_day_names("wide", locale=...)`` of each locale: the 7 names, or the exception.

    An ``OSError`` also gives ``errno``, ``strerror`` and ``filename`` relative to Babel's
    folder of locale data; its message writes that folder as :data:`LOCALE_DATA`.
    """

    def one(identifier: str) -> Any:
        try:
            names = get_day_names("wide", locale=identifier)
            return [names[i] for i in range(7)]
        except OSError as error:
            return {
                "error": type(error).__name__,
                "errno": error.errno,
                "strerror": error.strerror,
                "filename": os.path.relpath(error.filename, localedata._dirname),
                "message": str(error).replace(localedata._dirname, LOCALE_DATA),
            }
        except Exception as error:  # noqa: BLE001 - every outcome is recorded
            return {"error": type(error).__name__, "message": str(error)}

    return dtu_target._call(ctx, lambda: [one(identifier) for identifier in locale])


def window_method(ctx: dict[str, Any], window: dict[str, Any], method: str, args: list[Any]) -> Any:
    """``window.<method>(*args)``."""

    def run() -> Any:
        built = _window(window)
        return dtu_target._method(built, method)(*(decode(arg) for arg in args))

    return dtu_target._call(ctx, run)


def contains_sweep(
    ctx: dict[str, Any],
    windows: list[dict[str, Any]],
    zone: str,
    wall: np.ndarray,
    duration: Any,
) -> Any:
    """``window.contains(t, duration)`` of each window and each date-time.

    Args:
        ctx: The context of the call.
        windows: The windows (descriptors of their fields).
        zone: The pendulum zone of the date-times.
        wall: One row per date-time: year, month, day, hour, minute, second, microsecond
            and fold of a pendulum ``DateTime`` in ``zone``.
        duration: The ``duration`` argument.

    Returns:
        ``int8`` of shape ``(len(wall), len(windows))``, 1 where the window contains it.
    """

    def run() -> Any:
        built = [_window(desc) for desc in windows]
        tz = pendulum.timezone(zone)
        out = np.zeros((len(wall), len(built)), dtype=np.int8)
        for i, row in enumerate(wall.tolist()):
            year, month, day, hour, minute, second, microsecond, fold = row
            t = pendulum.DateTime(
                year, month, day, hour, minute, second, microsecond, tzinfo=tz, fold=fold
            )
            for j, window in enumerate(built):
                out[i, j] = window.contains(t, decode(duration))
        return out

    return dtu_target._call(ctx, run)


def to_array_sweep(
    ctx: dict[str, Any],
    shapes: list[dict[str, Any]],
    values: np.ndarray,
    start: Any,
    end: Any,
    interval: Any,
    dropna: bool,
) -> Any:
    """``ValueTimeWindowSequence.to_array`` of the windows ``shapes`` with each row of values.

    Args:
        ctx: The context of the call.
        shapes: The windows without their values (descriptors of their fields).
        values: One row per sequence, one ``float64`` value per shape.
        start: The ``start_datetime`` argument.
        end: The ``end_datetime`` argument.
        interval: The ``interval`` argument.
        dropna: The ``dropna`` argument.

    Returns:
        ``float64`` of shape ``(len(values), steps)``, the array of each sequence.
    """

    def run() -> Any:
        rows = []
        for row in values.tolist():
            windows = [
                configabc.ValueTimeWindow(
                    **{key: decode(field) for key, field in shape.items()}, value=v
                )
                for shape, v in zip(shapes, row)
            ]
            sequence = configabc.ValueTimeWindowSequence(windows=windows)
            rows.append(
                sequence.to_array(
                    decode(start), decode(end), decode(interval), dropna, "context", True
                )
            )
        return np.array(rows, dtype=np.float64)

    return dtu_target._call(ctx, run)


SEQUENCES: dict[str, Callable[..., Any]] = {
    "TimeWindowSequence": configabc.TimeWindowSequence,
    "ValueTimeWindowSequence": configabc.ValueTimeWindowSequence,
    "CycleTimeWindowSequence": configabc.CycleTimeWindowSequence,
}


def sequence_method(
    ctx: dict[str, Any],
    sequence: str,
    windows: list[dict[str, Any]],
    method: str,
    args: list[Any],
) -> Any:
    """``sequence.<method>(*args)``: the result and the windows (indices) after the call.

    A window of the result or of the sequence is ``{"kind": "window", "index": i}``, its
    index in ``windows`` (``add_window`` adds the window ``len(windows)``).
    """

    def run() -> Any:
        built = SEQUENCES[sequence](windows=[_window(desc) for desc in windows])
        objects = list(built.windows)
        if method == "add_window":
            added = _window(args[0])
            objects.append(added)
            call_args: list[Any] = [added]
        else:
            call_args = [decode(arg) for arg in args]

        def index(window: Any) -> dict[str, Any]:
            found = [i for i, item in enumerate(objects) if item is window]
            return {"kind": "window", "index": found[0]}

        def node(value: Any) -> Any:
            if isinstance(value, configabc.TimeWindow):
                return index(value)
            if isinstance(value, tuple):
                return {"kind": "tuple", "items": [node(item) for item in value]}
            if isinstance(value, list):
                return [node(item) for item in value]
            if isinstance(value, np.ndarray):
                return value
            if method in ("cycles_to_matrix", "cycle_indices") and type(value) is int:
                return _int(value)
            return encode(value)

        result = dtu_target._method(built, method)(*call_args)
        if method == "__iter__":
            result = list(result)
        return {"result": node(result), "windows": [index(w) for w in built.windows]}

    return dtu_target._call(ctx, run)


class _CapturedPandas:
    """``pd`` of ``configabc`` for ``to_series``: hands back what the Series is built from."""

    @staticmethod
    def DatetimeIndex(data: Any) -> list[Any]:  # noqa: N802 - the name of pandas
        return list(data)

    @staticmethod
    def Series(values: Any, index: Any, dtype: Any) -> tuple[list[Any], Any]:  # noqa: N802
        return list(values), index


def to_series(ctx: dict[str, Any], sequence: str, windows: list[dict[str, Any]], args: Any) -> Any:
    """``sequence.to_series(*args)`` up to the ``pd.Series`` it returns.

    ``timestamps`` and ``values`` are what the method hands to ``pd.DatetimeIndex`` and to
    ``pd.Series``; ``series`` is what pandas makes of them (``{"ok": {"index": [str],
    "dtype": str, "values": array}}`` or ``{"raised": [class, message]}``), which no Rust
    port has yet.
    """

    def run() -> Any:
        built = SEQUENCES[sequence](windows=[_window(desc) for desc in windows])
        with mock.patch.object(configabc, "pd", _CapturedPandas):
            values, timestamps = built.to_series(*[decode(arg) for arg in args])
        try:
            series = pd.Series(values, index=pd.DatetimeIndex(timestamps), dtype=np.float64)
            built_series: dict[str, Any] = {
                "ok": {
                    "index": [str(stamp) for stamp in series.index],
                    "dtype": str(series.index.dtype),
                    "values": series.to_numpy(),
                }
            }
        except Exception as error:  # noqa: BLE001 - every exception is an observation
            built_series = {"raised": [type(error).__name__, str(error)]}
        return {
            "timestamps": [encode(stamp) for stamp in timestamps],
            "values": np.array(values, dtype=np.float64),
            "series": built_series,
        }

    return dtu_target._call(ctx, run)


def config_save_mode(value: str) -> Any:
    """``ConfigSaveMode(value).value``."""
    return configabc.ConfigSaveMode(value).value


def config_scope(value: str) -> Any:
    """``ConfigScope(value).value``."""
    return configabc.ConfigScope(value).value


@contextlib.contextmanager
def _process(environ: dict[str, str], version: str, dockerenv: bool) -> Iterator[None]:
    real_exists = os.path.exists

    def exists(path: Any) -> bool:
        return dockerenv if path == "/.dockerenv" else real_exists(path)

    with (
        mock.patch.dict(os.environ, environ, clear=True),
        mock.patch.object(sys, "version", version),
        mock.patch.object(os.path, "exists", exists),
    ):
        yield


def is_home_assistant_addon(environ: dict[str, str]) -> Any:
    """``is_home_assistant_addon()`` with ``os.environ`` set to ``environ``."""
    with _process(environ, sys.version, False):
        return configabc.is_home_assistant_addon()


def runtime_environment(environ: dict[str, str], version: str, dockerenv: bool) -> Any:
    """``runtime_environment()`` of a process with these ``os.environ`` and ``sys.version``."""
    with _process(environ, version, dockerenv):
        return configabc.runtime_environment()


# ---------------------------------------------------------------- inputs

BERLIN = _tz("Europe/Berlin")
NEW_YORK = _tz("America/New_York")
UTC = _tz("UTC")
LORD_HOWE = _tz("Australia/Lord_Howe")

H = 3600

# Windows by what they cover.
WINDOWS: dict[str, dict[str, Any]] = {
    "daily": {"start_time": _time((8, 0)), "duration": _dur(hours=2)},
    "midnight": {"start_time": _time((22, 0)), "duration": _dur(hours=4)},
    "end_after_duration": {
        "start_time": _time((6, 0)),
        "end_time": _time((9, 0)),
        "duration": _dur(hours=1),
    },
    "end_before_duration": {
        "start_time": _time((6, 0)),
        "end_time": _time((7, 0)),
        "duration": _dur(hours=3),
    },
    "end_next_day": {"start_time": _time((23, 0)), "end_time": _time((1, 0))},
    "end_equals_start": {"start_time": _time((5, 0)), "end_time": _time((5, 0))},
    "multi_day": {"start_time": _time((10, 0)), "duration": "3 days"},
    "weekday": {"start_time": _time((9, 0)), "duration": _dur(hours=8), "day_of_week": 2},
    "weekday_name": {
        "start_time": _time((9, 0)),
        "duration": _dur(hours=8),
        "day_of_week": "Sonntag",
        "locale": "de",
    },
    "date_spring": {
        "start_time": _time((1, 30)),
        "duration": _dur(hours=2),
        "date": _date((2024, 3, 31)),
    },
    "date_fall": {
        "start_time": _time((2, 30)),
        "duration": _dur(minutes=30),
        "date": _date((2024, 10, 27)),
    },
    "month": {"start_time": _time((0, 0)), "duration": _dur(hours=24), "month": 6},
    "nonexistent_start": {"start_time": _time((2, 30)), "duration": _dur(hours=1)},
    "zero": {"start_time": _time((12, 0))},
    "fractional": {
        "start_time": _time((7, 15, 30, 250000), "pendulum"),
        "duration": _dur("timedelta", seconds=2710, microseconds=500000),
    },
    "aware_start": {
        "start_time": _time((18, 0), "pendulum", NEW_YORK),
        "duration": 5400,
    },
    "stdlib_times": {
        "start_time": _time((20, 0), "stdlib"),
        "end_time": _time((3, 0), "stdlib"),
        "duration": _dur("timedelta", seconds=H),
    },
    "month_duration": {"start_time": _time((0, 0)), "duration": _dur(months=1)},
}

REFERENCE_DATES = [
    _dt((2024, 6, 15, 10, 20, 30, 123456), BERLIN),
    _dt((2024, 3, 31, 0, 0, 0), BERLIN),
    _dt((2024, 3, 31, 12, 0, 0), BERLIN),
    _dt((2024, 10, 27, 0, 0, 0), BERLIN),
    _dt((2024, 10, 27, 2, 30, 0), BERLIN, fold=1),
    _dt((2024, 6, 19, 7, 0, 0), UTC),
    _dt((2024, 6, 16, 23, 0, 0), BERLIN),
    _dt((2024, 2, 29, 23, 59, 59, 999999), NEW_YORK),
    _dt((2024, 3, 10, 0, 0, 0), NEW_YORK),
    _dt((2024, 4, 7, 1, 0, 0), LORD_HOWE),
    _dt((2024, 6, 15, 10, 0, 0), None),
    _dt((2024, 6, 15, 10, 0, 0), BERLIN, "pydantic"),
    _dt((2024, 6, 15, 10, 0, 0), None, "stdlib"),
    _dt((2024, 6, 15, 10, 0, 0), {"type": "ZoneInfo", "key": "Europe/Berlin"}, "stdlib"),
]

DURATIONS = [
    _dur(hours=1),
    _dur("timedelta"),
    _dur("pydantic", hours=3, minutes=30),
    _dur(days=2),
    _dur("timedelta", seconds=-60),
    _dur(months=1),
]


def _constructor_case() -> Case:
    case = dtu_target._case(
        "timewindow/time_window",
        time_window,
        "TimeWindow and ValueTimeWindow from typed fields: pydantic's order of the field"
        " validators and constraints, the first ValidationError entry, exceptions that pass"
        " through, the C locale's and German weekday names of the process.",
    )
    ctx = _ctx()
    for name, fields in WINDOWS.items():
        case.call(name, ctx, fields)
    start = {"start_time": _time((8, 0))}
    calls: list[tuple[str, dict[str, Any], Optional[list[str]]]] = [
        ("day_int_7", {**start, "day_of_week": 7}, None),
        ("day_int_negative", {**start, "day_of_week": -1}, None),
        ("day_int_6", {**start, "day_of_week": 6}, None),
        ("day_bool", {**start, "day_of_week": True}, None),
        ("day_english_upper", {**start, "day_of_week": "MONDAY"}, None),
        ("day_unknown", {**start, "day_of_week": "xx"}, None),
        ("day_unknown_locale_de", {**start, "day_of_week": "xx", "locale": "de"}, None),
        ("day_locale_upper", {**start, "day_of_week": "dimanche", "locale": "FR"}, None),
        ("day_locale_space", {**start, "day_of_week": "lundi", "locale": "fr "}, None),
        ("day_locale_hyphen", {**start, "day_of_week": "lundi", "locale": "fr-FR"}, None),
        ("day_locale_unknown", {**start, "day_of_week": "lundi", "locale": "xx"}, None),
        ("day_locale_unknown_region", {**start, "day_of_week": "lundi", "locale": "de_US"}, None),
        ("day_locale_empty", {**start, "day_of_week": "lundi", "locale": ""}, None),
        ("day_english_first", {**start, "day_of_week": "monday", "locale": "fr"}, None),
        ("day_locale_unused", {**start, "day_of_week": 3, "locale": "xx"}, None),
        ("day_process_german", {**start, "day_of_week": "sonntag"}, GERMAN_PROCESS),
        ("day_process_german_english", {**start, "day_of_week": "sunday"}, GERMAN_PROCESS),
        (
            "day_process_duplicates",
            {**start, "day_of_week": "x"},
            ["x", "y", "x", "z", "w", "v", "u"],
        ),
        ("day_locale_c", {**start, "day_of_week": "Montag", "locale": "C"}, None),
        ("day_locale_posix_utf8", {**start, "day_of_week": "lunes", "locale": "es.UTF-8"}, None),
        ("day_locale_likely", {**start, "day_of_week": "星期一", "locale": "zh_TW"}, None),
        ("month_0", {**start, "month": 0}, None),
        ("month_13", {**start, "month": 13}, None),
        ("month_12", {**start, "month": 12}, None),
        ("month_and_duration", {**start, "month": 13, "duration": "xx"}, None),
        ("month_and_day", {**start, "month": 13, "day_of_week": 9}, None),
        ("duration_string", {**start, "duration": "1 hour 30 minutes"}, None),
        ("duration_int", {**start, "duration": 90}, None),
        ("duration_float", {**start, "duration": 90.5}, None),
        ("duration_bad", {**start, "duration": "xx"}, None),
        ("duration_list", {**start, "duration": [1, 2]}, None),
        ("duration_none", {**start, "duration": None}, None),
        ("duration_months", {**start, "duration": _dur(years=1, months=2, days=3)}, None),
        ("duration_pydantic", {**start, "duration": _dur("pydantic", weeks=1, seconds=5)}, None),
        (
            "duration_interval",
            {
                **start,
                "duration": {
                    "kind": "interval",
                    "start": _dt((2024, 1, 1, 0, 0, 0), UTC),
                    "end": _dt((2024, 3, 1, 12, 0, 0), UTC),
                },
            },
            None,
        ),
        ("duration_negative", {**start, "duration": _dur("timedelta", seconds=-1)}, None),
        (
            "duration_interval_years",
            {
                **start,
                "duration": {
                    "kind": "interval",
                    "start": _dt((2022, 1, 1, 0, 0, 0), UTC),
                    "end": _dt((2024, 3, 1, 12, 0, 0), UTC),
                },
            },
            None,
        ),
        ("duration_iso_years", {**start, "duration": "P1Y2M3D"}, None),
        ("duration_iso_year", {**start, "duration": "P1Y"}, None),
        ("duration_infinite", {**start, "duration": float("inf")}, None),
        ("duration_too_large", {**start, "duration": 1e300}, None),
        ("duration_infinite_month", {**start, "duration": float("inf"), "month": 13}, None),
        ("duration_bad_and_month_0", {**start, "duration": "xx", "month": 0}, None),
        # A ValueError of start_time is kept; an OverflowError of duration after it leaves
        # at once and discards it.
        (
            "start_offset_zone",
            {
                "start_time": _time(
                    (8, 0), "pendulum", {"type": "timezone", "offset_us": 3_600_000_000}
                )
            },
            None,
        ),
        (
            "start_offset_zone_then_infinite",
            {
                "start_time": _time(
                    (8, 0), "pendulum", {"type": "timezone", "offset_us": 3_600_000_000}
                ),
                "duration": float("inf"),
            },
            None,
        ),
        ("start_aware_stdlib", {"start_time": _time((8, 0), "stdlib", UTC)}, None),
        ("start_aware_eos", {"start_time": _time((8, 0), "eos", BERLIN)}, None),
        ("end_aware", {**start, "end_time": _time((9, 0), "pendulum", BERLIN)}, None),
        ("date_stdlib", {**start, "date": _date((2024, 1, 2), "stdlib")}, None),
        ("value", {**start, "value": 1.5}, None),
        ("value_int", {**start, "value": 2}, None),
        ("value_zero", {**start, "value": 0.0}, None),
        ("value_negative_zero", {**start, "value": -0.0}, None),
        ("value_negative", {**start, "value": -1.0}, None),
        ("value_nan", {**start, "value": float("nan")}, None),
        ("value_inf", {**start, "value": float("inf")}, None),
        ("value_none", {**start, "value": None}, None),
        ("value_and_day", {**start, "value": -1.0, "day_of_week": 9}, None),
        ("value_and_month", {**start, "value": -1.0, "month": 0}, None),
        ("value_and_locale", {**start, "value": 1.0, "day_of_week": "x", "locale": "xx"}, None),
    ]
    for label, fields, names in calls:
        case.call(label, ctx, fields, names)
    return case


def _validator_cases() -> list[Case]:
    ctx = _ctx()
    naive = dtu_target._case(
        "timewindow/require_naive_time",
        require_naive_time,
        "The field validator of the times, called on the class: an aware time of each class"
        " loses its zone (and the fold of pendulum's classes).",
    )
    for label, value in (
        ("none", None),
        ("naive", _time((8, 0))),
        ("eos_aware", _time((8, 0, 1, 2), "eos", BERLIN)),
        ("pendulum_aware", _time((23, 59, 59, 999999), "pendulum", UTC)),
        ("stdlib_aware", _time((8, 0), "stdlib", {"type": "timezone", "offset_us": 3_600_000_000})),
    ):
        naive.call(label, ctx, value)
    for label, value in (
        ("stdlib_aware_fold", {**_time((1, 30), "stdlib", NEW_YORK), "fold": 1}),
        ("pendulum_aware_fold", {**_time((1, 30), "pendulum", NEW_YORK), "fold": 1}),
        ("eos_aware_fold", {**_time((1, 30), "eos", NEW_YORK), "fold": 1}),
        ("eos_naive_fold", {**_time((1, 30), "eos"), "fold": 1}),
    ):
        naive.call(label, ctx, value)
    transform = dtu_target._case(
        "timewindow/transform_to_duration",
        transform_to_duration,
        "The before-validator of duration, called on the class (to_duration).",
    )
    durations: tuple[tuple[str, Any], ...] = (
        ("string", "2 hours"),
        ("string_bad", "xx"),
        ("int", 3600),
        ("float", 1.5),
        ("pendulum_months", _dur(months=2, hours=1)),
        ("timedelta", _dur("timedelta", days=1)),
        ("none", None),
        ("bool", True),
        ("list", [1, "hour"]),
        ("iso", "PT1H30M"),
        ("iso_years", "P1Y2M3D"),
    )
    for label, entry in durations:
        transform.call(label, ctx, entry)
    serialize = dtu_target._case(
        "timewindow/serialize_duration",
        serialize_duration,
        "The serializer of duration: PT0S without seconds, else str() of the value.",
    )
    for label, value in (
        ("zero", _dur("pydantic")),
        ("zero_timedelta", _dur("timedelta")),
        ("zero_months", _dur(months=1)),
        ("hours", _dur("pydantic", hours=2)),
        ("mixed", _dur(days=1, hours=2, minutes=3, seconds=4, microseconds=5)),
        ("negative", _dur("timedelta", seconds=-1)),
        ("timedelta", _dur("timedelta", days=2, seconds=7)),
        (
            "interval",
            {
                "kind": "interval",
                "start": _dt((2024, 1, 1, 0, 0, 0), BERLIN),
                "end": _dt((2024, 1, 2, 6, 0, 0, 5), BERLIN),
            },
        ),
        (
            "interval_dates",
            {"kind": "interval", "start": _date((2024, 1, 1)), "end": _date((2024, 2, 1))},
        ),
    ):
        serialize.call(label, ctx, value)
    validate = dtu_target._case(
        "timewindow/validate_day_of_week_with_locale",
        validate_day_of_week_with_locale,
        "The model validator on windows built without validation: ints, names in the process"
        " locale and in Babel's locales, the errors it raises itself.",
    )
    for label, day, locale, names in (
        ("none", None, None, None),
        ("int", 4, None, None),
        ("int_out_of_range", 7, "de", None),
        ("english", "Tuesday", None, None),
        ("english_lower", "tuesday", "xx", None),
        ("german", "Dienstag", "de", None),
        ("german_lower_locale", "dienstag", "de_DE", None),
        ("german_austria", "Montag", "de_AT", None),
        ("unknown", "Funday", None, None),
        ("unknown_locale", "Funday", "de", None),
        ("babel_unknown", "lundi", "zz", None),
        ("babel_not_letters", "lundi", "f1", None),
        ("babel_bad_identifier", "lundi", "fr_FR_x_y_z_q", None),
        ("babel_empty", "lundi", "", None),
        ("greek", "Δευτέρα", "el", None),
        ("greek_upper", "ΔΕΥΤΈΡΑ", "el", None),
        ("turkish", "Pazartesi", "tr", None),
        ("process", "lunedì", None, ["lunedì", "a", "b", "c", "d", "e", "f"]),
        ("process_last_duplicate", "a", None, ["a", "b", "a", "c", "d", "e", "a"]),
        ("babel_alias", "lundi", "fr_FX", None),
        ("babel_script", "понедељак", "sr_Cyrl", None),
        ("babel_latin", "ponedeljak", "sr_Latn_RS", None),
        ("babel_basename", "Montag", "en@x/de", None),
        ("babel_posix", "Monday", "POSIX", None),
        ("babel_und", "Montag", "und_AT", None),
    ):
        validate.call(label, ctx, day, locale, names)
    return [naive, transform, serialize, validate]


def _locale_identifiers() -> list[str]:
    folder = Path(localedata._dirname)
    stems = sorted(path.stem for path in folder.glob("*.dat"))
    variants = [
        "C",
        "POSIX",
        "c.UTF-8",
        "en_US.UTF-8",
        "de_DE@euro",
        "de.UTF-8@euro",
        "DE",
        "de-DE",
        "de ",
        " de",
        "x",
        "xx",
        "de_US",
        "zh_TW",
        "zh_HK",
        "zh_CN",
        "zh_SG",
        "zh_MO",
        "zh_Hant",
        "zh_Hans_TW",
        "und",
        "und_AT",
        "und_Cyrl",
        "und_Latn_RS",
        "sr_RS",
        "sr_ME",
        "az_AZ",
        "uz_UZ",
        "pa_PK",
        "iw",
        "in",
        "no",
        "nb_NO",
        "sh",
        "tl",
        "mo",
        "fr_FX",
        "en_UK",
        "en_GB_oed",
        "de_DE_1901",
        "sl_ROZAJ",
        "es_419",
        "ar_001",
        "1234",
        "de_",
        "_DE",
        "de__DE",
        "de_DE_",
        "de_Latn_DE_POSIX",
        "en_Zzzz_ZZ",
        "en_ZZ",
        "en_Zzzz",
        "zz_ZZ",
        "ca_ES_VALENCIA",
        "ca_ES_valencia",
        "en@x/de",
        "de/../fr",
        "root",
        "ROOT",
        "en_US_POSIX",
        "ja_JP_TRADITIONAL",
        "de_at",
        "pt_br",
        "sr_latn_rs",
        "zh_hant_tw",
        "es_419_x",
        "de_DE_1901_x",
        "é",
        "deu",
        "ger",
        # Babel accepts these through normalize_locale (strip().lower() equals a file name)
        # and then opens the file of the identifier, which does not exist.
        "en_US_POSIX\t",
        "en_US_POSIX\u00a0",
        "en_US_POSIX\n",
        "en_US_POSIX @x",
        "en_US_POSIX .UTF-8",
        "EN_us_posix ",
        "en_US_POSIX  ",
    ]
    return stems + variants + [f"{stem} " for stem in stems]


def _day_names_case() -> Case:
    case = dtu_target._case(
        "timewindow/day_names",
        day_names,
        "babel.dates.get_day_names('wide', locale) of every locale file of Babel and of"
        " malformed, aliased and likely-subtag identifiers: the 7 names or the exception.",
    )
    case.sweep("locales", ("locale",), _ctx(), _locale_identifiers())
    return case


def _window_cases() -> list[Case]:
    cases = []
    ctx = _ctx()
    methods = {
        "_window_start_end": lambda ref, dur: [ref],
        "_matches_start_date": lambda ref, dur: [ref],
        "contains": lambda ref, dur: [ref, dur],
        "earliest_start_time": lambda ref, dur: [dur, ref],
        "latest_start_time": lambda ref, dur: [dur, ref],
        "can_fit_duration": lambda ref, dur: [dur, ref],
        "available_duration": lambda ref, dur: [ref],
    }
    for method, make_args in methods.items():
        name = method.lstrip("_")
        case = dtu_target._case(
            f"timewindow/window_method_{name}",
            window_method,
            f"TimeWindow.{method} of every window of WINDOWS on reference date-times of"
            " several zones, classes and DST days.",
        )
        takes_duration = method in (
            "contains",
            "earliest_start_time",
            "latest_start_time",
            "can_fit_duration",
        )
        durations = DURATIONS if takes_duration else [None]
        for w, (window_name, window) in enumerate(WINDOWS.items()):
            for r, ref in enumerate(REFERENCE_DATES):
                for d, dur in enumerate(durations):
                    if takes_duration and (r + w) % len(durations) != d:
                        continue
                    label = f"{window_name}/{r}/{d}"
                    case.call(label, ctx, window, method, make_args(ref, dur))
        if method in ("earliest_start_time", "latest_start_time", "available_duration"):
            # The clock as reference date (pendulum.today() of the local zone).
            for window_name in ("daily", "midnight", "date_spring", "weekday"):
                for local, now in (
                    ("Europe/Berlin", 1_711_846_800_000_000),
                    ("America/New_York", 1_718_446_830_123_456),
                ):
                    args = [DURATIONS[0]] if method != "available_duration" else []
                    case.call(
                        f"{window_name}/today/{local}",
                        _ctx(local, now),
                        WINDOWS[window_name],
                        method,
                        args,
                    )
        if method == "contains":
            # America/Nuuk skips 23:00-24:00 on 2024-03-30: a window of one day from the
            # nonexistent 23:30 starts at 00:30 the next day and reaches into the day after,
            # where only the look-back of ceil(duration) + 1 days finds it.
            shifted = {
                "start_time": _time((23, 30)),
                "duration": _dur(days=1),
                "date": _date((2024, 3, 30)),
            }
            for minute in (0, 15, 29, 30, 45):
                for d, dur in enumerate((None, _dur(minutes=10))):
                    case.call(
                        f"shifted/{minute}/{d}",
                        ctx,
                        shifted,
                        method,
                        [_dt((2024, 4, 1, 0, minute, 0), _tz("America/Nuuk")), dur],
                    )
        if method in ("_matches_start_date", "contains", "earliest_start_time"):
            # Date, weekday and month together, agreeing and conflicting, on 2025-11-02 (a
            # Sunday, weekday 6, and the end of DST in Toronto).
            toronto = _tz("America/Toronto")
            for label, restriction in RESTRICTIONS.items():
                window = {"start_time": _time((0, 0)), "end_time": _time((0, 0)), **restriction}
                for hour in (0, 12):
                    ref = _dt((2025, 11, 2, hour), toronto)
                    case.call(
                        f"restricted/{label}/{hour}",
                        ctx,
                        window,
                        method,
                        make_args(ref, DURATIONS[0]),
                    )
        cases.append(case)
    return cases


SUNDAY = _date((2025, 11, 2))
RESTRICTIONS: dict[str, dict[str, Any]] = {
    "date_weekday_month_conflict": {"date": SUNDAY, "month": 11, "day_of_week": 3},
    "date_weekday_month_agree": {"date": SUNDAY, "month": 11, "day_of_week": 6},
    "date_weekday_conflict": {"date": SUNDAY, "day_of_week": 3},
    "date_weekday_agree": {"date": SUNDAY, "day_of_week": 6},
    "date_month_conflict": {"date": SUNDAY, "month": 10},
    "weekday_month_conflict": {"day_of_week": 6, "month": 10},
    "weekday_month_agree": {"day_of_week": 6, "month": 11},
    "other_date_weekday_agree": {"date": _date((2025, 11, 9)), "day_of_week": 6},
}


def _contains_sweep_case() -> Case:
    case = dtu_target._case(
        "timewindow/contains_sweep",
        contains_sweep,
        "TimeWindow.contains of each 7.5 minutes over DST days of Berlin and New York and of"
        " Lord Howe's 30-minute shift, with and without a duration.",
    )
    spans = (
        ("Europe/Berlin", (2024, 3, 30), 3),
        ("Europe/Berlin", (2024, 10, 26), 3),
        ("America/New_York", (2024, 3, 9), 3),
        ("Australia/Lord_Howe", (2024, 4, 6), 2),
    )
    names = (
        "daily",
        "midnight",
        "end_next_day",
        "nonexistent_start",
        "date_spring",
        "date_fall",
        "multi_day",
        "end_equals_start",
        "fractional",
    )
    windows = [WINDOWS[name] for name in names]
    for zone, (y, m, d), days in spans:
        first = pendulum.datetime(y, m, d, tz=pendulum.timezone(zone))
        stamps = [first.add(seconds=450 * i) for i in range(days * 192)]
        wall = np.array(
            [
                [t.year, t.month, t.day, t.hour, t.minute, t.second, t.microsecond, t.fold]
                for t in stamps
            ],
            dtype=np.int64,
        )
        for k, dur in enumerate((None, _dur(minutes=45))):
            case.sweep(f"{zone}/{y}-{m}-{d}/{k}", ("wall",), _ctx(), windows, zone, wall, dur)
    return case


SEQUENCE_WINDOWS = {
    "empty": [],
    "three": [WINDOWS["daily"], WINDOWS["midnight"], WINDOWS["end_after_duration"]],
    "restricted": [
        WINDOWS["weekday"],
        WINDOWS["date_spring"],
        WINDOWS["month"],
        WINDOWS["zero"],
        WINDOWS["end_next_day"],
    ],
    "equal_starts": [
        WINDOWS["daily"],
        {"start_time": _time((8, 0)), "duration": _dur(hours=5)},
        WINDOWS["zero"],
        {"start_time": _time((8, 0)), "duration": _dur(minutes=1)},
        WINDOWS["date_fall"],
    ],
}


def _value_windows(values: list[Any]) -> list[dict[str, Any]]:
    shapes: list[dict[str, Any]] = [
        {"start_time": _time((0, 0)), "duration": _dur(hours=6)},
        {"start_time": _time((4, 0)), "duration": _dur(hours=4)},
        {"start_time": _time((12, 0)), "end_time": _time((13, 30))},
        {"start_time": _time((22, 30)), "duration": _dur(hours=3)},
        {"start_time": _time((2, 15)), "duration": _dur(minutes=50), "date": _date((2024, 3, 31))},
        {"start_time": _time((18, 0)), "duration": _dur(hours=1), "day_of_week": 6},
    ]
    return [{**shape, "value": value} for shape, value in zip(shapes, values)]


VALUE_WINDOWS = {
    "values": _value_windows([1.0, 2.5, 0.0, 3.0, 4.0, 5.0]),
    "none_values": _value_windows([None, 2.0, -0.0, None, 7.0, None]),
    # Not exact in binary: a float32 round trip or a decimal shortcut changes their bits.
    "decimals": _value_windows([2.1, 0.1, 1 / 3, 0.7, 3.3e-7, 1e300]),
}

CYCLE_WINDOWS = {
    "cycles": _value_windows([0.0, 1.0, 2.0, 1.7, 0.5, 2.0]),
    "sparse": _value_windows([3.0, None, 7.9, 3.0, None, 12.0]),
    "single": _value_windows([1.0]),
    "infinite": _value_windows([1.0, float("inf")]),
    "big": _value_windows([1e19, 2.0, 1e20, 2.0**63, 9.2e18]),
}

GRIDS = [
    # (start, end, interval)
    (_dt((2024, 6, 15, 0, 0, 0), BERLIN), _dt((2024, 6, 16, 0, 0, 0), BERLIN), _dur(minutes=15)),
    (_dt((2024, 3, 30, 22, 7, 0), BERLIN), _dt((2024, 3, 31, 6, 0, 0), BERLIN), _dur(minutes=15)),
    (_dt((2024, 10, 27, 0, 0, 0), BERLIN), _dt((2024, 10, 27, 5, 0, 0), BERLIN), _dur(hours=1)),
    (_dt((2024, 6, 15, 3, 3, 3, 3), UTC), _dt((2024, 6, 15, 23, 0, 0), UTC), _dur(minutes=7)),
    (_dt((2024, 6, 15, 12, 0, 0), None), _dt((2024, 6, 15, 18, 0, 0), None), _dur(minutes=45)),
    (
        _dt((2024, 6, 15, 12, 0, 0), BERLIN),
        _dt((2024, 6, 15, 12, 0, 0), BERLIN),
        _dur(minutes=15),
    ),
    (_dt((2024, 6, 15, 12, 0, 0), BERLIN), _dt((2024, 6, 15, 6, 0, 0), BERLIN), _dur(hours=1)),
    (_dt((2024, 6, 15, 12, 0, 0), BERLIN), _dt((2024, 6, 15, 12, 0, 0), BERLIN), _dur("timedelta")),
    (
        _dt((2024, 6, 15, 10, 0, 0), None, "stdlib"),
        _dt((2024, 6, 15, 12, 0, 0), None, "stdlib"),
        _dur(minutes=30),
    ),
    (_dt((2024, 6, 15, 0, 0, 0), BERLIN), _dt((2024, 6, 17, 0, 0, 0), BERLIN), _dur(hours=7)),
    (_dt((2024, 6, 15, 0, 0, 0), BERLIN), _dt((2024, 6, 15, 3, 0, 0), BERLIN), _dur(seconds=0.4)),
    # The floor reads the microseconds: 07:59:30 and two steps, not 07:59:30.999999 and one.
    (
        _dt((2024, 6, 15, 7, 59, 59, 999999), BERLIN),
        _dt((2024, 6, 15, 8, 0, 0, 500000), BERLIN),
        _dur(seconds=30),
    ),
    # A negative interval walks back until the date-times leave year 1.
    (_dt((1, 1, 3, 0, 0, 0), None), _dt((1, 1, 5, 0, 0, 0), None), _dur(hours=-1)),
    (_dt((1, 1, 2, 12, 0, 0), UTC), _dt((1, 1, 3, 0, 0, 0), UTC), _dur(minutes=-30)),
    (_dt((9999, 12, 31, 20, 0, 0), UTC), _dt((9999, 12, 31, 23, 59, 59), UTC), _dur(hours=1)),
]


def _to_array_sweep_case() -> Case:
    case = dtu_target._case(
        "timewindow/to_array_sweep",
        to_array_sweep,
        "ValueTimeWindowSequence.to_array over two Berlin days at 15 minutes, the shapes of"
        " _value_windows with seeded values of full mantissas.",
    )
    rng = np.random.default_rng(20261212)
    shape = (32, 6)
    values = rng.random(shape) * 10.0 ** rng.integers(-3, 4, shape)
    shapes = [
        {key: field for key, field in window.items() if key != "value"}
        for window in _value_windows([0.0] * 6)
    ]
    # One zone descriptor each: a shared one would be an alias of the two arguments.
    grid = (
        _dt((2024, 3, 30, 0, 0, 0), _tz("Europe/Berlin")),
        _dt((2024, 4, 1, 0, 0, 0), _tz("Europe/Berlin")),
        _dur(minutes=15),
    )
    for dropna in (False, True):
        case.sweep(f"berlin/{dropna}", ("values",), _ctx(), shapes, values, *grid, dropna)
    return case


def _to_series_case() -> Case:
    case = dtu_target._case(
        "timewindow/to_series",
        to_series,
        "TimeWindowSequence.to_series and ValueTimeWindowSequence.to_series over the grids of"
        " to_array: the timestamps and values the methods build the Series from, and the"
        " Series pandas builds.",
    )
    ctx = _ctx()
    for g, (start, end, interval) in enumerate(GRIDS):
        for align in (True, False):
            for seq_name, windows in SEQUENCE_WINDOWS.items():
                case.call(f"{seq_name}/{g}/{align}", ctx, "TimeWindowSequence", windows,
                          [start, end, interval, True, "context", align])  # fmt: skip
        for seq_name, windows in VALUE_WINDOWS.items():
            for dropna in (True, False):
                case.call(f"value/{seq_name}/{g}/{dropna}", ctx, "ValueTimeWindowSequence",
                          windows, [start, end, interval, dropna, "context", True])  # fmt: skip
    for sequence, windows in (
        ("TimeWindowSequence", SEQUENCE_WINDOWS["three"]),
        ("ValueTimeWindowSequence", next(iter(VALUE_WINDOWS.values()))),
    ):
        case.call(f"{sequence}/boundary", ctx, sequence, windows,
                  [*GRIDS[0], True, "exact", True])  # fmt: skip
    return case


def _sequence_cases() -> list[Case]:
    ctx = _ctx()
    cases: dict[str, Case] = {}

    def call(
        method: str,
        label: str,
        sequence: str,
        windows: Any,
        args: list[Any],
        clock: Optional[dict[str, Any]] = None,
    ) -> None:
        name = {"__len__": "len", "__getitem__": "getitem", "__iter__": "iter"}.get(method, method)
        if name not in cases:
            cases[name] = dtu_target._case(
                f"timewindow/sequence_method_{name}",
                sequence_method,
                f"The sequences' {method} on sequences of the windows of WINDOWS, value"
                " windows and cycle windows.",
            )
        cases[name].call(label, clock or ctx, sequence, windows, method, args)

    refs = [REFERENCE_DATES[i] for i in (0, 1, 3, 5, 7, 10, 12)]
    for seq_name, windows in SEQUENCE_WINDOWS.items():
        for r, ref in enumerate(refs):
            for d, dur in enumerate(DURATIONS[:3]):
                if (r + d) % 3 == 2:
                    continue
                label = f"{seq_name}/{r}/{d}"
                call("contains", label, "TimeWindowSequence", windows, [ref, dur])
                call("earliest_start_time", label, "TimeWindowSequence", windows, [dur, ref])
                call("latest_start_time", label, "TimeWindowSequence", windows, [dur, ref])
                call("can_fit_duration", label, "TimeWindowSequence", windows, [dur, ref])
                call("find_windows_for_duration", label, "TimeWindowSequence", windows, [dur, ref])
                call(
                    "get_all_possible_start_times", label, "TimeWindowSequence", windows, [dur, ref]
                )
            label = f"{seq_name}/{r}"
            call("available_duration", label, "TimeWindowSequence", windows, [ref])
            call("get_applicable_windows", label, "TimeWindowSequence", windows, [ref])
            call("sort_windows_by_start_time", label, "TimeWindowSequence", windows, [ref])
        for local, now in (
            ("Europe/Berlin", 1_711_846_800_000_000),
            ("UTC", 1_718_446_830_123_456),
        ):
            label = f"{seq_name}/today/{local}"
            clock = _ctx(local, now)
            for method, args in (
                ("earliest_start_time", [DURATIONS[0]]),
                ("latest_start_time", [DURATIONS[0]]),
                ("available_duration", []),
                ("can_fit_duration", [DURATIONS[0]]),
                ("sort_windows_by_start_time", []),
            ):
                call(method, label, "TimeWindowSequence", windows, args, clock)
        for g, (start, end, interval) in enumerate(GRIDS):
            for align in (True, False):
                call(
                    "to_array",
                    f"{seq_name}/{g}/{align}",
                    "TimeWindowSequence",
                    windows,
                    [start, end, interval, True, "context", align],
                )
        call("__len__", seq_name, "TimeWindowSequence", windows, [])
        call("__iter__", seq_name, "TimeWindowSequence", windows, [])
        for index in (0, 1, -1, -2, 7, -8):
            call("__getitem__", f"{seq_name}/{index}", "TimeWindowSequence", windows, [index])
            call("remove_window", f"{seq_name}/{index}", "TimeWindowSequence", windows, [index])
        call("clear_windows", seq_name, "TimeWindowSequence", windows, [])
        call("add_window", seq_name, "TimeWindowSequence", windows, [WINDOWS["weekday"]])
    start, end, interval = GRIDS[0]
    call(
        "to_array",
        "boundary",
        "TimeWindowSequence",
        SEQUENCE_WINDOWS["three"],
        [start, end, interval, True, "exact", True],
    )
    call(
        "to_array",
        "stdlib_aligned",
        "TimeWindowSequence",
        SEQUENCE_WINDOWS["three"],
        [
            _dt((2024, 6, 15, 10, 7, 0), None, "stdlib"),
            _dt((2024, 6, 15, 12, 0, 0), None, "stdlib"),
            _dur(minutes=30),
            True,
            "context",
            True,
        ],
    )
    # Equal windows are distinct objects: iteration gives each in its place.
    duplicates = [WINDOWS["daily"], WINDOWS["midnight"], WINDOWS["daily"], WINDOWS["daily"]]
    call("__iter__", "duplicates", "TimeWindowSequence", duplicates, [])
    call(
        "sort_windows_by_start_time",
        "mixed_naive_aware",
        "TimeWindowSequence",
        SEQUENCE_WINDOWS["three"],
        [_dt((2024, 6, 15, 10, 0, 0), None, "stdlib")],
    )
    for seq_name, windows in VALUE_WINDOWS.items():
        for g, (start, end, interval) in enumerate(GRIDS):
            for dropna in (True, False):
                call(
                    "to_array",
                    f"value/{seq_name}/{g}/{dropna}",
                    "ValueTimeWindowSequence",
                    windows,
                    [start, end, interval, dropna, "context", True],
                )
        for r, ref in enumerate(REFERENCE_DATES):
            call(
                "get_value_for_datetime",
                f"{seq_name}/{r}",
                "ValueTimeWindowSequence",
                windows,
                [ref],
            )
        call(
            "to_array",
            f"value/{seq_name}/boundary",
            "ValueTimeWindowSequence",
            windows,
            [GRIDS[0][0], GRIDS[0][1], GRIDS[0][2], True, "", True],
        )
    for seq_name, windows in CYCLE_WINDOWS.items():
        call("num_cycles", seq_name, "CycleTimeWindowSequence", windows, [])
        call("cycle_indices", seq_name, "CycleTimeWindowSequence", windows, [])
        for position in (0, 1, 2, 3, -1):
            call(
                "cycle_windows",
                f"{seq_name}/{position}",
                "CycleTimeWindowSequence",
                windows,
                [position],
            )
        for g, (start, end, interval) in enumerate(GRIDS):
            if g in (1, 4, 9) and seq_name not in ("cycles", "big"):
                continue
            call(
                "cycles_to_matrix",
                f"{seq_name}/{g}",
                "CycleTimeWindowSequence",
                windows,
                [start, end, interval],
            )
            for cycle in (0, 1, 3, -1) if g % 3 == 0 else (2,):
                call(
                    "cycle_to_array",
                    f"{seq_name}/{g}/{cycle}",
                    "CycleTimeWindowSequence",
                    windows,
                    [cycle, start, end, interval, True, "context", g % 2 == 0],
                )
    _mixed_class_grid_calls(call)
    _cycle_boundary_calls(call)
    return list(cases.values())


def _cycle_boundary_calls(call: Callable[..., None]) -> None:
    """``cycle_to_array`` with boundaries other than "context", and a refused broadcast.

    ``cycle_to_array`` passes "context" to ``to_array`` whatever its own boundary is. A
    naive range of 33 µs at 11 µs is ``ceil(3.0000000000000004)`` = 4 steps for
    ``cycles_to_matrix`` but 3 values per row, which numpy refuses to assign.
    """
    tiny = [
        _dt((2024, 1, 1, 0, 0, 0), None),
        _dt((2024, 1, 1, 0, 0, 0, 17), None),
        _dur(microseconds=11),
    ]
    for label, boundary in (("x_newline", "x\n"), ("exact", "exact"), ("empty", "")):
        call(
            "cycle_to_array",
            f"boundary/{label}/empty",
            "CycleTimeWindowSequence",
            [],
            [0, *tiny, True, boundary, False],
        )
        call(
            "cycle_to_array",
            f"boundary/{label}/cycles",
            "CycleTimeWindowSequence",
            CYCLE_WINDOWS["cycles"],
            [1, *GRIDS[0], False, boundary, True],
        )
    daily = {"start_time": _time((0, 0)), "end_time": _time((0, 0)), "value": 0.0}
    call(
        "cycles_to_matrix",
        "broadcast/naive_33us",
        "CycleTimeWindowSequence",
        [daily],
        [
            _dt((2024, 1, 1, 0, 0, 0), None),
            _dt((2024, 1, 1, 0, 0, 0, 33), None),
            _dur(microseconds=11),
        ],
    )


def _mixed_class_grid_calls(call: Callable[..., None]) -> None:
    """Grids from a pendulum start to a pydantic-extra-types end across a skipped time.

    ``end - current`` converts a plain pendulum ``current`` with ``end.instance``, which
    moves a nonexistent time backward at fold 0 and forward at fold 1: the grid gets
    other lengths than with two pendulum values, and ``cycles_to_matrix`` broadcasts or
    refuses its rows.
    """
    kiritimati = _tz("Pacific/Kiritimati")
    windows_249 = [
        {
            "start_time": _time((12, 30, 59, 0), "stdlib", kiritimati),
            "end_time": _time((12, 30, 59, 0), "stdlib", kiritimati),
            "duration": "P1DT1S",
            "month": 1,
            "date": None,
            "day_of_week": 0,
            "value": None,
        },
        {
            "start_time": _time((12, 0, 0, 696314), "eos", kiritimati),
            "end_time": None,
            "duration": "P1M",
            "month": None,
            "date": _date((2024, 2, 29)),
            "day_of_week": None,
            "value": 2.0**63,
        },
    ]
    grid_249 = [
        _dt((1994, 12, 31, 22, 59, 59, 0), kiritimati, "pendulum", 1),
        _dt((1994, 12, 31, 1, 0, 59, 1), kiritimati, "pydantic", 0),
        _dur(seconds=900.001),
    ]
    clock = _ctx("Pacific/Kiritimati")
    for sequence in ("TimeWindowSequence", "ValueTimeWindowSequence"):
        call(
            "to_array",
            f"mixed/kiritimati/{sequence}",
            sequence,
            windows_249,
            [*grid_249, True, "context", False],
            clock,
        )
    call(
        "cycle_to_array",
        "mixed/kiritimati",
        "CycleTimeWindowSequence",
        windows_249,
        [1, *grid_249, True, "context", False],
        clock,
    )
    daily = {"start_time": _time((0, 0)), "end_time": _time((0, 0)), "value": 0.0}
    for fold in (0, 1):
        for minute in (15, 45):
            grid = [
                _dt((2024, 3, 31, 2, minute), BERLIN, "pendulum", fold),
                _dt((2024, 3, 31, 3, 45), BERLIN, "pydantic"),
                _dur(minutes=15),
            ]
            label = f"mixed/berlin/{minute}/{fold}"
            for sequence in ("TimeWindowSequence", "ValueTimeWindowSequence"):
                call(
                    "to_array", f"{label}/{sequence}", sequence, [], [*grid, True, "context", True]
                )
            call(
                "cycle_to_array",
                label,
                "CycleTimeWindowSequence",
                [daily],
                [0, *grid, True, "context", True],
            )
            call("cycles_to_matrix", label, "CycleTimeWindowSequence", [daily], grid)


def _small_cases() -> list[Case]:
    save = Case("timewindow/config_save_mode", config_save_mode, "ConfigSaveMode(value).")
    for value in ("AUTOMATIC", "MANUAL", "automatic", "", "X"):
        save.call(value or "empty", value)
    scope = Case("timewindow/config_scope", config_scope, "ConfigScope(value).")
    for value in ("GENERAL", "OHMRAKEL42", "UNUSED", "general", "it's"):
        scope.call(value, value)
    addon = Case(
        "timewindow/is_home_assistant_addon",
        is_home_assistant_addon,
        "is_home_assistant_addon() of a process environment.",
    )
    env_cases = {
        "empty": {},
        "hassio": {"HASSIO_TOKEN": ""},
        "supervisor": {"SUPERVISOR_TOKEN": "x", "HOMEASSISTANT_VERSION": "2026.12.1"},
        "core": {"HOMEASSISTANT_CONFIG": "/config", "HOMEASSISTANT_VERSION": "2026.11"},
        "core_unknown": {"HOMEASSISTANT_CONFIG": ""},
        "other": {"HOME": "/root"},
    }
    for label, environ in env_cases.items():
        addon.call(label, environ)
    runtime = Case(
        "timewindow/runtime_environment",
        runtime_environment,
        "runtime_environment() of process environments, sys.version strings and a /.dockerenv.",
    )
    for label, environ in env_cases.items():
        for dockerenv in (False, True):
            runtime.call(f"{label}/{dockerenv}", environ, sys.version, dockerenv)
    for label, version in (
        ("tab", "3.13.1\t(main)"),
        ("leading", "  3.12.0 x"),
        ("unicode_space", " 3.11 rc"),
        ("only_space", " \t\n"),
        ("empty", ""),
        ("one_word", "PyPy"),
        ("separator", "3.10\x1c(x)"),
    ):
        runtime.call(f"version/{label}", {}, version, False)
    return [save, scope, addon, runtime]


@contextlib.contextmanager
def _quiet() -> Iterator[None]:
    """Without the debug messages of ``require_naive_time`` (logging is not ported)."""
    logger.disable("akkudoktoreos")
    try:
        yield
    finally:
        logger.enable("akkudoktoreos")


def record() -> list[Case]:
    """Record the cases of the time windows of ``configabc``."""
    dtu_target._check_versions()
    _check_versions()
    with dtu_target._bundled_zone_data(), dtu_target._frozen_clock(), _quiet():
        return [
            _constructor_case(),
            *_validator_cases(),
            _day_names_case(),
            *_window_cases(),
            _contains_sweep_case(),
            _to_array_sweep_case(),
            _to_series_case(),
            *_sequence_cases(),
            *_small_cases(),
        ]
