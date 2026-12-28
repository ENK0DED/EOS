"""Golden cases of ``akkudoktoreos.core.logging`` and ``akkudoktoreos.core.logabc``.

``read_file_log`` runs on a file written from bytes into a fresh temporary folder, with a
relative path. Its ``json.loads`` is the standard one, called through a shim that records
every line it gets and what it returns (or the exception it raised): the port
reads JSON through a seam (see ``rust/PORTING.md``, section eos-core), and its replay
answers from this table and checks that it asked for the same lines in the same order.
The wrapper returns the entries and the table, or the exception and the table; values the
codec cannot hold are stored in the forms of ``_storable``.

The lines loguru writes are recorded from a logger of its own (``Logger(Core(), ...)``,
not the global one) with a console sink of the default format, colourless and coloured, and
a ``serialize=True`` sink; a patcher sets every field of the record from data.

``logging_track_config`` and ``InterceptHandler.emit`` run with the module's ``logger``
(and for the first also ``pylogging``) replaced by recorders, so the cases hold what the
function asked loguru and the standard logging to do. Module globals and the environment
variable ``EOS_LOGGING__LEVEL`` are restored after each call.
"""

import contextlib
import io
import json
import logging
import os
import tempfile
from collections.abc import Iterator
from datetime import timedelta, timezone
from pathlib import Path
from types import SimpleNamespace
from typing import Any, Optional, Union

import numpy as np
from loguru import logger as global_logger
from loguru._datetime import datetime as loguru_datetime
from loguru._logger import Core, Logger
from loguru._recattrs import RecordFile, RecordProcess, RecordThread

from akkudoktoreos.core import logabc
from akkudoktoreos.core import logging as eoslog
from parity.case import Case

SEED = 20261213

_LOG_NAME = "log.json"
# A relative path of 4084 bytes: below PATH_MAX, but not with the temporary folder before it.
_LONG = "x/" * 2040 + "file"


# --------------------------------------------------------------------------- read_file_log


# A chain of one-element lists at least this deep is stored as its depth.
_NESTED_LISTS = 50


def _storable(value: Any) -> Any:
    r"""Return a copy of a ``json.loads`` value that a case can hold.

    A str with a lone surrogate (``"\ud800"`` in JSON), which the codec refuses, becomes
    ``{"code_points": [...]}``; a chain of one-element lists ending in ``[]`` at least
    ``_NESTED_LISTS`` deep (too deep for ``copy``, the codec and the loader, which recurse)
    becomes ``{"nested_lists": depth}``. The lines of the cases hold no dict with these
    keys.
    """
    if isinstance(value, str):
        if any(0xD800 <= ord(c) <= 0xDFFF for c in value):
            return {"code_points": [ord(c) for c in value]}
        return value
    if isinstance(value, list):
        depth, inner = 0, value
        while isinstance(inner, list) and len(inner) == 1:
            depth, inner = depth + 1, inner[0]
        if inner == [] and depth >= _NESTED_LISTS:
            return {"nested_lists": depth}
        return [_storable(item) for item in value]
    if isinstance(value, dict):
        return {key: _storable(item) for key, item in value.items()}
    return value


class _LoadsRecorder:
    """A stand-in for the module ``json`` whose ``loads`` records lines and outcomes."""

    JSONDecodeError = json.JSONDecodeError

    def __init__(self) -> None:
        self.table: list[list[Any]] = []

    def loads(self, data: Union[str, bytes]) -> Any:
        # Tail mode passes bytes, which json.loads decodes first: a line it cannot decode is
        # not in the table, because the port decodes before it asks for the JSON.
        line = data if isinstance(data, str) else data.decode(json.detect_encoding(data))
        try:
            value = json.loads(data)
        except json.JSONDecodeError as error:
            self.table.append([line, {"invalid": str(error)}])
            raise
        except Exception as error:  # RecursionError, which read_file_log lets escape
            self.table.append([line, {"raised": [type(error).__name__, str(error)]}])
            raise
        # A copy: the entries the function returns are not the values of the table.
        self.table.append([line, {"value": _storable(value)}])
        return value


@contextlib.contextmanager
def _in_folder() -> Iterator[str]:
    """Change into a new temporary folder; restore the folder and modes afterwards."""
    previous = os.getcwd()
    with tempfile.TemporaryDirectory(prefix="eos-parity-corelogging-") as folder:
        os.chdir(folder)
        try:
            yield folder
        finally:
            for dirpath, dirnames, _ in os.walk(folder):
                for name in dirnames:
                    with contextlib.suppress(OSError):
                        os.chmod(os.path.join(dirpath, name), 0o755)  # noqa: S103
            os.chdir(previous)


def read_file_log_file(
    content: Optional[bytes],
    layout: str,
    limit: int,
    level: Optional[str],
    contains: Optional[str],
    from_time: Optional[str],
    to_time: Optional[str],
    tail: bool,
    timezone: Optional[str],
) -> dict[str, Any]:
    """Call ``read_file_log`` on a log file of the given bytes.

    ``layout`` says where the file is: ``file`` (``log.json`` holds the bytes),
    ``missing`` (no file), ``dir`` (``log.json`` is a folder), ``unreadable`` (mode 0),
    ``locked`` (``d/log.json`` in a folder of mode 0), ``long`` (the relative path
    ``"x/" * 2040 + "file"`` of 4084 bytes, legal where the absolute one is too long),
    ``long missing`` (that path without its folders).
    """
    recorder = _LoadsRecorder()
    saved = eoslog.json
    with _in_folder():
        path = Path(_LOG_NAME)
        if layout == "dir":
            os.mkdir(_LOG_NAME)
        elif layout in ("file", "unreadable"):
            with open(_LOG_NAME, "wb") as file:
                file.write(content or b"")
            if layout == "unreadable":
                os.chmod(_LOG_NAME, 0)
        elif layout == "locked":
            os.mkdir("d")
            path = Path("d") / _LOG_NAME
            with open(path, "wb") as file:
                file.write(content or b"")
            os.chmod("d", 0)
        elif layout in ("long", "long missing"):
            path = Path(_LONG)
            if layout == "long":
                for depth in range(1, 2041):  # os.makedirs recurses once per folder
                    os.mkdir("x/" * (depth - 1) + "x")
                with open(_LONG, "wb") as file:
                    file.write(content or b"")
        eoslog.json = recorder  # type: ignore[assignment]
        try:
            entries = eoslog.read_file_log(
                path,
                limit=limit,
                level=level,
                contains=contains,
                from_time=from_time,
                to_time=to_time,
                tail=tail,
                timezone=timezone,
            )
        except Exception as error:  # the case holds every exception with the table
            return {"error": [type(error).__name__, str(error)], "loads": recorder.table}
        finally:
            eoslog.json = saved
    return {"entries": [_storable(entry) for entry in entries], "loads": recorder.table}


def read_file_log_wide_limit(content: bytes, limit: str, tail: bool) -> dict[str, Any]:
    """Call ``read_file_log`` with the limit ``int(limit)``, which may exceed 64 bits."""
    return read_file_log_file(content, "file", int(limit), None, None, None, None, tail, None)


def read_file_log_border(border: int, head: bytes, tail: bytes) -> dict[str, Any]:
    """Call ``read_file_log`` in text mode on a file whose byte ``border`` follows ``head``.

    The file is blank lines, then ``"`` and ``head`` up to the byte ``border``, then
    ``tail``: the blank lines keep the file small in the case (only the line of the
    sequence reaches ``json.loads``).
    """
    padding = b"\n" * (border - 1 - len(head))
    return read_file_log_file(
        padding + b'"' + head + tail, "file", 100, None, None, None, None, False, None
    )


# --------------------------------------------------------------------------- loguru lines


def _record_patch(record_data: dict[str, Any]) -> Any:
    """Return a patcher that sets the fields of a loguru record from data."""

    def patch(record: dict[str, Any]) -> None:
        year, month, day, hour, minute, second, microsecond, offset_us, zone = record_data["time"]
        tz = timezone(timedelta(microseconds=offset_us), zone)
        record["time"] = loguru_datetime(
            year, month, day, hour, minute, second, microsecond, tzinfo=tz
        )
        days, seconds, microseconds = record_data["elapsed"]
        record["elapsed"] = timedelta(days=days, seconds=seconds, microseconds=microseconds)
        record["name"] = record_data["name"]
        record["function"] = record_data["function"]
        record["line"] = record_data["line"]
        record["module"] = record_data["module"]
        record["file"] = RecordFile(*record_data["file"])
        record["process"] = RecordProcess(*record_data["process"])
        record["thread"] = RecordThread(*record_data["thread"])
        record["extra"].update(record_data["extra"])
        record["message"] = record_data["message"]
        record["template"] = record_data["template"]

    return patch


def loguru_lines(
    record_data: dict[str, Any], level: Union[str, int], sink_level: Union[str, int]
) -> dict[str, Any]:
    """Log one record and return what the console and the serializing sink wrote.

    ``console`` and ``coloured`` are the lines of the default format (colourless and
    coloured) of a sink of level ``sink_level``; ``serialized`` is ``json.loads`` of the
    line of the ``serialize=True`` sink (level 0) and ``serialized_text`` the line itself.
    """
    log = Logger(
        core=Core(),
        exception=None,
        depth=0,
        record=False,
        lazy=False,
        colors=False,
        raw=False,
        capture=True,
        patchers=[],
        extra={},
    )
    plain, coloured, serial = io.StringIO(), io.StringIO(), io.StringIO()
    log.add(plain, colorize=False, level=sink_level, catch=False)
    log.add(coloured, colorize=True, level=sink_level, catch=False)
    log.add(serial, serialize=True, level=0, catch=False)
    log.patch(_record_patch(record_data)).log(level, record_data["message"])
    text = serial.getvalue()
    return {
        "console": plain.getvalue(),
        "coloured": coloured.getvalue(),
        "serialized": json.loads(text),
        "serialized_text": text,
    }


# --------------------------------------------------------------------------- track config


class _LoguruRecorder:
    """A stand-in for loguru's logger that records the calls of ``logging_track_config``."""

    def __init__(self, next_id: int, failing: list[int]) -> None:
        self.calls: list[list[Any]] = []
        self.next_id = next_id
        self.failing = failing

    def remove(self, handler_id: int) -> None:
        self.calls.append(["remove", handler_id])
        if handler_id in self.failing:
            raise ValueError(f"There is no existing handler with id {handler_id!r}")

    def add(self, sink: Any = None, **kwargs: Any) -> int:
        target = "stderr" if sink is eoslog.sys.stderr else str(sink)
        options = {key: str(value) for key, value in sorted(kwargs.items())}
        self.calls.append(["add", target, options, self.next_id])
        self.next_id += 1
        return self.next_id - 1

    def _message(self, kind: str, template: str, *args: Any, **kwargs: Any) -> None:
        text = template.format(*args) if args else template
        self.calls.append([kind, text, sorted(kwargs)])

    def debug(self, template: str, *args: Any, **kwargs: Any) -> None:
        self._message("debug", template, *args, **kwargs)

    def error(self, template: str, *args: Any, **kwargs: Any) -> None:
        self._message("error", template, *args, **kwargs)

    def info(self, template: str, *args: Any, **kwargs: Any) -> None:
        self._message("info", template, *args, **kwargs)


class _StdLogger:
    """A stand-in for a standard logger that records which attributes are set."""

    _name: str
    _calls: list[list[Any]]

    def __init__(self, name: str, calls: list[list[Any]]) -> None:
        object.__setattr__(self, "_name", name)
        object.__setattr__(self, "_calls", calls)

    def __setattr__(self, attribute: str, value: Any) -> None:
        shown = [type(v).__name__ for v in value] if isinstance(value, list) else value
        self._calls.append(["set", self._name, attribute, shown])


class _StdLoggingRecorder:
    """A stand-in for the module ``logging`` as ``logging_track_config`` uses it."""

    def __init__(self, calls: list[list[Any]]) -> None:
        self.calls = calls

    def basicConfig(self, **kwargs: Any) -> None:  # noqa: N802 - the name of the stdlib
        shown = {
            key: [type(v).__name__ for v in value] if isinstance(value, list) else value
            for key, value in sorted(kwargs.items())
        }
        self.calls.append(["basicConfig", shown])

    def getLogger(self, name: str) -> _StdLogger:  # noqa: N802 - the name of the stdlib
        return _StdLogger(name, self.calls)


@contextlib.contextmanager
def _env_level(value: Optional[str]) -> Iterator[None]:
    saved = os.environ.get("EOS_LOGGING__LEVEL")
    try:
        if value is None:
            os.environ.pop("EOS_LOGGING__LEVEL", None)
        else:
            os.environ["EOS_LOGGING__LEVEL"] = value
        yield
    finally:
        if saved is None:
            os.environ.pop("EOS_LOGGING__LEVEL", None)
        else:
            os.environ["EOS_LOGGING__LEVEL"] = saved


def logging_track_config_state(
    path: str,
    console_level: Optional[str],
    file_level: Optional[str],
    file_path: Optional[str],
    env_level: Optional[str],
    console_handler_id: Optional[int],
    file_handler_id: Optional[int],
    next_id: int,
    failing: list[int],
) -> dict[str, Any]:
    """Call ``logging_track_config`` on a settings namespace with recording loggers.

    Returns the calls to loguru and to the standard logging, the levels of the settings
    after it and the handler ids it left in the module globals.
    """
    recorder = _LoguruRecorder(next_id, failing)
    std = _StdLoggingRecorder(recorder.calls)
    settings = SimpleNamespace(
        console_level=console_level,
        file_level=file_level,
        file_path=None if file_path is None else Path(file_path),
    )
    config = SimpleNamespace(logging=settings)
    saved = (eoslog.logger, eoslog.pylogging, eoslog.console_handler_id, eoslog.file_handler_id)
    try:
        eoslog.logger = recorder  # type: ignore[assignment]
        eoslog.pylogging = std  # type: ignore[assignment]
        # The reference initializes both module attributes to bare None.
        vars(eoslog).update(console_handler_id=console_handler_id, file_handler_id=file_handler_id)
        with _env_level(env_level):
            try:
                eoslog.logging_track_config(config, path, None, None)
            except Exception as error:  # the case holds the exception with the calls
                raised: Optional[list[str]] = [type(error).__name__, str(error)]
            else:
                raised = None
        return {
            "calls": recorder.calls,
            "error": raised,
            "console_level": settings.console_level,
            "file_level": settings.file_level,
            "console_handler_id": eoslog.console_handler_id,
            "file_handler_id": eoslog.file_handler_id,
        }
    finally:
        (eoslog.logger, eoslog.pylogging, eoslog.console_handler_id, eoslog.file_handler_id) = saved


# --------------------------------------------------------------------------- InterceptHandler


class _InterceptRecorder:
    """A stand-in for loguru's logger as ``InterceptHandler.emit`` uses it.

    ``level`` is loguru's own (the levels of the global logger); ``bind``, ``opt`` and
    ``log`` are recorded.
    """

    def __init__(self, calls: list[list[Any]]) -> None:
        self.calls = calls

    def level(self, name: Any) -> Any:
        return global_logger.level(name)

    def bind(self, **kwargs: Any) -> "_InterceptRecorder":
        self.calls.append(["bind", dict(sorted(kwargs.items()))])
        return self

    def opt(self, depth: int = 0, exception: Any = None) -> "_InterceptRecorder":
        self.calls.append(["opt", depth, exception is not None and exception is not False])
        return self

    def log(self, level: str, message: str) -> None:
        self.calls.append(["log", level, message])


def intercept_emit(
    name: str, levelno: int, levelname: str, message: str, with_exception: bool, via_logger: bool
) -> dict[str, Any]:
    """Pass one standard logging record to ``InterceptHandler``.

    With ``via_logger`` the record goes through a standard logger (``Logger.log``, so the
    handler runs below the frames of the module ``logging``); else ``emit`` is called
    directly. Returns the calls to loguru, or the exception ``emit`` raised.
    """
    calls: list[list[Any]] = []
    saved = eoslog.logger
    handler = eoslog.InterceptHandler()
    exc_info: Any = None
    if with_exception:
        try:
            raise RuntimeError("boom")
        except RuntimeError as error:
            exc_info = (type(error), error, error.__traceback__)
    try:
        eoslog.logger = _InterceptRecorder(calls)  # type: ignore[assignment]
        if via_logger:
            std = logging.Logger(name, level=0)
            std.addHandler(handler)
            std.propagate = False
            if levelname != logging.getLevelName(levelno):
                return {"skipped": "the level name of a standard logger is its own"}
            if levelno <= 0:
                return {"skipped": "the standard logging drops level 0 before the handlers"}
            std.log(levelno, "%s", message, exc_info=exc_info)
        else:
            record = logging.LogRecord(name, levelno, __file__, 1, "%s", (message,), exc_info)
            record.levelname = levelname
            handler.emit(record)
    except Exception as error:  # the case holds the exception with the calls
        return {"calls": calls, "error": [type(error).__name__, str(error)]}
    finally:
        eoslog.logger = saved
    return {"calls": calls, "error": None}


def effective_console_level(console_level: Optional[str], env_level: Optional[str]) -> Any:
    """Call ``effective_console_level`` and return the level and the error it logged."""
    recorder = _LoguruRecorder(1, [])
    config = SimpleNamespace(logging=SimpleNamespace(console_level=console_level))
    saved = eoslog.logger
    try:
        eoslog.logger = recorder  # type: ignore[assignment]
        with _env_level(env_level):
            level = eoslog.effective_console_level(config)
    finally:
        eoslog.logger = saved
    return {"level": level, "error": recorder.calls[0][1] if recorder.calls else None}


def logging_levels() -> list[str]:
    """Return ``LOGGING_LEVELS`` of ``logabc``."""
    return list(logabc.LOGGING_LEVELS)


# --------------------------------------------------------------------------- cases


def _record(**changes: Any) -> dict[str, Any]:
    base: dict[str, Any] = {
        "time": [2026, 12, 13, 8, 5, 9, 123456, 3600 * 10**6, "CET"],
        "elapsed": [0, 3, 250000],
        "name": "akkudoktoreos.core.ems",
        "function": "run",
        "line": 42,
        "module": "ems",
        "file": ["ems.py", "/srv/eos/src/akkudoktoreos/core/ems.py"],
        "process": [4242, "MainProcess"],
        "thread": [140000000000001, "MainThread"],
        "extra": {},
        "message": "Energy management run done",
        "template": "Energy management run done",
    }
    base.update(changes)
    return base


def _loguru_cases() -> list[Case]:
    lines = Case(
        "core/logging/loguru_lines",
        loguru_lines,
        "The lines of loguru 0.8 (default format, colourless and coloured, and serialize=True) "
        "for records given as data: every level, int levels, sink levels, time zones with "
        "seconds and microseconds in the offset, names, messages with braces, markup, "
        "non-ASCII and control characters, extra values.",
    )
    for level in [
        "TRACE",
        "DEBUG",
        "INFO",
        "SUCCESS",
        "WARNING",
        "ERROR",
        "CRITICAL",
        0,
        7,
        15,
        99,
    ]:
        lines.call(f"level {level!r}", _record(), level, 0)
    lines.call("level -1", _record(), -1, 0)
    lines.call("level 'NOPE'", _record(), "NOPE", 0)
    lines.call("level 'info'", _record(), "info", 0)
    for sink in ["INFO", "WARNING", 21, 20, 0]:
        lines.call(f"INFO into a sink of level {sink!r}", _record(), "INFO", sink)
    zones = [
        [0, "UTC"], [-5 * 3600 * 10**6, "EST"], [(5 * 3600 + 30 * 60) * 10**6, "IST"],
        [(3600 + 30) * 10**6, "odd"], [-(3600 * 10**6 + 30_500_000), "odder"],
        [123, "micro"], [-(23 * 3600 + 59 * 60 + 59) * 10**6 - 999_999, "far"],
    ]  # fmt: skip
    for offset, zone in zones:
        lines.call(
            f"zone {zone}", _record(time=[2026, 3, 29, 1, 59, 59, 999999, offset, zone]), "INFO", 0
        )
    lines.call(
        "time without microseconds", _record(time=[2026, 1, 1, 0, 0, 0, 0, 0, "UTC"]), "INFO", 0
    )
    lines.call("year 1", _record(time=[1, 1, 1, 0, 0, 0, 5000, 0, "UTC"]), "INFO", 0)
    lines.call("year 9999", _record(time=[9999, 12, 31, 23, 59, 59, 999, 0, "UTC"]), "INFO", 0)
    for elapsed in [[0, 0, 0], [1, 86399, 999999], [-1, 0, 1], [10000, 5, 0], [0, 0, 1]]:
        lines.call(f"elapsed {elapsed}", _record(elapsed=elapsed), "INFO", 0)
    lines.call("name None", _record(name=None), "INFO", 0)
    messages = [
        "{braces} and {0}", "<red>markup</red> </level>", "Grüße, 東京 \U0001f600", "tab\tnew\nline\r",
        "ctrl \x00\x01\x1f\x7f", 'quote " backslash \\', "  \x85", "", "%s %d",
    ]  # fmt: skip
    for message in messages:
        lines.call(repr(message), _record(message=message, template=message), "WARNING", 0)
    lines.call("template differs", _record(template="Run {} done"), "INFO", 0)
    lines.call(
        "extra values",
        _record(extra={"request_id": "app", "n": 3, "x": 0.1, "flag": True, "none": None,
                       "ünï": "ç", "big": -(2**63)}),
        "INFO", 0,
    )  # fmt: skip
    lines.call(
        "wide names",
        _record(name="a" * 40, function="f" * 3, line=-1, module="", file=["", ""],
                process=[0, ""], thread=[-1, "Té"]),
        "ERROR", 0,
    )  # fmt: skip
    rng = np.random.default_rng(SEED)
    for index in range(6):
        offset = int(rng.integers(-86399, 86400)) * 10**6 + int(rng.integers(0, 10**6))
        when = [
            int(rng.integers(1970, 2100)), int(rng.integers(1, 13)), int(rng.integers(1, 29)),
            int(rng.integers(0, 24)), int(rng.integers(0, 60)), int(rng.integers(0, 60)),
            int(rng.integers(0, 10**6)), offset, f"Z{index}",
        ]  # fmt: skip
        elapsed = [
            int(rng.integers(0, 5)),
            int(rng.integers(0, 86400)),
            int(rng.integers(0, 10**6)),
        ]
        lines.call(
            f"random record {index}",
            _record(time=when, elapsed=elapsed, line=int(rng.integers(0, 10**6))),
            str(rng.choice(["DEBUG", "INFO", "WARNING", "ERROR"])),
            0,
        )
    return [lines]


def _loguru_line(record_data: dict[str, Any], level: str) -> bytes:
    """Return the serialized line loguru writes for a record (for log file contents)."""
    return loguru_lines(record_data, level, 0)["serialized_text"].encode("utf-8")


def _flat(level: str, message: str, time: Any) -> bytes:
    """Return a line with the top-level keys the filters of ``read_file_log`` look for."""
    entry: dict[str, Any] = {"level": {"name": level}, "message": message}
    if time is not None:
        entry["time"] = time
    return json.dumps(entry, ensure_ascii=False).encode("utf-8") + b"\n"


def _read_cases() -> list[Case]:
    read = Case(
        "core/logging/read_file_log_file",
        read_file_log_file,
        "read_file_log on files given as bytes: loguru's own lines, lines with top-level "
        "keys, non-dict JSON, blank and invalid lines, newline forms, invalid UTF-8 in both "
        "modes, every filter alone and together, the zone of the bounds, limits (0, "
        "negative), missing, folder and unreadable paths, invalid times, and the faults of "
        "the filters.",
    )
    loguru_file = b"".join(
        _loguru_line(_record(message=f"run {i}", template=f"run {i}"), level)
        for i, level in enumerate(["INFO", "DEBUG", "ERROR", "INFO", "WARNING"])
    )
    flat = b"".join(
        [
            _flat("INFO", "Started EOS", "2026-12-13T08:00:00+01:00"),
            _flat("DEBUG", "Fetched prices", "2026-12-13T09:30:00+01:00"),
            _flat("ERROR", "Inverter timeout", "2026-12-13 10:15:00"),
            _flat("INFO", "Plan ready ÄÖÜ", "2026-12-13T11:00:00Z"),
            _flat("WARNING", "Battery low", "not a time"),
            _flat("INFO", "no time", None),
            _flat("info", "lower-case level", "2026-12-13T12:00:00"),
            _flat("ERROR", "STRASSE", "2026-12-14"),
        ]
    )
    none: dict[str, Any] = {
        "level": None, "contains": None, "from_time": None, "to_time": None, "timezone": None,
    }  # fmt: skip

    def call(label: str, content: Optional[bytes], layout: str = "file", limit: int = 100,
             tail: bool = False, **filters: Any) -> None:  # fmt: skip
        args = {**none, **filters}
        read.call(label, content, layout, limit, args["level"], args["contains"],
                  args["from_time"], args["to_time"], tail, args["timezone"])  # fmt: skip

    for tail in [False, True]:
        mode = "tail" if tail else "text"
        call(f"{mode}: loguru lines", loguru_file, tail=tail)
        call(f"{mode}: loguru lines, level filter", loguru_file, tail=tail, level="INFO")
        call(f"{mode}: loguru lines, contains", loguru_file, tail=tail, contains="run")
        call(f"{mode}: loguru lines, limit", loguru_file, tail=tail, limit=2, contains="run")
        call(f"{mode}: loguru lines, from_time", loguru_file, tail=tail, from_time="2000-01-01")
        # 08:05:09.123456+01:00, in the form of the file sink.
        short = b'{"record": {"time": {"timestamp": 1797145509.123456}}}\n'
        for zone in [None, "", "UTC", "Europe/Berlin", "America/New_York", "No/Zone"]:
            for bound in ["2026-12-13T07:30", "2026-12-13T08:05:09", "2026-12-13T07:05:10Z"]:
                call(f"{mode}: from {bound} in {zone}", short, tail=tail, from_time=bound,
                     timezone=zone)  # fmt: skip
                call(f"{mode}: to {bound} in {zone}", short, tail=tail, to_time=bound,
                     timezone=zone)  # fmt: skip
        call(f"{mode}: flat lines", flat, tail=tail)
        call(f"{mode}: flat, level", flat, tail=tail, level="info")
        call(f"{mode}: flat, level ERROR", flat, tail=tail, level="Error")
        call(f"{mode}: flat, contains", flat, tail=tail, contains="ÄÖü")
        call(f"{mode}: flat, contains ß", flat, tail=tail, contains="straße")
        call(f"{mode}: flat, from", flat, tail=tail, from_time="2026-12-13T09:00:00+01:00")
        call(f"{mode}: flat, to", flat, tail=tail, to_time="2026-12-13T10:00:00Z")
        call(f"{mode}: flat, both", flat, tail=tail, from_time="2026-12-13T08:30:00+01:00",
             to_time="2026-12-13 12:00")  # fmt: skip
        call(f"{mode}: flat, all filters", flat, tail=tail, level="INFO", contains="e",
             from_time="2026-12-13", to_time="2026-12-14")  # fmt: skip
        for limit in [1, 2, 0, -1, 3]:
            call(f"{mode}: flat, limit {limit}", flat, tail=tail, limit=limit)
            call(f"{mode}: flat, limit {limit}, level", flat, tail=tail, limit=limit, level="INFO")
        call(f"{mode}: empty file", b"", tail=tail)
        call(f"{mode}: blank lines", b"\n\n  \n\t\x0c\n\x1c\n\xc2\x85\n", tail=tail)
        call(f"{mode}: no final newline", b'{"a": 1}\n{"b": 2}', tail=tail)
        call(f"{mode}: CRLF", b'{"a": 1}\r\n{"b": 2}\r\n\r\n', tail=tail)
        call(f"{mode}: CR only", b'{"a": 1}\r{"b": 2}\r', tail=tail)
        call(f"{mode}: invalid lines", b'{"a": 1\nnot json\n{"b": 2}\n[1,\n{"c": NaN}\n', tail=tail)
        call(f"{mode}: non-dict values", b'[1, 2]\n"text"\n5\nnull\ntrue\n{"x": 1}\n', tail=tail)
        call(f"{mode}: non-dict, level", b'{"x": 1}\n[1, 2]\n', tail=tail, level="INFO")
        call(f"{mode}: non-dict, contains", b'"text"\n', tail=tail, contains="t")
        call(f"{mode}: non-dict, time", b'[1]\n"s"\n5\n{"time": 5}\n{"time": null}\n',
             tail=tail, from_time="2000-01-01")  # fmt: skip
        call(f"{mode}: level not a dict", b'{"level": "INFO"}\n', tail=tail, level="INFO")
        call(f"{mode}: level without name", b'{"level": {}}\n{"level": {"name": 20}}\n',
             tail=tail, level="INFO")  # fmt: skip
        call(f"{mode}: message not a str", b'{"message": 5}\n', tail=tail, contains="5")
        call(f"{mode}: message dict, contains", b'{"message": {}}\n', tail=tail, contains="x")
        stamps = [5, 5.5, "5.5", " 7 ", "x", True, None, [5], {}, "1e400", 1e308]
        times = b"".join(
            json.dumps({"i": i, "record": {"time": {"timestamp": stamp}}}).encode() + b"\n"
            for i, stamp in enumerate(stamps)
        )
        call(f"{mode}: forms of the timestamp", times, tail=tail, from_time="1970-01-01T00:00:01")
        call(f"{mode}: forms of the timestamp, to", times, tail=tail, to_time="1970-01-02")
        call(f"{mode}: time a number", b'{"time": 5}\n{"time": 1e10}\n{"time": true}\n',
             tail=tail, to_time="2000-01-01")  # fmt: skip
        call(f"{mode}: no time is now", b'{"a": 1}\n{"time": null}\n{"time": [1]}\n', tail=tail,
             from_time="2000-01-01")  # fmt: skip
        call(f"{mode}: no time is now, to", b'{"a": 1}\n{"time": null}\n', tail=tail,
             to_time="2000-01-01")  # fmt: skip
        call(f"{mode}: duration as a bound", flat, tail=tail, from_time="P1D")
        call(f"{mode}: record no dict", b'{"record": 5}\n', tail=tail)
        call(f"{mode}: record without level", b'{"record": {}, "level": {"name": "INFO"}}\n',
             tail=tail, level="INFO")  # fmt: skip
        call(f"{mode}: naive and aware",b'{"time": "2026-01-01T00:00:00"}\n', tail=tail,
             from_time="2026-01-01T00:00:00+00:00")  # fmt: skip
        call(f"{mode}: unicode escapes", '{"message": "caf\\u00e9 \\ud83d\\ude00"}\n'.encode(),
             tail=tail, contains="CAFÉ")  # fmt: skip
        call(f"{mode}: duplicate keys", b'{"message": "a", "message": "b"}\n', tail=tail,
             contains="b")  # fmt: skip
        # A str with a lone surrogate: a level compares unequal, the other filters are
        # refused by the port (the replay checks the refusal).
        lone = b'{"message": "\\ud800x", "level": {"name": "\\udfff"}, "time": "\\ud800"}\n'
        call(f"{mode}: lone surrogate", lone, tail=tail)
        call(f"{mode}: lone surrogate, level", lone, tail=tail, level="INFO")
        call(f"{mode}: refused lone surrogate, contains", lone, tail=tail, contains="x")
        call(f"{mode}: lone surrogate, time", lone, tail=tail, from_time="2000-01-01")
        # Nested arrays: 2,000 levels decode; 12,000 raise RecursionError, which escapes.
        nested = b"[" * 2000 + b"]" * 2000 + b"\n"
        call(f"{mode}: 2000 nested arrays", nested, tail=tail)
        call(f"{mode}: 2000 nested arrays, level", nested, tail=tail, level="INFO")
        call(f"{mode}: 12000 nested arrays", b"[" * 12000 + b"]" * 12000, tail=tail)
        call(f"{mode}: BOM", b'\xef\xbb\xbf{"a": 1}\n{"b": 2}\n', tail=tail)
    # Tail mode: the newest `limit` matches, also across the blocks of 64 KiB.
    many = b"".join(b'{"i": %d}\n' % i for i in range(40))
    for limit in [1, 2, 7, 8, 9, 100]:
        call(f"tail: 40 lines, limit {limit}", many, tail=True, limit=limit)
        call(f"text: 40 lines, limit {limit}", many, limit=limit)
    call("tail: limit 1, the input ends inside a line", b'{"a":\n1}\n' + many[:50], tail=True,
         limit=1)  # fmt: skip
    last = b'{"i": 1, "m": "' + b"x" * 33000 + b'"}\n'
    call("tail: lines across blocks", many + last * 2, tail=True, limit=4)
    # UTF-8: text mode replaces invalid bytes, tail mode raises.
    bad = b'{"m": "a\xff"}\n{"m": "\xc3\xa9"}\n{"m": "\xe2\x82"}\n{"m": "\xed\xa0\x80"}\n'
    call("tail: invalid UTF-8 raises", bad, tail=True)
    call("tail: invalid UTF-8 before the matches", bad + many, tail=True, limit=3)
    call("text: invalid start byte", bad)
    call("text: invalid continuation", b'{"m": "\xe2\x28\xa1"}\n')
    call("text: truncated at the end", b'{"m": 1}\n\xf0\x9f\x98')
    call("text: surrogate bytes", b'{"m": "\xed\xa0\x80"}\n')
    pad = b'{"pad": "' + b"x" * 8180 + b'"}\n'
    for shift in [0, 1, 2, 3, 4, 5]:
        data = pad[: len(pad) - shift] + b"\n" + "€".encode() * 3 + b"\xff\n"
        call(f"text: error past the first chunk, shift {shift}", data)
        split = pad[: 8190 - shift] + "€".encode() + b"\xa0\n"
        call(f"text: sequence across the chunk border, shift {shift}", split)
    call("text: CR at the chunk border", b"x" * 8191 + b"\r\n" + b'{"a": 1}\n')
    # Paths and errors.
    call("missing file", None, "missing")
    call("missing file, invalid time", None, "missing", from_time="garbage")
    call("folder", None, "dir")
    call("folder, tail", None, "dir", tail=True)
    call("unreadable file", b"{}\n", "unreadable")
    call("unreadable file, tail", b"{}\n", "unreadable", tail=True)
    call("file in a locked folder", b"{}\n", "locked")
    call("long relative path", b'{"a": 1}\n', "long")
    call("long relative path, tail", b'{"a": 1}\n', "long", tail=True)
    call("long relative path, missing", None, "long missing")
    call("invalid from_time", flat, from_time="garbage")
    call("invalid to_time", flat, to_time="2026-13-01")
    call("empty filters are none", flat, level="", contains="", from_time="", to_time="",
         timezone="")  # fmt: skip
    wide = Case(
        "core/logging/read_file_log_wide_limit",
        read_file_log_wide_limit,
        "read_file_log with limits beyond 64 bits (given as decimal text), and the 64-bit "
        "extremes, in both modes.",
    )
    lines = b'{}\n{"a": 1}\n[2]\n\n{"b": 3}'
    for tail in [False, True]:
        mode = "tail" if tail else "text"
        for limit in [2**63, 2**64 + 5, 10**30, 2**63 - 1, -(2**63), -(2**63) - 1, -(10**30)]:
            wide.call(f"{mode}: limit {limit}", lines, str(limit), tail)
    return [read, wide, _border_case()]


def _border_case() -> Case:
    border = Case(
        "core/logging/read_file_log_border",
        read_file_log_border,
        "read_file_log in text mode with a UTF-8 sequence split by the border of a chunk of "
        "8192 bytes: every split of valid sequences of two, three and four "
        "bytes, of surrogates (ED A0 to ED BF stays open at a border that is not the end), of "
        "overlong and out-of-range ones and of bad continuations; and prefixes at the end of "
        "the file.",
    )
    sequences = [
        "c3a9", "e282ac", "e0a080", "ed9fbf", "ee8080", "f09f9880", "f48fbfbf", "f0908080",
        "eda080", "edbfbf", "edaf41", "e09f80", "f08f8080", "f4908080", "c080", "e228a1", "c328",
    ]  # fmt: skip
    for at in [8192]:
        for text in sequences:
            sequence = bytes.fromhex(text)
            for split in range(1, len(sequence)):
                border.call(
                    f"{at}: {text} split after {split}",
                    at,
                    sequence[:split],
                    sequence[split:] + b'"\n',
                )
        for text in ["eda0", "edbf", "e282", "f09f98", "c3", "e09f"]:
            border.call(f"{at}: {text} at the end of the file", at, bytes.fromhex(text), b"")
    return border


def _track_cases() -> list[Case]:
    track = Case(
        "core/logging/logging_track_config_state",
        logging_track_config_state,
        "logging_track_config with recording loggers: paths, levels from the settings and "
        "the environment, invalid levels (and the console level in the file message), "
        "handler ids (0 is no handler), failing removals, with and without file.",
    )
    track.call("console and file", "logging/console_level", "DEBUG", "INFO", "/var/log/eos.json",
               None, None, None, 1, [])  # fmt: skip
    track.call("path not logging", "general/data_folder", "INFO", "INFO", None, None, 1, 2, 3, [])
    track.call("path loggingfoo", "loggingfoo", "INFO", None, None, None, 1, 2, 3, [])
    track.call(
        "no levels, environment", "logging", None, None, "/l.json", "WARNING", None, None, 5, []
    )
    track.call(
        "no levels, no environment", "logging", None, None, "/l.json", None, None, None, 5, []
    )
    track.call("empty levels, environment", "logging", "", "", "/l.json", "ERROR", 3, 4, 5, [])
    track.call("invalid environment", "logging", None, None, "/l.json", "info", None, None, 5, [])
    track.call("invalid console level", "logging", "VERBOSE", "INFO", "/l.json", None, 1, 2, 3, [])
    track.call("invalid file level", "logging", "DEBUG", "SUCCESS", "/l.json", None, 1, 2, 3, [])
    track.call("both invalid", "logging", "x", "y", "/l.json", None, 1, 2, 3, [])
    track.call("no file path", "logging", "INFO", "INFO", None, None, 1, 2, 3, [])
    track.call("file path, no file level", "logging", "INFO", None, "/l.json", None, 1, 2, 3, [])
    track.call("handler ids 0", "logging", "INFO", "INFO", "/l.json", None, 0, 0, 7, [])
    track.call("failing removals", "logging", "INFO", "INFO", "/l.json", None, 4, 5, 6, [4, 5])
    track.call("failing console removal", "logging", "TRACE", "CRITICAL", "", None, 4, None, 6, [4])
    track.call(
        "relative file path", "logging/file_path", "INFO", "INFO", "logs/x", None, 1, 2, 3, []
    )

    intercept = Case(
        "core/logging/intercept_emit",
        intercept_emit,
        "InterceptHandler.emit for standard logging records, direct and through a standard "
        "logger: level names loguru knows and does not know, the matplotlib DEBUG skip, "
        "exceptions, the depth.",
    )
    for name, levelno, levelname in [
        ("app", 20, "INFO"), ("app", 10, "DEBUG"), ("app", 30, "WARNING"), ("app", 40, "ERROR"),
        ("app", 50, "CRITICAL"), ("app", 15, "Level 15"), ("app", 0, "NOTSET"), ("app", 5, "TRACE"),
        ("app", 25, "SUCCESS"), ("app", 20, "info"), ("matplotlib", 10, "DEBUG"),
        ("matplotlib.font", 5, "TRACE"), ("matplotlib", 20, "INFO"), ("matplotlibx", 9, "Level 9"),
        ("uvicorn.error", 40, "ERROR"), ("x", 30, "WARN"), ("urllib3.connectionpool", 10, "DEBUG"),
        ("urllib3", 20, "INFO"),
    ]:  # fmt: skip
        for via in [False, True]:
            intercept.call(f"{name} {levelno} {levelname} via logger {via}", name, levelno,
                           levelname, "a message %s", False, via)  # fmt: skip
    for name, levelno, levelname, request in [
        ("uvicorn.access", 20, "INFO", "GET /v1/health HTTP/1.1"),
        ("uvicorn.access", 20, "INFO", "GET /eosdash/footer HTTP/1.1"),
        ("uvicorn.access", 30, "WARNING", "GET /v1/health HTTP/1.1"),
        ("uvicorn.access", 20, "INFO", "GET /v1/health?x=1 HTTP/1.1"),
        ("uvicorn.access", 20, "INFO", "POST /v1/health HTTP/1.1"),
        ("uvicorn.access", 20, "INFO", "GET /v1/healthy HTTP/1.1"),
        ("uvicorn", 20, "INFO", "GET /v1/health HTTP/1.1"),
    ]:
        intercept.call(f"{name} {levelname} {request}", name, levelno, levelname,
                       f'127.0.0.1:5 - "{request}" 200', False, False)  # fmt: skip
    intercept.call("with exception", "app", 40, "ERROR", "failed", True, False)
    intercept.call("with exception via logger", "app", 40, "ERROR", "failed", True, True)

    levels = Case(
        "core/logging/logging_levels", logging_levels, "LOGGING_LEVELS of core/logabc.py."
    )
    levels.call("the levels")
    effective = Case(
        "core/logging/effective_console_level",
        effective_console_level,
        "effective_console_level: the configured level, the one of the environment, INFO.",
    )
    for console in [None, "", "DEBUG", "debug", "SUCCESS"]:
        for env in [None, "", "warning", "NONE", "none", "Error", "loud"]:
            effective.call(f"{console!r}, environment {env!r}", console, env)
    return [track, intercept, levels, effective]


def record() -> list[Case]:
    """Record the cases of ``akkudoktoreos.core.logging`` and ``logabc``."""
    return [*_loguru_cases(), *_read_cases(), *_track_cases()]
