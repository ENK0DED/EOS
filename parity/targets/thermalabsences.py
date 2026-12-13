"""Golden cases of ``thermal/thermalabsences.py`` and ``PresenceAbsence.resolve``.

``store`` runs a sequence of operations on one ``AbsenceStore`` in a new folder and records,
after each, its outcome (the encoded result or ``[class, message]`` of the exception), the
lines it logged with ``logger.error`` and the folder: each entry ``[kind, name, content]``
sorted by name, ``file`` with the bytes as Latin-1 text, ``dir`` with its entries (``None``
if it cannot be listed). The implicit inputs are arguments: the files of the folder
(``files``: ``[kind, name, content]``, ``dir`` with a mode, made before the store), the clock
(``clock``: ``[now_us, step_us]`` of ``_FrozenDatetime``, advancing at each read), the ids
(``uuids``: the hex texts ``uuid.uuid4()`` returns, in order) and the zone. Every text holds
the folder as ``<root>``.

``resolve`` calls ``PresenceAbsence.resolve`` of a validated or a ``model_construct``
instance.
"""

import datetime
import json
import os
import stat
import tempfile
import types
import uuid
import zoneinfo
from pathlib import Path
from typing import Any

import pendulum

from akkudoktoreos.prediction.presence import PresenceAbsence
from akkudoktoreos.thermal import thermalabsences as ta
from parity.case import Case
from parity.pydantictimecodec import decode, encode
from parity.targets.datetimeutil import _bundled_zone_data, _frozen_clock, _FrozenDatetime

MODELS: dict[str, Any] = {
    "AbsenceInput": ta.AbsenceInput,
    "AbsenceRecord": ta.AbsenceRecord,
    "PresenceAbsence": PresenceAbsence,
}
UTC = datetime.timezone.utc
BERLIN = zoneinfo.ZoneInfo("Europe/Berlin")
US = 1_000_000
# 2026-12-13T09:00:00Z, the clock of most calls.
NOW_US = int(datetime.datetime(2026, 12, 13, 9, tzinfo=UTC).timestamp()) * US


def _error(exc: BaseException) -> list[str]:
    return [type(exc).__name__, str(exc)]


def _decoded(data: dict[str, Any]) -> dict[str, Any]:
    return {key: decode(value, MODELS) for key, value in data.items()}


def resolve(fields: dict[str, Any], construct: bool, timezone_name: str) -> Any:
    """``PresenceAbsence(**fields).resolve(timezone_name)``, built by ``model_construct`` if ``construct``."""
    values = _decoded(fields)
    try:
        if construct:
            absence = PresenceAbsence.model_construct(**values)
        else:
            absence = PresenceAbsence.model_validate(values)
        return {"value": list(absence.resolve(timezone_name))}
    except Exception as exc:
        return {"error": _error(exc)}


# --------------------------------------------------------------------------- the store


def _make(root: str, files: list[list[Any]]) -> None:
    """Create the entries of ``files`` in ``root``, in order (folders first in the list)."""
    for kind, name, content in files:
        path = os.path.join(root, name)
        if kind == "file":
            with open(path, "wb") as handle:
                handle.write(content.encode("latin-1"))
        elif kind == "dir":
            os.mkdir(path)
            if content is not None:
                os.chmod(path, content)
        else:
            raise ValueError(f"unknown entry kind {kind}")


def _listing(folder: bytes) -> list[list[Any]] | None:
    """The entries of ``folder``, sorted by name."""
    try:
        names = sorted(os.listdir(folder))
    except OSError:
        return None
    entries: list[list[Any]] = []
    for name in names:
        path = os.path.join(folder, name)
        text = name.decode("latin-1")
        if stat.S_ISDIR(os.lstat(path).st_mode):
            entries.append(["dir", text, _listing(path)])
        else:
            with open(path, "rb") as handle:
                entries.append(["file", text, handle.read().decode("latin-1")])
    return entries


def _unlock(folder: str) -> None:
    """Give every folder below ``folder`` its permissions back, so that it can be removed."""
    for dirpath, dirnames, _ in os.walk(folder):
        for name in dirnames:
            os.chmod(os.path.join(dirpath, name), 0o700)


def _body(spec: dict[str, Any]) -> Any:
    """An ``AbsenceInput``: ``{"validate": data}`` or ``{"construct": fields}``."""
    if "validate" in spec:
        return ta.AbsenceInput.model_validate(decode(spec["validate"], MODELS))
    return ta.AbsenceInput.model_construct(**_decoded(spec["construct"]))


def _run(store: ta.AbsenceStore, op: dict[str, Any], root: str) -> Any:
    kind = op["op"]
    now = decode(op["now"], MODELS) if "now" in op else None
    try:
        if kind == "add":
            result: Any = store.add(_body(op["body"]), now)
        elif kind == "replace":
            result = store.replace(op["id"], _body(op["body"]), now)
        elif kind == "revoke":
            result = store.revoke(op["id"], now)
        elif kind == "back_home":
            result = store.back_home(now)
        elif kind == "summary":
            result = store.summary(now)
        elif kind == "entries":
            result = store.entries()
        elif kind == "planning":
            result = list(store.planning_absences())
        elif kind == "file":
            with open(os.path.join(root, op["name"]), "wb") as handle:
                handle.write(op["text"].encode("latin-1"))
            result = None
        else:
            raise ValueError(f"unknown operation {kind}")
    except Exception as exc:
        return {"error": _error(exc)}
    return {"value": encode(result)}


def _scrub(value: Any, root: str) -> Any:
    """``value`` with the folder written as ``<root>``."""
    if isinstance(value, str):
        return value.replace(root, "<root>")
    if isinstance(value, list):
        return [_scrub(item, root) for item in value]
    if isinstance(value, dict):
        return {key: _scrub(item, root) for key, item in value.items()}
    return value


def store(
    files: list[list[Any]],
    path: str,
    timezone_name: str,
    history_days: int,
    clock: list[int],
    uuids: list[str],
    ops: list[dict[str, Any]],
) -> dict[str, Any]:
    """Run ``ops`` on ``AbsenceStore(path, timezone_name, history_days)``."""
    with tempfile.TemporaryDirectory(prefix="eos-parity-absences-") as folder:
        root = os.path.realpath(folder)
        _make(root, files)
        clock_before = _FrozenDatetime.now_us, _FrozenDatetime.step_us, _FrozenDatetime.reads
        _FrozenDatetime.now_us, _FrozenDatetime.step_us = clock
        _FrozenDatetime.reads = 0
        ids = iter(uuids)
        logged: list[str] = []
        saved = ta.uuid, ta.logger
        ta.uuid = types.SimpleNamespace(uuid4=lambda: uuid.UUID(hex=next(ids)))  # type: ignore[assignment]
        ta.logger = types.SimpleNamespace(error=logged.append)  # type: ignore[assignment]
        try:
            try:
                absences = ta.AbsenceStore(
                    Path(path.replace("<root>", root)), timezone_name, history_days
                )
            except Exception as exc:
                return _scrub({"store": _error(exc)}, root)
            steps = []
            for op in ops:
                outcome = _run(absences, op, root)
                steps.append(
                    {"outcome": outcome, "log": logged[:], "folder": _listing(root.encode())}
                )
                logged.clear()
            return _scrub({"steps": steps}, root)
        finally:
            ta.uuid, ta.logger = saved
            _FrozenDatetime.now_us, _FrozenDatetime.step_us, _FrozenDatetime.reads = clock_before
            _unlock(root)


# --------------------------------------------------------------------------- the inputs


def _ids(count: int) -> list[str]:
    """``count`` distinct uuid4 texts (the store keeps the first 12 hex digits)."""
    return [f"{n:012x}4000a000{n:012x}" for n in range(1, count + 1)]


def _row(ident: str, start: str, end: str | None = None, **more: Any) -> dict[str, Any]:
    return {"id": ident, "start": start, "end": end, "zone_ids": [], "label": None, **more}


def _file(rows: list[dict[str, Any]], **more: Any) -> list[Any]:
    return ["file", "absences.json", json.dumps({"version": 1, "absences": rows, **more})]


def _at(
    year: int,
    month: int,
    day: int,
    hour: int = 0,
    minute: int = 0,
    second: int = 0,
    tz: datetime.tzinfo | None = UTC,
    fold: int = 0,
) -> Any:
    return encode(datetime.datetime(year, month, day, hour, minute, second, tzinfo=tz, fold=fold))


class _Calls:
    def __init__(self, case: Case) -> None:
        self.case = case

    def __call__(
        self,
        label: str,
        ops: list[dict[str, Any]],
        files: list[list[Any]] | None = None,
        *,
        path: str = "<root>/absences.json",
        zone: str = "Europe/Berlin",
        history_days: int = 89,
        clock: tuple[int, int] = (NOW_US, 0),
        uuids: int = 8,
    ) -> None:
        # A copy through JSON: no two operations of a call are one object.
        self.case.call(
            label,
            json.loads(json.dumps(files or [])),
            path,
            zone,
            history_days,
            list(clock),
            _ids(uuids),
            json.loads(json.dumps(ops)),
        )


def _add(body: dict[str, Any], **now: Any) -> dict[str, Any]:
    return {"op": "add", "body": {"validate": encode(body)}, **now}


def _construct(fields: dict[str, Any], **now: Any) -> dict[str, Any]:
    return {"op": "add", "body": {"construct": {k: encode(v) for k, v in fields.items()}}, **now}


ENTRIES = {"op": "entries"}
SUMMARY = {"op": "summary"}


def _bodies(call: _Calls) -> None:
    """Adds of every kind of body, with the clock or a given ``now``."""
    holiday = {"start": "2026-12-24T08:00:00", "end": "2026-12-28T18:00:00",
               "zone_ids": ["living", "no-such-zone"], "label": "Holiday"}  # fmt: skip
    call("naive bounds read in the zone", [_add(holiday), ENTRIES, SUMMARY, {"op": "planning"}])
    call("naive bounds in UTC", [_add(holiday), SUMMARY], zone="UTC")
    call("aware start, naive end", [_add({"start": "2026-12-24T08:00:00Z",
                                          "end": "2026-12-24T12:00:00"}), SUMMARY])  # fmt: skip
    call("start defaults to now, the clock advancing",
         [_add({}), _add({"label": "x"}), ENTRIES], clock=(NOW_US, 1_500_000))  # fmt: skip
    call("start defaults to the given now",
         [_add({}, now=_at(2026, 12, 13, 10, 30)), ENTRIES])  # fmt: skip
    call("pendulum now", [_add({}, now=encode(pendulum.datetime(2026, 12, 13, 10, tz="Europe/Berlin"))),
                          ENTRIES])  # fmt: skip
    gap, fold = datetime.datetime(2026, 3, 29, 2, 30), datetime.datetime(2026, 10, 25, 2, 30)
    call("naive start in the spring gap and the autumn fold",
         [_add({"start": gap, "end": gap + datetime.timedelta(hours=1)}, now=_at(2026, 3, 1)),
          _add({"start": fold, "end": fold.replace(fold=1)}, now=_at(2026, 3, 1)),
          _add({"start": fold.replace(fold=1), "end": fold + datetime.timedelta(minutes=10)},
               now=_at(2026, 3, 1)),
          {"op": "summary", "now": _at(2026, 3, 1)}],
         clock=(NOW_US - 300 * 86400 * US, 0))  # fmt: skip
    call("end before start, end equal to start", [
        _add({"start": "2026-12-24T08:00:00", "end": "2026-12-24T07:00:00"}),
        _add({"start": "2026-12-24T08:00:00+01:00", "end": "2026-12-24T07:00:00Z"}),
        _add({"start": "2026-12-24T08:00:00Z", "end": "2026-12-24T09:00:01+01:00"}),
        ENTRIES])  # fmt: skip
    call("limits of the body", [
        _add({"zone_ids": [str(n) for n in range(16)], "label": "é" * 80}),
        _add({"zone_ids": [str(n) for n in range(17)]}),
        _add({"label": "x" * 81}), _add({"other": 1}),
        _add({"label": "tab\tquote\"back\\slash\x7f\U0001f600"}), ENTRIES])  # fmt: skip
    call("bodies from model_construct", [
        _construct({"start": "2026-12-24T08:00:00", "end": None, "zone_ids": [], "label": None}),
        _construct({"start": None, "end": 5, "zone_ids": [], "label": None}),
        _construct({"start": None, "end": None, "zone_ids": ("a", "b"), "label": None}),
        _construct({"start": None, "end": None, "zone_ids": [], "label": 7}),
        _construct({"start": pendulum.naive(2026, 3, 29, 2, 30), "end": None, "zone_ids": [],
                    "label": None}),
        _construct({"start": datetime.time(8, 0), "end": None, "zone_ids": [], "label": None}),
        _construct({"end": None, "zone_ids": [], "label": None}),
        ENTRIES], clock=(NOW_US - 300 * 86400 * US, 0))  # fmt: skip
    call("entries sorted by start, ties in file order", [
        _add({"start": "2026-12-20T08:00:00Z", "label": "b"}),
        _add({"start": "2026-12-18T08:00:00Z", "label": "a"}),
        _add({"start": "2026-12-20T09:00:00+01:00", "label": "c"}),
        ENTRIES, {"op": "planning"}])  # fmt: skip


def _changes(call: _Calls) -> None:
    """Replace, revoke and back home."""
    future = _row("future", "2026-12-20T08:00:00+00:00")
    just = _row("just", "2026-12-13T08:59:30+00:00")
    running = _row("running", "2026-12-13T07:00:00+00:00")
    until = _row("until", "2026-12-12T07:00:00+00:00", "2026-12-14T07:00:00+00:00")
    ended = _row("ended", "2026-12-01T07:00:00+00:00", "2026-12-05T07:00:00+00:00")
    rows = [future, just, running, until, ended]
    call("replace an id, then a new id", [
        _add({"start": "2026-12-20T08:00:00", "label": "first"}),
        {"op": "replace", "id": "000000000001", "body": {"validate": encode({"label": "second"})}},
        {"op": "replace", "id": "own id", "body": {"validate": encode({"end": "2027-01-01T00:00:00"})}},
        ENTRIES])  # fmt: skip
    call("revoke each kind of entry", [
        {"op": "revoke", "id": "future"}, {"op": "revoke", "id": "just"},
        {"op": "revoke", "id": "running"}, {"op": "revoke", "id": "until"},
        {"op": "revoke", "id": "ended"}, {"op": "revoke", "id": "missing"}, SUMMARY],
        [_file(rows)])  # fmt: skip
    call("revoke without a file", [{"op": "revoke", "id": "x"}])
    call("revoke at the 60-second edge", [
        {"op": "revoke", "id": "just", "now": _at(2026, 12, 13, 10, 0, 30, tz=BERLIN)}, ENTRIES],
        [_file([just])])  # fmt: skip
    call("revoke one second before the edge", [
        {"op": "revoke", "id": "just", "now": _at(2026, 12, 13, 10, 0, 29, tz=BERLIN)}, ENTRIES],
        [_file([just])])  # fmt: skip
    call("revoke with a naive now damages the file", [
        {"op": "revoke", "id": "running", "now": _at(2026, 12, 13, 9, tz=None)}, ENTRIES],
        [_file([running])])  # fmt: skip
    call("revoke duplicate running ids", [{"op": "revoke", "id": "running"}, ENTRIES],
         [_file([running, {**running, "label": "copy"}, future])])  # fmt: skip
    call("back home", [{"op": "back_home"}, SUMMARY], [_file(rows)])
    call("back home with nothing running", [{"op": "back_home"}], [_file([future, ended])])
    call("summary at a given now", [
        {"op": "summary", "now": _at(2026, 12, 12, 8)},
        {"op": "summary", "now": _at(2026, 12, 25)}], [_file(rows)])  # fmt: skip
    call("summary of nothing", [SUMMARY, {"op": "planning"}])


def _expiry(call: _Calls) -> None:
    """Entries that ended before the retention are dropped at the next write."""
    # now 2026-03-31T00:30+02:00 (Berlin); history_days 1: 3 local days before is
    # 2026-03-28T00:30+01:00 = 2026-03-27T23:30Z.
    now = _at(2026, 3, 30, 22, 30)
    rows = [
        _row("before", "2026-03-20T00:00:00+00:00", "2026-03-27T23:29:59+00:00"),
        _row("at", "2026-03-20T00:00:00+00:00", "2026-03-27T23:30:00+00:00"),
        _row("after", "2026-03-20T00:00:00+00:00", "2026-03-27T23:30:01+00:00"),
        _row("open", "2026-03-20T00:00:00+00:00"),
    ]
    call("expiry across the spring change",
         [{"op": "revoke", "id": "missing", "now": now},
          {"op": "revoke", "id": "open", "now": now}, ENTRIES], [_file(rows)],
         history_days=1)  # fmt: skip
    call("negative history", [{"op": "revoke", "id": "open", "now": now}, ENTRIES],
         [_file(rows)], history_days=-5)  # fmt: skip
    many = [_row(f"r{n:02d}", f"2026-12-{1 + n % 28:02d}T00:00:00+00:00",
                 "2027-01-01T00:00:00+00:00") for n in range(64)]  # fmt: skip
    call("64 entries refuse one more", [_add({}), ENTRIES], [_file(many)])
    call("63 entries take a 64th, then refuse a 65th", [_add({}), _add({}), ENTRIES],
         [_file(many[:63])])  # fmt: skip
    old = [{**row, "end": "2026-12-05T00:00:00+00:00"} if n < 3 else row
           for n, row in enumerate(many)]  # fmt: skip
    call("expired entries make room", [_add({}), ENTRIES], [_file(old)], history_days=1)


def _damage(call: _Calls) -> None:
    """Files the store cannot read: moved aside, logged, the store starts empty."""
    texts = {
        "empty": "",
        "truncated": '{"version": 1, "absences": [',
        "trailing comma": '{"absences": [1,]}',
        "crlf and an error on line 3": '{\r\n "absences":\r\n  [nul]}',
        "bom": "\xef\xbb\xbf{}",
        "extra data": '{"absences": []} x',
        "a list": "[]",
        "a string": '"absences"',
        "a number": "1.5",
        "null": "null",
        "true": "true",
        "no absences key": '{"version": 1}',
        "absences not iterable": '{"absences": 3}',
        "absences null": '{"absences": null}',
        "absences a dict": '{"absences": {"a": 1}}',
        "absences a string": '{"absences": "ab"}',
        "naive stored start": '{"absences": [{"id": "x", "start": "2026-01-01T00:00:00"}]}',
        "stored end before start": '{"absences": [{"id": "x", "start": "2026-01-02T00:00:00Z",'
        ' "end": "2026-01-01T00:00:00Z"}]}',
        "extra stored field": '{"absences": [{"id": "x", "start": "2026-01-01T00:00:00Z",'
        ' "note": 1}]}',
        "NaN as id": '{"absences": [{"id": NaN, "start": "2026-01-01T00:00:00Z"}]}',
        "int of 4301 digits": '{"absences": [], "n": ' + "1" * 4301 + "}",
        "duplicate key, last wins": '{"absences": 1, "absences": []}',
        "not UTF-8": '{"absences": ["\xff"]}',
    }
    for label, text in texts.items():
        call(f"damaged: {label}", [ENTRIES, ENTRIES], [["file", "absences.json", text]])
    call("damaged: nested 9999 deep", [ENTRIES], [["file", "absences.json",
         '{"absences": [], "deep": ' + "[" * 9998 + "]" * 9998 + "}"]])  # fmt: skip
    # The C calls on the way to the scanner count against the limit too: from the recorder
    # fewer than 9998 levels load, so the case under the limit stays well below it.
    call("nested 5000 deep reads",
         [ENTRIES], [["file", "absences.json",
                      '{"absences": [], "deep": ' + "[" * 4999 + "]" * 4999 + "}"]])  # fmt: skip
    call("lone surrogate in a label", [ENTRIES],
         [_file([_row("x", "2026-12-20T08:00:00+00:00", label="\ud800")])])  # fmt: skip
    call("damaged twice in one second, the clock advancing", [
        ENTRIES, {"op": "file", "name": "absences.json", "text": "{"}, ENTRIES,
        {"op": "file", "name": "absences.json", "text": "["}, ENTRIES],
        [["file", "absences.json", "x"]], clock=(NOW_US, 400_000))  # fmt: skip
    call("the file is a folder", [ENTRIES, _add({})], [["dir", "absences.json", None]])
    call("the backup name is a folder that is not empty", [ENTRIES],
         [["dir", "absences.json", None], ["dir", "absences.json.damaged-1797152400", None],
          ["file", "absences.json.damaged-1797152400/kept", "x"]])  # fmt: skip


def _folders(call: _Calls) -> None:
    """Paths whose folder is missing, a file or unreadable; the temporary name taken."""
    call("missing folder", [ENTRIES, _add({})], path="<root>/missing/absences.json")
    call("parent is a file", [ENTRIES, _add({})], [["file", "parent", "x"]],
         path="<root>/parent/absences.json")  # fmt: skip
    call("unreadable folder", [ENTRIES, _add({})], [["dir", "locked", 0]],
         path="<root>/locked/absences.json")  # fmt: skip
    call("temporary name is a folder", [_add({}), ENTRIES], [["dir", "absences.json.tmp", None]])
    call("relative dots in the path", [_add({}), ENTRIES], [["dir", "sub", None]],
         path="<root>/sub/./../sub//absences.json")  # fmt: skip
    call("unknown zone", [ENTRIES], zone="Mars/Olympus")
    call("lowercase utc", [ENTRIES], zone="utc")
    call("zone key not normalized", [ENTRIES], zone="../UTC")


def _store_case() -> Case:
    case = Case(
        "thermalabsences/store",
        store,
        "AbsenceStore: add, replace, revoke, back_home, summary, entries and "
        "planning_absences on a folder, with the clock, the ids and the log as inputs; "
        "expiry, the entry limit, damaged files and file-system errors.",
    )
    call = _Calls(case)
    _bodies(call)
    _changes(call)
    _expiry(call)
    _damage(call)
    _folders(call)
    return case


def _resolve_case() -> Case:
    case = Case(
        "thermalabsences/resolve",
        resolve,
        "PresenceAbsence.resolve(timezone_name): naive bounds read in the zone with their "
        "fold, aware ones as they are, model_construct instances.",
    )
    gap = datetime.datetime(2026, 3, 29, 2, 30)
    fold = datetime.datetime(2026, 10, 25, 2, 30)
    plain: list[tuple[str, dict[str, Any], str]] = [
        ("naive in Berlin", {"start": datetime.datetime(2026, 12, 24, 8),
                             "end": datetime.datetime(2026, 12, 28, 18)}, "Europe/Berlin"),
        ("naive in UTC", {"start": datetime.datetime(2026, 12, 24, 8)}, "UTC"),
        ("aware", {"start": datetime.datetime(2026, 12, 24, 8, tzinfo=BERLIN),
                   "end": datetime.datetime(2026, 12, 24, 9, tzinfo=UTC)}, "America/New_York"),
        ("gap", {"start": gap, "end": gap + datetime.timedelta(minutes=45)}, "Europe/Berlin"),
        ("fold 0 to fold 1", {"start": fold, "end": fold.replace(fold=1)}, "Europe/Berlin"),
        ("fold 1 to 10 minutes later at fold 0",
         {"start": fold.replace(fold=1), "end": fold + datetime.timedelta(minutes=10)},
         "Europe/Berlin"),
        ("unknown zone", {"start": datetime.datetime(2026, 1, 1)}, "Mars/Olympus"),
        ("empty zone", {"start": datetime.datetime(2026, 1, 1)}, ""),
        ("mixed awareness", {"start": datetime.datetime(2026, 1, 1),
                             "end": datetime.datetime(2026, 1, 2, tzinfo=UTC)}, "UTC"),
        ("end before start", {"start": "2026-01-02T00:00:00", "end": "2026-01-01T00:00:00"},
         "UTC"),
        ("text bounds", {"start": "2026-01-01T00:00:00+01:00", "end": None}, "UTC"),
        ("zone ids and label", {"start": "2026-01-01T00:00:00", "zone_ids": ["a"] * 17}, "UTC"),
    ]  # fmt: skip
    for label, fields, zone in plain:
        case.call(f"validated {label}", {k: encode(v) for k, v in fields.items()}, False, zone)
    construct: list[tuple[str, dict[str, Any], str]] = [
        ("fold 1 to fold 0 ten minutes earlier",
         {"start": fold.replace(fold=1), "end": fold - datetime.timedelta(minutes=50)},
         "Europe/Berlin"),
        ("pendulum naive in the gap",
         {"start": pendulum.naive(2026, 3, 29, 2, 30), "end": pendulum.naive(2026, 3, 29, 3, 10)},
         "Europe/Berlin"),
        ("end equal to start in the zone",
         {"start": datetime.datetime(2026, 1, 1, 1), "end": datetime.datetime(2026, 1, 1, tzinfo=UTC)},
         "Europe/Berlin"),
        ("start is text", {"start": "2026-01-01T00:00:00", "end": None}, "UTC"),
        ("end is an int", {"start": datetime.datetime(2026, 1, 1), "end": 5}, "UTC"),
        ("no end field", {"start": datetime.datetime(2026, 1, 1)}, "UTC"),
    ]  # fmt: skip
    for label, fields, zone in construct:
        case.call(f"constructed {label}", {k: encode(v) for k, v in fields.items()}, True, zone)
    return case


def record() -> list[Case]:
    """Record the cases of the absence store and of ``PresenceAbsence.resolve``."""
    with _bundled_zone_data(), _frozen_clock():
        return [_store_case(), _resolve_case()]
