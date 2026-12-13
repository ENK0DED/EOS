"""Golden cases of ``SQLiteDatabase`` of ``core/database.py``.

A script runs the real backend in a fresh temporary folder: its operations, the
folder and file operations around them (a file where a folder goes, folders without
write permission, a file that is no database), and the bytes of the database file it
leaves. Paths in results and messages show the temporary folder as ``<root>``, so the
Rust test can run in a folder of its own.

The backend reads ``config.general.data_folder_path`` and
``config.database.compression_level`` through ``ConfigMixin``; the script patches
``get_config`` of ``core/coreabc.py`` to a configuration of its own. ``SQLiteDatabase``
is a ``SingletonMixin`` singleton: the script resets it before it starts.
"""

import os
import random
import shutil
import sqlite3
import stat
import tempfile
import types
from contextlib import contextmanager
from pathlib import Path
from typing import Any, Iterator, Optional
from unittest import mock

from akkudoktoreos.core import coreabc
from akkudoktoreos.core.database import SQLiteDatabase
from akkudoktoreos.core.databaseabc import UNBOUND_END, UNBOUND_START
from parity.case import Case

#: The marker of the temporary folder in paths and messages.
ROOT = "<root>"

#: The database file of the data folder ``data``.
DB_FILE = "data/db/sqlitedatabase/data.db"


@contextmanager
def _configuration(settings: dict[str, Any]) -> Iterator[None]:
    """Patch ``get_config`` to a configuration whose values ``settings`` holds."""

    def get_config(*args: Any, **kwargs: Any) -> Any:
        return types.SimpleNamespace(
            general=types.SimpleNamespace(data_folder_path=settings["folder"]),
            database=types.SimpleNamespace(compression_level=9),
        )

    with mock.patch.object(coreabc, "get_config", get_config):
        yield


def _bound(bound: Any) -> Any:
    """Return the key bound of a description: bytes, ``None`` or a sentinel name."""
    if bound == "UNBOUND_START":
        return UNBOUND_START
    if bound == "UNBOUND_END":
        return UNBOUND_END
    return bound


def _writable(root: str) -> None:
    """Give the owner every permission on the folders and files below ``root``."""
    for folder, folders, files in os.walk(root):
        for name in folders + files:
            path = os.path.join(folder, name)
            if not os.path.islink(path):
                os.chmod(path, os.stat(path).st_mode | stat.S_IRWXU)


def _run_op(backend: SQLiteDatabase, root: str, settings: dict[str, Any], op: list[Any]) -> Any:
    """Run one operation and return its result."""
    name = op[0]
    if name == "open":
        return backend.open(namespace=op[1])
    if name == "close":
        return backend.close()
    if name == "flush":
        return backend.flush(namespace=op[1])
    if name == "is_open":
        return backend.is_open
    if name == "default_namespace":
        return backend.default_namespace
    if name == "db_file":
        return str(backend.db_file)
    if name == "storage_path":
        return str(backend.storage_path)
    if name == "set_metadata":
        return backend.set_metadata(op[1], namespace=op[2])
    if name == "get_metadata":
        return backend.get_metadata(namespace=op[1])
    if name == "save":
        return backend.save_records([(key, value) for key, value in op[1]], namespace=op[2])
    if name == "delete":
        return backend.delete_records(list(op[1]), namespace=op[2])
    if name == "iterate":
        rows = backend.iterate_records(_bound(op[1]), _bound(op[2]), namespace=op[3], reverse=op[4])
        return [[key, value] for key, value in rows]
    if name == "count":
        return backend.count_records(_bound(op[1]), _bound(op[2]), namespace=op[3])
    if name == "range":
        return list(backend.get_key_range(namespace=op[1]))
    if name == "stats":
        return [[key, value] for key, value in backend.get_backend_stats(namespace=op[1]).items()]
    if name == "vacuum":
        return backend.vacuum()
    if name == "folder":
        settings["folder"] = Path(root + "/" + op[1])
        return None
    if name == "write":
        Path(root, op[1]).write_bytes(op[2])
        return None
    if name == "mkdir":
        Path(root, op[1]).mkdir(parents=True)
        return None
    if name == "chmod":
        os.chmod(os.path.join(root, op[1]), op[2])
        return None
    if name == "file":
        path = Path(root, op[1])
        return path.read_bytes() if path.exists() else None
    if name == "listdir":
        return sorted(os.listdir(os.path.join(root, op[1])))
    raise ValueError(f"unknown operation {name!r}")


def run_script(files: list[Any], ops: list[list[Any]]) -> list[Any]:
    """Run a script of operations on ``SQLiteDatabase`` in a fresh temporary folder.

    Args:
        files: ``[path, bytes]`` of files to write before the backend starts, relative
            to the temporary folder.
        ops: The operations; the data folder starts as ``<root>/data``.

    Returns:
        ``{"value": result}`` or ``{"error": [class, message]}`` per operation.
    """
    root = tempfile.mkdtemp(prefix="eos-sqlite-")
    settings: dict[str, Any] = {"folder": Path(root, "data")}
    out: list[Any] = []
    try:
        for path, data in files:
            Path(root, path).parent.mkdir(parents=True, exist_ok=True)
            Path(root, path).write_bytes(data)
        with _configuration(settings):
            SQLiteDatabase.reset_instance()
            backend = SQLiteDatabase()
            for op in ops:
                try:
                    value = _run_op(backend, root, settings, op)
                    if isinstance(value, str):
                        value = value.replace(root, ROOT)
                    elif isinstance(value, list) and op[0] == "stats":
                        value = [
                            [key, item.replace(root, ROOT) if isinstance(item, str) else item]
                            for key, item in value
                        ]
                    outcome: Any = {"value": value}
                except Exception as error:
                    outcome = {"error": [type(error).__name__, str(error).replace(root, ROOT)]}
                out.append(outcome)
            backend.close()
            SQLiteDatabase.reset_instance()
    finally:
        _writable(root)
        shutil.rmtree(root)
    return out


# ---------------------------------------------------------------- scripts


def _key(hour: int, minute: int = 0) -> bytes:
    """Return the key of a date-time of 2024-06-15 in UTC."""
    return f"2024-06-15T{hour:02d}:{minute:02d}:00+00:00".encode()


def _value(seed: int, size: int = 24) -> bytes:
    """Return a value of ``size`` bytes made from ``seed``."""
    return bytes((seed * 37 + index * 11) % 256 for index in range(size))


def _python_file() -> bytes:
    """Return a database file written by the reference itself.

    The file holds records in the default namespace and in ``"other"``, and metadata.
    """
    root = tempfile.mkdtemp(prefix="eos-sqlite-")
    settings: dict[str, Any] = {"folder": Path(root, "data")}
    try:
        with _configuration(settings):
            SQLiteDatabase.reset_instance()
            backend = SQLiteDatabase()
            backend.open(namespace=None)
            backend.save_records([(_key(h), _value(h)) for h in range(6)], namespace=None)
            backend.save_records(
                [(_key(h, 30), _value(h, 300)) for h in range(3)], namespace="other"
            )
            backend.set_metadata(b"metadata of the default namespace", namespace=None)
            backend.delete_records([_key(2)], namespace=None)
            backend.close()
            SQLiteDatabase.reset_instance()
        return Path(root, DB_FILE).read_bytes()
    finally:
        shutil.rmtree(root)


def _every_method(ns: Optional[str]) -> list[list[Any]]:
    """Return a call of every method of the backend."""
    k1 = _key(1)
    return [
        ["flush", ns],
        ["set_metadata", b"m", ns],
        ["get_metadata", ns],
        ["save", [[k1, b"v"]], ns],
        ["delete", [k1], ns],
        ["iterate", None, None, ns, False],
        ["count", None, None, ns],
        ["range", ns],
        ["stats", ns],
        ["vacuum"],
        ["is_open"],
        ["default_namespace"],
        ["db_file"],
        ["storage_path"],
    ]


def _bounds_ops(ns: Optional[str]) -> list[list[Any]]:
    """Return iterations and counts over every kind of bound."""
    ops: list[list[Any]] = []
    bounds = [None, _key(2), _key(3, 30), _key(9), b"", "UNBOUND_START", "UNBOUND_END"]
    for start in bounds:
        for end in bounds:
            ops.append(["iterate", start, end, ns, False])
            ops.append(["iterate", start, end, ns, True])
            ops.append(["count", start, end, ns])
    return ops


def _reads(namespaces: list[str]) -> list[list[Any]]:
    """Return the reads of every record, the count, the range and the stats of each."""
    ops: list[list[Any]] = []
    for ns in namespaces:
        ops.append(["iterate", None, None, ns, False])
        ops.append(["count", None, None, ns])
        ops.append(["range", ns])
        ops.append(["stats", ns])
    return ops


def _hand_made_scripts() -> list[tuple[str, list[Any], list[list[Any]]]]:
    """Return the hand-made scripts: label, files, operations."""
    scripts: list[tuple[str, list[Any], list[list[Any]]]] = []
    records = [[_key(h), _value(h)] for h in range(6)]
    scripts.append(
        (
            "records and metadata of the default namespace",
            [],
            [
                ["is_open"],
                ["db_file"],
                ["storage_path"],
                ["open", None],
                ["is_open"],
                ["listdir", "data/db/sqlitedatabase"],
                ["stats", None],
                ["save", records, None],
                ["save", [[_key(2), b"first"], [_key(2), b"second"]], None],
                ["save", [], None],
                ["range", None],
                *_bounds_ops(None),
                ["get_metadata", None],
                ["set_metadata", b"m1", None],
                ["get_metadata", None],
                ["set_metadata", b"m2", None],
                ["get_metadata", None],
                ["set_metadata", None, None],
                ["get_metadata", None],
                ["set_metadata", b"", None],
                ["get_metadata", None],
                ["delete", [_key(1), _key(7), _key(1)], None],
                ["delete", [], None],
                ["flush", None],
                ["stats", None],
                ["file", DB_FILE],
                ["open", "ignored"],
                ["default_namespace"],
                ["close"],
                ["is_open"],
                ["close"],
                ["file", DB_FILE],
                ["listdir", "data/db/sqlitedatabase"],
                ["open", "other"],
                ["default_namespace"],
                ["iterate", None, None, None, False],
                ["iterate", None, None, "", False],
                ["get_metadata", None],
                ["get_metadata", ""],
                ["stats", None],
                ["stats", ""],
                ["vacuum"],
                ["file", DB_FILE],
                ["close"],
            ],
        )
    )
    big = bytes(range(256)) * 40
    scripts.append(
        (
            "namespaces, empty and large values and the metadata key",
            [],
            [
                ["open", "a"],
                ["save", [[_key(1), b"a1"], [_key(2), b"a2"]], None],
                ["save", [[_key(1), b"b1"], [b"__metadata__", b"not metadata"]], "b"],
                ["save", [[b"", b""], [_key(5), big]], ""],
                ["set_metadata", b"meta a", None],
                ["set_metadata", b"meta b", "b"],
                ["get_metadata", "a"],
                ["get_metadata", "b"],
                ["get_metadata", ""],
                ["get_metadata", "c"],
                *_reads(["a", "b", "", "c"]),
                ["iterate", b"", None, "", False],
                ["count", None, b"", ""],
                ["delete", [b"__metadata__", _key(1)], "b"],
                ["stats", "b"],
                ["file", DB_FILE],
                ["delete", [_key(5)], ""],
                ["file", DB_FILE],
                ["vacuum"],
                ["file", DB_FILE],
                ["close"],
            ],
        )
    )
    scripts.append(("every method before open", [], _every_method(None)))
    scripts.append(
        (
            "every method after close",
            [],
            [["open", "x"], ["save", [[_key(1), b"v"]], None], ["close"], *_every_method("x")],
        )
    )
    scripts.append(
        (
            "a file the reference wrote",
            [[DB_FILE, _python_file()]],
            [
                ["open", None],
                ["iterate", None, None, None, False],
                ["iterate", None, None, "other", True],
                ["count", _key(1), None, None],
                ["range", "other"],
                ["get_metadata", None],
                ["get_metadata", "other"],
                ["stats", None],
                ["stats", "other"],
                ["save", [[_key(2), b"again"]], None],
                ["file", DB_FILE],
                ["close"],
            ],
        )
    )
    garbage = b"this is no database " * 300
    scripts.append(
        (
            "folders and files in the way",
            [["plain", b"a file"], ["data2/db/sqlitedatabase", b"a file"]],
            [
                ["folder", "plain"],
                ["open", None],
                ["is_open"],
                ["db_file"],
                ["folder", "data2"],
                ["open", None],
                ["folder", "data3"],
                ["mkdir", "data3/db/sqlitedatabase/data.db"],
                ["open", None],
                ["is_open"],
                ["folder", "data4"],
                ["mkdir", "data4/db/sqlitedatabase"],
                ["write", "data4/db/sqlitedatabase/data.db", garbage],
                ["open", None],
                ["is_open"],
                ["set_metadata", b"m", None],
                ["get_metadata", None],
                ["save", [[_key(1), b"v"]], None],
                ["iterate", None, None, None, False],
                ["stats", None],
                ["close"],
                ["stats", None],
                ["file", "data4/db/sqlitedatabase/data.db"],
                ["folder", "data5"],
                ["mkdir", "data5/db"],
                ["chmod", "data5/db", 0o500],
                ["open", None],
                ["chmod", "data5/db", 0o700],
                ["open", None],
                ["is_open"],
                ["close"],
                ["folder", "deep//a/./b/c/"],
                ["db_file"],
                ["storage_path"],
                ["open", None],
                ["db_file"],
                ["stats", None],
                ["close"],
                ["folder", "plain/sub"],
                ["open", None],
            ],
        )
    )
    scripts.append(
        (
            "read-only file and folder",
            [],
            [
                ["open", None],
                ["save", records[:3], None],
                ["close"],
                ["chmod", DB_FILE, 0o400],
                ["open", None],
                ["is_open"],
                ["iterate", None, None, None, False],
                ["save", [[_key(9), b"v"]], None],
                ["delete", [_key(1)], None],
                ["set_metadata", b"m", None],
                ["get_metadata", None],
                ["vacuum"],
                ["close"],
                ["chmod", DB_FILE, 0o600],
                ["chmod", "data/db/sqlitedatabase", 0o500],
                ["open", None],
                ["save", [[_key(9), b"v"]], None],
                ["iterate", None, None, None, False],
                ["close"],
                ["chmod", "data/db/sqlitedatabase", 0o700],
                ["open", None],
                ["save", [[_key(9), b"v"]], None],
                ["file", DB_FILE],
                ["close"],
            ],
        )
    )
    scripts.append(
        (
            "the data folder changes",
            [],
            [
                ["open", None],
                ["save", records[:2], None],
                ["folder", "other"],
                ["db_file"],
                ["storage_path"],
                ["stats", None],
                ["close"],
                ["db_file"],
                ["open", None],
                ["db_file"],
                ["iterate", None, None, None, False],
                ["save", records[3:], None],
                ["close"],
                ["folder", "data"],
                ["open", None],
                ["iterate", None, None, None, False],
                ["file", DB_FILE],
                ["file", "other/db/sqlitedatabase/data.db"],
                ["close"],
            ],
        )
    )
    return scripts


def _random_script(rng: random.Random) -> list[list[Any]]:
    """Return a random script of record operations, ending with the file."""
    namespaces = [None, "", "a", "b"]
    keys = [_key(h, m) for h in range(4) for m in (0, 15, 30, 45)]
    bounds: list[Any] = [None, "UNBOUND_START", "UNBOUND_END", *keys[::3]]
    ops: list[list[Any]] = [["open", rng.choice(namespaces)]]
    for _ in range(rng.randint(10, 30)):
        ns = rng.choice(namespaces)
        roll = rng.random()
        if roll < 0.3:
            count = rng.randint(1, 6)
            rows = [
                [rng.choice(keys), _value(rng.randint(0, 999), rng.randint(0, 600))]
                for _ in range(count)
            ]
            ops.append(["save", rows, ns])
        elif roll < 0.45:
            ops.append(["delete", [rng.choice(keys) for _ in range(rng.randint(1, 4))], ns])
        elif roll < 0.6:
            ops.append(["iterate", rng.choice(bounds), rng.choice(bounds), ns, rng.random() < 0.5])
        elif roll < 0.68:
            ops.append(["count", rng.choice(bounds), rng.choice(bounds), ns])
        elif roll < 0.74:
            ops.append(["range", ns])
        elif roll < 0.8:
            data = None if rng.random() < 0.3 else _value(rng.randint(0, 999), rng.randint(0, 80))
            ops.append(["set_metadata", data, ns])
        elif roll < 0.85:
            ops.append(["get_metadata", ns])
        elif roll < 0.9:
            ops.append(["stats", ns])
        elif roll < 0.94:
            ops.append(["close"])
            ops.append(["open", rng.choice(namespaces)])
        elif roll < 0.97:
            ops.append(["vacuum"])
        else:
            ops.append(["flush", ns])
    ops.append(["file", DB_FILE])
    ops.append(["close"])
    ops.append(["file", DB_FILE])
    return ops


def record() -> list[Case]:
    """Return the golden cases of the SQLite backend."""
    hand = Case(
        "database/sqlite/backend/run_script",
        run_script,
        "Scripts of SQLiteDatabase in a temporary folder: records, bounds (bytes and the "
        "sentinels), metadata, namespaces, statistics, vacuum, a file the reference wrote, "
        "folders and files in the way, read-only files and folders, a data folder that "
        "changes, and the bytes of the database file.",
    )
    for label, files, ops in _hand_made_scripts():
        hand.call(label, files, ops)
    sweep = Case(
        "database/sqlite/backend/run_script_each",
        run_script,
        "Random scripts of record operations of SQLiteDatabase over four namespaces, "
        "with the bytes of the database file at the end.",
    )
    rng = random.Random(1402)  # noqa: S311 - seeded inputs, not secrets
    for index in range(30):
        sweep.call(f"script {index}", [], _random_script(rng))
    version = Case(
        "database/sqlite/version/sqlite_version",
        sqlite_version,
        "The version of the SQLite library of Python's sqlite3, which the header of every "
        "file it writes holds.",
    )
    version.call("library")
    return [hand, sweep, version]


def sqlite_version() -> str:
    """Return the version of SQLite of Python's ``sqlite3``."""
    return sqlite3.sqlite_version
