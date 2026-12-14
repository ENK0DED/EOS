"""Golden cases of ``Database`` and ``DatabaseCommonSettings`` of ``core/database.py``.

A script runs the real ``Database`` in a fresh temporary folder, each asynchronous
method in an event loop of its own (``asyncio.run``), and changes the configuration
between the calls: the provider, the compression level and the data folder. It shows
how the database switches, opens and closes the backends, how it passes namespaces
on, and the errors of the backends and of a provider it does not know. Paths in
results and messages show the temporary folder as ``<root>``.

``Database`` and its backends read the configuration through ``ConfigMixin``; the
script patches ``get_config`` of ``core/coreabc.py`` to a configuration of its own,
without the validation of ``DatabaseCommonSettings``, so that a provider it rejects
reaches ``Database``. ``time.time`` is pinned for ``serialize_data`` (the gzip
``mtime``). The singletons are reset before and after each script.

``DatabaseCommonSettings`` is validated, assigned to and dumped in the form of
``parity/pydanticcodec.py`` (see ``parity/targets/pydanticmodels.py``).
"""

import asyncio
import gzip
import os
import random
import shutil
import tempfile
import types
from contextlib import contextmanager
from pathlib import Path
from typing import Any, Iterator, Optional
from unittest import mock

from pydantic import BaseModel, ValidationError

from akkudoktoreos.core import coreabc, database
from akkudoktoreos.core.database import (
    Database,
    DatabaseCommonSettings,
    SQLiteDatabase,
)
from akkudoktoreos.core.databaseabc import UNBOUND_END, UNBOUND_START
from parity.case import Case
from parity.pydanticcodec import attempt, decode, encode, error_outcome, instance_outcome
from parity.targets.pydanticmodels import describe_class

#: The marker of the temporary folder in paths and messages.
ROOT = "<root>"

#: The model classes the settings cases name.
MODELS: dict[str, type[BaseModel]] = {"DatabaseCommonSettings": DatabaseCommonSettings}


@contextmanager
def _configuration(settings: dict[str, Any]) -> Iterator[None]:
    """Patch ``get_config`` to a configuration whose values ``settings`` holds."""

    def get_config(*args: Any, **kwargs: Any) -> Any:
        return types.SimpleNamespace(
            general=types.SimpleNamespace(data_folder_path=settings["folder"]),
            database=types.SimpleNamespace(
                provider=settings["provider"], compression_level=settings["level"]
            ),
        )

    with mock.patch.object(coreabc, "get_config", get_config):
        yield


def _reset_singletons() -> None:
    """Forget the singletons of the database and its backends.

    ``NoDB`` stays: ``Database.reset_instance`` calls ``NoDB()`` while it holds
    ``SingletonMixin._lock``, one lock of all singleton classes, and ``NoDB()`` takes
    that lock to make a new instance, so without a ``NoDB`` instance it deadlocks.
    """
    Database.reset_instance()
    SQLiteDatabase.reset_instance()


def _bound(bound: Any) -> Any:
    """Return the key bound of a description: bytes, ``None`` or a sentinel name."""
    if bound == "UNBOUND_START":
        return UNBOUND_START
    if bound == "UNBOUND_END":
        return UNBOUND_END
    return bound


async def _iterate(db: Database, op: list[Any]) -> list[list[bytes]]:
    """Return the records of ``iterate_records`` as ``[key, value]`` lists."""
    rows = db.iterate_records(_bound(op[1]), _bound(op[2]), namespace=op[3], reverse=op[4])
    return [[key, value] async for key, value in rows]


def _tree(root: str) -> list[str]:
    """Return the folders (with a trailing ``/``) and files below ``root``, sorted."""
    names: list[str] = []
    for folder, folders, files in os.walk(root):
        relative = os.path.relpath(folder, root)
        prefix = "" if relative == "." else relative + "/"
        names.extend(prefix + name + "/" for name in folders)
        names.extend(prefix + name for name in files)
    return sorted(names)


def _run_op(state: dict[str, Any], root: str, settings: dict[str, Any], op: list[Any]) -> Any:
    """Run one operation and return its result."""
    db: Database = state["db"]
    name = op[0]
    if name == "provider":
        settings["provider"] = op[1]
        return None
    if name == "level":
        settings["level"] = op[1]
        return None
    if name == "folder":
        settings["folder"] = Path(root + "/" + op[1])
        return None
    if name == "write":
        Path(root, op[1]).write_bytes(op[2])
        return None
    if name == "tree":
        return _tree(root)
    if name == "reset":
        Database.reset_instance()
        state["db"] = Database()
        return None
    if name == "open":
        return asyncio.run(db.open(namespace=op[1]))
    if name == "ensure_open":
        return asyncio.run(db.ensure_open(namespace=op[1])).provider_id()
    if name == "close":
        return asyncio.run(db.close())
    if name == "flush":
        return asyncio.run(db.flush(namespace=op[1]))
    if name == "is_open":
        return db.is_open
    if name == "provider_id":
        return db.provider_id()
    if name == "storage_path":
        return str(db.storage_path)
    if name == "compression_level":
        return db.compression_level
    if name == "compression":
        return db.compression
    if name == "serialize":
        with mock.patch("time.time", return_value=op[2]):
            return db.serialize_data(op[1])
    if name == "deserialize":
        return db.deserialize_data(op[1])
    if name == "set_metadata":
        return asyncio.run(db.set_metadata(op[1], namespace=op[2]))
    if name == "get_metadata":
        return asyncio.run(db.get_metadata(namespace=op[1]))
    if name == "save":
        records = [(key, value) for key, value in op[1]]
        return asyncio.run(db.save_records(records, namespace=op[2]))
    if name == "delete":
        return asyncio.run(db.delete_records(list(op[1]), namespace=op[2]))
    if name == "iterate":
        return asyncio.run(_iterate(db, op))
    if name == "count":
        return asyncio.run(db.count_records(_bound(op[1]), _bound(op[2]), namespace=op[3]))
    if name == "range":
        return list(asyncio.run(db.get_key_range(namespace=op[1])))
    if name == "stats":
        stats = asyncio.run(db.get_backend_stats(namespace=op[1]))
        return [[key, value] for key, value in stats.items()]
    raise ValueError(f"unknown operation {name!r}")


def _clean(value: Any, root: str) -> Any:
    """Show the temporary folder as ``<root>`` in a result."""
    if isinstance(value, str):
        return value.replace(root, ROOT)
    if isinstance(value, list):
        return [_clean(item, root) for item in value]
    return value


def run_script(ops: list[list[Any]]) -> list[Any]:
    """Run a script of operations on ``Database`` in a fresh temporary folder.

    Args:
        ops: The operations; the data folder starts as ``<root>/data``, the provider
            as ``None`` and the compression level as 9.

    Returns:
        ``{"value": result}`` or ``{"error": [class, message]}`` per operation.
    """
    root = tempfile.mkdtemp(prefix="eos-database-")
    settings: dict[str, Any] = {"folder": Path(root, "data"), "provider": None, "level": 9}
    out: list[Any] = []
    try:
        with _configuration(settings):
            _reset_singletons()
            state: dict[str, Any] = {"db": Database()}
            for op in ops:
                try:
                    value = _run_op(state, root, settings, op)
                    if op[0] in ("stats", "storage_path", "tree"):
                        value = _clean(value, root)
                    outcome: Any = {"value": value}
                except Exception as error:
                    outcome = {"error": [type(error).__name__, str(error).replace(root, ROOT)]}
                out.append(outcome)
            asyncio.run(state["db"].close())
            SQLiteDatabase().close()
            _reset_singletons()
    finally:
        shutil.rmtree(root)
    return out


# ---------------------------------------------------------------- scripts


def _key(hour: int, minute: int = 0) -> bytes:
    """Return the key of a date-time of 2024-06-15 in UTC."""
    return f"2024-06-15T{hour:02d}:{minute:02d}:00+00:00".encode()


def _value(seed: int, size: int = 24) -> bytes:
    """Return a value of ``size`` bytes made from ``seed``."""
    return bytes((seed * 37 + index * 11) % 256 for index in range(size))


def _records(hours: range, seed: int = 0) -> list[list[bytes]]:
    """Return ``[key, value]`` lists of the given hours."""
    return [[_key(hour), _value(hour + seed)] for hour in hours]


def _looks(namespace: Optional[str] = None) -> list[list[Any]]:
    """Return the operations that look at the database and its data."""
    return [
        ["is_open"],
        ["provider_id"],
        ["storage_path"],
        ["compression_level"],
        ["compression"],
        ["iterate", None, None, namespace, False],
        ["count", None, None, namespace],
        ["range", namespace],
        ["get_metadata", namespace],
    ]


def _hand_made_scripts() -> list[tuple[str, list[list[Any]]]]:
    """Return the scripts written by hand, with their descriptions."""
    every_provider: list[list[Any]] = [
        *_looks(),
        ["save", _records(range(3)), None],
        ["stats", None],
        ["provider", "SQLite"],
        ["is_open"],
        ["provider_id"],
        ["save", _records(range(2, 6), 1), None],
        *_looks(),
        ["stats", None],
        ["provider", "NoDB"],
        *_looks(),
        ["provider", "SQLite"],
        *_looks(),
        ["provider", None],
        *_looks(),
        ["tree"],
    ]
    namespaces: list[list[Any]] = []
    for provider in ("SQLite", None):
        namespaces += [
            ["provider", provider],
            ["open", "first"],
            ["save", _records(range(2)), None],
            ["save", _records(range(1, 4), 2), "second"],
            ["set_metadata", b"of second", "second"],
            ["set_metadata", b"of the default", None],
            *_looks(),
            *_looks("second"),
            *_looks("first"),
            ["delete", [_key(1), _key(9)], "second"],
            ["count", "UNBOUND_START", "UNBOUND_END", "second"],
            ["count", _key(1), None, None],
            ["iterate", None, _key(1), "second", True],
            ["flush", "third"],
            ["stats", "second"],
            ["stats", None],
            ["ensure_open", "fourth"],
            ["close"],
            ["is_open"],
            ["close"],
            ["get_metadata", None],
            ["ensure_open", None],
            ["iterate", None, None, None, True],
            ["close"],
        ]
    invalid: list[list[Any]] = [
        ["provider", "Postgres"],
        ["open", None],
        ["is_open"],
        ["provider_id"],
        ["provider", "SQLite"],
        ["save", _records(range(2)), None],
        ["provider", "sqlite"],
        ["save", _records(range(2, 4)), None],
        ["count", None, None, None],
        ["close"],
        ["is_open"],
        ["provider_id"],
        ["provider", "SQLite"],
        ["count", None, None, None],
        ["provider", ""],
        ["ensure_open", None],
        ["is_open"],
    ]
    compression: list[list[Any]] = []
    for provider in (None, "SQLite"):
        compression += [
            ["provider", provider],
            ["open", None],
            ["level", 9],
            ["compression_level"],
            ["compression"],
            ["serialize", b"a pickled record" * 4, 1718446830.5],
            ["level", 0],
            ["compression_level"],
            ["compression"],
            ["serialize", b"a pickled record", 0.0],
            ["level", 4],
            ["serialize", b"", 1e9],
            ["deserialize", b"plain"],
            ["deserialize", b"\x1f\x8b"],
            ["deserialize", b"\x1f\x8bnot gzip"],
        ]
    compression += [
        ["level", 6],
        ["provider", "SQLite"],
        ["compression_level"],
        ["serialize", b"x", 5.0],
        ["deserialize", gzip.compress(b"x", mtime=5)],
    ]
    reset: list[list[Any]] = [
        ["provider", "SQLite"],
        ["save", _records(range(3)), "kept"],
        ["reset"],
        ["is_open"],
        ["provider_id"],
        ["storage_path"],
        ["iterate", None, None, "kept", False],
        ["is_open"],
        ["save", _records(range(3, 5)), "kept"],
        ["reset"],
        ["reset"],
        ["close"],
        ["count", None, None, "kept"],
        ["close"],
    ]
    folders: list[list[Any]] = [
        ["provider", "SQLite"],
        ["folder", "first"],
        ["save", _records(range(2)), None],
        ["folder", "second"],
        ["storage_path"],
        ["save", _records(range(2, 3)), None],
        ["iterate", None, None, None, False],
        ["stats", None],
        ["close"],
        ["iterate", None, None, None, False],
        ["tree"],
        ["close"],
        ["provider", "NoDB"],
        ["storage_path"],
    ]
    in_the_way: list[list[Any]] = [
        ["write", "file", b"a file"],
        ["folder", "file/data"],
        ["provider", "SQLite"],
        ["open", None],
        ["is_open"],
        ["provider_id"],
        ["folder", "data"],
        ["open", None],
        ["is_open"],
        ["close"],
        ["is_open"],
        ["provider_id"],
        ["folder", "file/data"],
        ["count", None, None, None],
        ["is_open"],
        ["tree"],
    ]
    return [
        ("every provider in turn, and the records each keeps", every_provider),
        ("namespaces passed on to each backend, open and close", namespaces),
        ("providers Database does not know", invalid),
        ("compression level and serialization of each backend", compression),
        ("reset_instance while a backend is open", reset),
        ("the data folder changes while a backend is open", folders),
        ("a file in the way of the storage folder", in_the_way),
    ]


#: The operations of the random scripts and their weights.
_RANDOM_OPS = (
    ["provider"] * 3
    + ["save"] * 4
    + ["delete", "iterate", "count", "range"] * 2
    + [
        "set_metadata",
        "get_metadata",
        "open",
        "close",
        "reset",
        "folder",
        "level",
        "stats",
        "is_open",
        "flush",
    ]
)


def _random_script(rng: random.Random) -> list[list[Any]]:
    """Return a random script: providers, folders and records changing at random."""
    namespaces: list[Optional[str]] = [None, None, "a", "b"]
    keys = [_key(hour, minute) for hour in range(6) for minute in (0, 30)]
    ops: list[list[Any]] = []
    for _ in range(rng.randrange(20, 45)):
        name = rng.choice(_RANDOM_OPS)
        ns = rng.choice(namespaces)
        if name == "provider":
            ops.append(["provider", rng.choice(["SQLite", "NoDB", None])])
        elif name == "save":
            chosen = sorted(rng.sample(keys, rng.randrange(1, 5)))
            ops.append(["save", [[key, rng.randbytes(rng.randrange(0, 40))] for key in chosen], ns])
        elif name == "delete":
            ops.append(["delete", rng.sample(keys, rng.randrange(1, 4)), ns])
        elif name == "iterate":
            ops.append(["iterate", rng.choice([None, *keys]), None, ns, rng.random() < 0.3])
        elif name == "count":
            ops.append(["count", None, rng.choice([None, "UNBOUND_END", *keys]), ns])
        elif name == "set_metadata":
            ops.append(["set_metadata", rng.choice([None, rng.randbytes(12)]), ns])
        elif name == "folder":
            ops.append(["folder", rng.choice(["data", "other"])])
        elif name == "level":
            ops.append(["level", rng.choice([0, 1, 9])])
        elif name in ("close", "reset", "is_open"):
            ops.append([name])
        else:
            ops.append([name, ns])
    for folder in ("data", "other"):
        ops += [["provider", "SQLite"], ["folder", folder]]
        ops += [["iterate", None, None, ns, False] for ns in ("a", "b", None)]
    ops.append(["tree"])
    return ops


def record() -> list[Case]:
    """Record the golden cases of ``Database`` and ``DatabaseCommonSettings``."""
    hand = Case(
        "database/wrapper/database/run_script",
        run_script,
        "Database over each backend: scripts written by hand",
    )
    for description, ops in _hand_made_scripts():
        hand.call(description, ops)
    rng = random.Random(1508)  # noqa: S311 - seeded inputs, not secrets
    sweep = Case(
        "database/wrapper/database/run_script_random",
        run_script,
        "Database over each backend: random scripts",
    )
    for index in range(20):
        sweep.call(f"random script {index}", _random_script(rng))
    # The native build intentionally offers only SQLite and disabled persistence.
    # Exercise the original validator, computed field and serializers with that
    # provider list and native schema metadata, restoring them afterwards.
    extra = DatabaseCommonSettings.model_fields["provider"].json_schema_extra
    window = DatabaseCommonSettings.model_fields["initial_load_window_h"].json_schema_extra
    if not isinstance(extra, dict) or not isinstance(window, dict):
        raise TypeError("expected database schema metadata")
    with (
        mock.patch.object(database, "database_providers", ["SQLite", "NoDB"]),
        mock.patch.dict(extra, examples=["SQLite"]),
        mock.patch.dict(
            window,
            description=(
                "Hours of recent history to preload, measured back from the latest stored "
                "timestamp. Null uses 48 hours. Zero skips preloading. Older records remain "
                "available on demand."
            ),
        ),
    ):
        return [hand, sweep, *_settings_cases()]


# ---------------------------------------------------------------- settings


def validate(model: str, data: Any, kind: str) -> dict[str, Any]:
    """Validate ``data`` with the model named ``model`` and return the outcome.

    ``kind`` is ``python`` (``model_validate``), ``strict`` (``model_validate(strict=True)``),
    ``json`` (``model_validate_json`` of the text ``data``) or ``json_strict``.
    """
    cls = MODELS[model]
    try:
        if kind == "python":
            instance = cls.model_validate(decode(data, {}, MODELS))
        elif kind == "strict":
            instance = cls.model_validate(decode(data, {}, MODELS), strict=True)
        elif kind == "json":
            instance = cls.model_validate_json(data)
        else:
            instance = cls.model_validate_json(data, strict=True)
    except ValidationError as error:
        return {"error": error_outcome(error)}
    return {"ok": instance_outcome(instance, private=False)}


def assign(model: str, data: Any, field: str, value: Any) -> dict[str, Any]:
    """Validate ``data``, then assign ``value`` to the attribute ``field``."""
    instance = MODELS[model].model_validate(decode(data, {}, MODELS))
    outcome: dict[str, Any] = {"ok": True}
    try:
        setattr(instance, field, decode(value, {}, MODELS))
    except ValidationError as error:
        outcome = {"error": error_outcome(error)}
    outcome["state"] = instance_outcome(instance, private=False)
    return outcome


def dump(model: str, data: Any, options: dict[str, Any]) -> dict[str, Any]:
    """Validate ``data``, then return ``model_dump`` and ``model_dump_json`` with ``options``."""
    instance = MODELS[model].model_validate(decode(data, {}, MODELS))
    keywords = {key: decode(value, {}, MODELS) for key, value in options.items()}
    indent = keywords.pop("indent", None)
    python = attempt(lambda: encode(BaseModel.model_dump(instance, **keywords)))
    keywords.pop("mode", None)
    return {
        "python": python,
        "json": attempt(lambda: BaseModel.model_dump_json(instance, indent=indent, **keywords)),
    }


def describe(model: str) -> dict[str, Any]:
    """Return the field descriptions of the model named ``model`` and its configuration."""
    return describe_class(MODELS[model])


def _settings_cases() -> list[Case]:
    """Return the cases of ``DatabaseCommonSettings``."""
    model = "DatabaseCommonSettings"
    valid = Case(
        "database/wrapper/settings/validate",
        validate,
        "DatabaseCommonSettings: model_validate and model_validate_json",
    )
    inputs: list[tuple[str, Any]] = [
        ("defaults", {}),
        ("LMDB", {"provider": "LMDB"}),
        ("SQLite", {"provider": "SQLite"}),
        ("NoDB", {"provider": "NoDB"}),
        ("provider None", {"provider": None}),
        ("unknown provider", {"provider": "Postgres"}),
        ("provider in lower case", {"provider": "sqlite"}),
        ("empty provider", {"provider": ""}),
        ("provider not a str", {"provider": 5}),
        (
            "every field",
            {
                "provider": "SQLite",
                "compression_level": 0,
                "initial_load_window_h": 48,
                "keep_duration_h": 0,
                "autosave_interval_sec": 5,
                "compaction_interval_sec": 0,
                "batch_size": -3,
            },
        ),
        ("compression level too high", {"compression_level": 10}),
        ("compression level negative", {"compression_level": -1}),
        ("compression level a float", {"compression_level": 4.0}),
        ("compression level a fraction", {"compression_level": 4.5}),
        ("compression level text", {"compression_level": "7"}),
        ("windows negative", {"initial_load_window_h": -1, "keep_duration_h": -2}),
        ("windows None", {"initial_load_window_h": None, "keep_duration_h": None}),
        ("windows as the examples", {"initial_load_window_h": "48", "keep_duration_h": "none"}),
        ("autosave below 5", {"autosave_interval_sec": 4}),
        ("autosave None", {"autosave_interval_sec": None, "compaction_interval_sec": None}),
        ("compaction negative", {"compaction_interval_sec": -1}),
        ("batch size None", {"batch_size": None}),
        ("batch size huge", {"batch_size": ["int", str(10**30)]}),
        ("providers given", {"providers": ["list", "x"]}),
        ("extra field", {"unknown": 1}),
        ("several errors", {"provider": "x", "compression_level": 99, "autosave_interval_sec": 1}),
    ]
    for label, data in inputs:
        valid.call(label, model, data, "python")
        valid.call(label + " (strict)", model, data, "strict")
    for label, text in [
        ("json defaults", "{}"),
        ("json provider", '{"provider": "SQLite", "compression_level": 3}'),
        ("json retired provider", '{"provider": "LMDB"}'),
        ("json unknown provider", '{"provider": "Redis"}'),
        ("json level as text", '{"compression_level": "3"}'),
        ("json null provider", '{"provider": null, "batch_size": 7}'),
    ]:
        valid.call(label, model, text, "json")
        valid.call(label + " (strict)", model, text, "json_strict")

    assigned = Case(
        "database/wrapper/settings/assign",
        assign,
        "DatabaseCommonSettings: validate_assignment of each field",
    )
    for field, value in [
        ("provider", "LMDB"),
        ("provider", "SQLite"),
        ("provider", None),
        ("provider", "Invalid"),
        ("provider", 1),
        ("compression_level", 0),
        ("compression_level", 10),
        ("compression_level", "5"),
        ("initial_load_window_h", 12),
        ("initial_load_window_h", -12),
        ("keep_duration_h", None),
        ("autosave_interval_sec", 5),
        ("autosave_interval_sec", 0),
        ("compaction_interval_sec", None),
        ("batch_size", 1),
        ("batch_size", "many"),
    ]:
        assigned.call(f"{field} = {value!r}", model, {"provider": "NoDB"}, field, value)

    dumped = Case(
        "database/wrapper/settings/dump",
        dump,
        "DatabaseCommonSettings: model_dump and model_dump_json",
    )
    for label, data, options in [
        ("defaults", {}, {}),
        ("defaults in json mode", {}, {"mode": "json"}),
        ("set fields", {"provider": "SQLite", "keep_duration_h": 24}, {"indent": 2}),
        ("exclude unset", {"provider": "SQLite"}, {"exclude_unset": True}),
        (
            "exclude defaults",
            {"batch_size": 100, "compression_level": 3},
            {"exclude_defaults": True},
        ),
        ("exclude none", {}, {"exclude_none": True}),
        ("without computed", {}, {"exclude_computed_fields": True}),
    ]:
        dumped.call(label, model, data, options)

    described = Case(
        "database/wrapper/settings/describe",
        describe,
        "DatabaseCommonSettings: fields, computed fields, configuration and validators",
    )
    described.call("DatabaseCommonSettings", model)
    return [valid, assigned, dumped, described]
