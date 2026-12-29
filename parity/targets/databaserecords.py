"""Golden cases of ``DatabaseRecordProtocolMixin`` of ``core/databaseabc.py``.

A script of operations runs on a sample sequence of sample records over a database
held in memory, which stands for the asynchronous ``Database`` of ``core/database.py``:
open, or closed as over ``NoDB``. After each operation the case holds its result (or
exception), the state the mixin keeps (records, index, sorted timestamps, load phase and
range, the dirty, new and deleted timestamps, the metadata), the stored keys and values
and the calls the mixin made to the database.

The clock is frozen at 2024-06-15T10:20:30.123456Z: ``to_datetime`` of
``databaseabc`` (the mixin calls it without an input, for now) gets that instant as its
input. ``to_duration`` of a text (the default compaction tiers) is an ``Interval`` that
starts at the real clock; only its seconds are recorded, which do not depend on it. The ``set`` iteration order of Python follows string hashes; the database logs the
items and keys of a save sorted, so that a case does not depend on the hash seed.
"""

import pickle
import random
import types
from contextlib import contextmanager
from typing import Any, Iterator, Optional, cast

import numpy as np
import pendulum

from akkudoktoreos.core import databaseabc
from akkudoktoreos.core.databaseabc import (
    DATABASE_METADATA_KEY,
    UNBOUND_END,
    UNBOUND_START,
    UNBOUND_WINDOW,
    DatabaseBackendABC,
    DatabaseRecordProtocolMixin,
    DatabaseTimestamp,
    _DatabaseTimestampUnbound,
)
from parity.case import Case
from parity.picklecodec import describe
from parity.targets import datetimeutil as dtu_target

FROZEN_NOW = pendulum.datetime(2024, 6, 15, 10, 20, 30, 123456, tz="UTC")


@contextmanager
def _frozen_clock() -> Iterator[None]:
    """Give ``to_datetime`` of the mixin module the frozen instant for a missing input."""
    real = databaseabc.to_datetime

    def frozen(date_input: Any = None, *args: Any, **kwargs: Any) -> Any:
        if date_input is None:
            date_input = FROZEN_NOW.in_timezone(pendulum.local_timezone())
        return real(date_input, *args, **kwargs)

    databaseabc.to_datetime = frozen
    try:
        yield
    finally:
        databaseabc.to_datetime = real


class SampleRecord:
    """A record of a date-time and a value."""

    __slots__ = ("date_time", "value")

    def __init__(self, date_time: Any = None, value: Any = None) -> None:
        """Set the fields."""
        self.date_time = date_time
        self.value = value

    def __getitem__(self, key: str) -> Any:
        """Return a field."""
        if key == "date_time":
            return self.date_time
        if key == "value":
            return self.value
        raise KeyError(key)

    def model_dump(self) -> dict[str, Any]:
        """Return the fields."""
        return {"date_time": self.date_time, "value": self.value}

    def __eq__(self, other: object) -> bool:
        """Compare the fields."""
        if not isinstance(other, SampleRecord):
            return NotImplemented
        return bool(self.date_time == other.date_time and self.value == other.value)

    __hash__ = None  # type: ignore[assignment]

    def __repr__(self) -> str:
        """Show the fields."""
        return f"SampleRecord(date_time={self.date_time!r}, value={self.value!r})"


class MemoryDatabase:
    """The ``Database`` the mixin awaits, in memory, with a log of the calls."""

    def __init__(self, is_open: bool, opens: bool) -> None:
        """Start empty."""
        self.data: dict[Optional[str], dict[bytes, bytes]] = {}
        self.metadata: dict[Optional[str], bytes] = {}
        self.is_open = is_open
        self.opens = opens
        self.compression = False
        self.storage_path = "/memory/db"
        self.log: list[Any] = []
        self.failures: dict[str, list[str]] = {}

    def _call(self, entry: list[Any]) -> None:
        self.log.append(entry)
        failure = self.failures.pop(entry[0], None)
        if failure is not None:
            raise {"RuntimeError": RuntimeError, "OSError": OSError, "ValueError": ValueError}[
                failure[0]
            ](failure[1])

    def serialize_data(self, data: bytes) -> bytes:
        """No compression."""
        return data

    def deserialize_data(self, data: bytes) -> bytes:
        """``DatabaseBackendABC.deserialize_data``."""
        return DatabaseBackendABC.deserialize_data(self, data)  # type: ignore[arg-type]

    async def open(self, *, namespace: Optional[str] = None) -> None:
        """Open, if this database opens."""
        self._call(["open", namespace])
        if self.opens:
            self.is_open = True

    async def set_metadata(
        self, metadata: Optional[bytes], *, namespace: Optional[str] = None
    ) -> None:
        """Store or delete the metadata."""
        self._call(["set_metadata", metadata, namespace])
        if metadata is None:
            self.metadata.pop(namespace, None)
        else:
            self.metadata[namespace] = metadata

    async def get_metadata(self, *, namespace: Optional[str] = None) -> Optional[bytes]:
        """Return the metadata."""
        self._call(["get_metadata", namespace])
        return self.metadata.get(namespace)

    async def save_records(
        self, records: list[tuple[bytes, bytes]], *, namespace: Optional[str] = None
    ) -> int:
        """Store the records."""
        items = list(records)
        self._call(["save_records", [list(item) for item in sorted(items)], namespace])
        data = self.data.setdefault(namespace, {})
        for key, value in items:
            data[key] = value
        return len(items)

    async def delete_records(self, keys: list[bytes], *, namespace: Optional[str] = None) -> int:
        """Delete the records."""
        keys = list(keys)
        self._call(["delete_records", sorted(keys), namespace])
        data = self.data.get(namespace, {})
        deleted = 0
        for key in keys:
            if key in data:
                del data[key]
                deleted += 1
        return deleted

    def _select(self, namespace: Optional[str], start_key: Any, end_key: Any) -> list[bytes]:
        out = []
        for key in sorted(self.data.get(namespace, {})):
            if key == DATABASE_METADATA_KEY:
                continue
            if start_key is not None and key < start_key:
                continue
            if end_key is not None and key >= end_key:
                continue
            out.append(key)
        return out

    async def iterate_records(
        self,
        start_key: Any = None,
        end_key: Any = None,
        *,
        namespace: Optional[str] = None,
        reverse: bool = False,
    ) -> Any:
        """Yield the records in the bounds."""
        self._call(["iterate_records", _bound(start_key), _bound(end_key), namespace, reverse])
        keys = self._select(namespace, start_key, end_key)
        if reverse:
            keys.reverse()
        data = self.data.get(namespace, {})
        for key in keys:
            yield key, data[key]

    async def count_records(
        self, start_key: Any = None, end_key: Any = None, *, namespace: Optional[str] = None
    ) -> int:
        """Count the records in the bounds."""
        self._call(["count_records", _bound(start_key), _bound(end_key), namespace])
        return len(self._select(namespace, start_key, end_key))

    async def get_key_range(
        self, *, namespace: Optional[str] = None
    ) -> tuple[Optional[bytes], Optional[bytes]]:
        """Return the smallest and the largest key."""
        self._call(["get_key_range", namespace])
        keys = self._select(namespace, None, None)
        if not keys:
            return None, None
        return keys[0], keys[-1]

    async def get_backend_stats(self, *, namespace: Optional[str] = None) -> dict[str, Any]:
        """Return the statistics of the backend."""
        self._call(["get_backend_stats", namespace])
        return {
            "backend": "memory",
            "namespace": namespace,
            "records": len(self._select(namespace, None, None)),
        }


def _bound(bound: Any) -> Any:
    if isinstance(bound, _DatabaseTimestampUnbound):
        return {"sentinel": str(bound)}
    return bound


class SampleSequence(DatabaseRecordProtocolMixin):
    """A sequence of sample records."""

    def __init__(self, setup: dict[str, Any]) -> None:
        """Set up the sequence of a script."""
        self.records: list[SampleRecord] = []
        self.database = MemoryDatabase(setup["open"], setup["opens"])
        self.config = types.SimpleNamespace(database=types.SimpleNamespace(**setup["config"]))
        self._namespace = setup["namespace"]
        self._keys = setup["keys"]
        self._tiers = setup.get("tiers")
        self.arrays: list[Any] = []

    @classmethod
    def record_class(cls) -> type:
        """Return the record class."""
        return SampleRecord

    def db_namespace(self) -> str:
        """Return the namespace, or raise as the mixin does."""
        if self._namespace is None:
            return super().db_namespace()
        return self._namespace

    @property
    def record_keys_writable(self) -> list[str]:
        """Return the keys of the script."""
        return list(self._keys)

    def db_compact_tiers(self) -> list[tuple[Any, Any]]:
        """Return the tiers of the script, else those of the mixin."""
        if self._tiers is None:
            return super().db_compact_tiers()
        return [(_duration(a), _duration(b)) for a, b in self._tiers]

    async def key_to_array(
        self,
        key: str,
        start_datetime: Any = None,
        end_datetime: Any = None,
        interval: Any = None,
        fill_method: Any = None,
        resample_method: Any = "mean",
        dropna: bool = True,
        boundary: Any = "context",
        align_to_interval: bool = False,
    ) -> Any:
        """Return the mean of each interval of the window (``None`` for an empty one)."""
        self.arrays.append(
            [
                key,
                dtu_target.encode(start_datetime),
                dtu_target.encode(end_datetime),
                interval.total_seconds(),
                fill_method,
                resample_method,
                dropna,
                boundary,
                align_to_interval,
            ]
        )
        if key != "value":
            raise KeyError(key)
        step = int(interval.total_seconds())
        start = int(start_datetime.timestamp())
        end = int(end_datetime.timestamp())
        bucket = (start // step) * step
        while bucket < start:
            bucket += step
        out: list[Any] = []
        while bucket < end:
            values = []
            for record in self.records:
                if record.date_time is None or record.value is None:
                    continue
                epoch = int(record.date_time.timestamp())
                if bucket <= epoch < bucket + step:
                    values.append(record.value)
            # A plain left fold (``sum`` of floats compensates, of numpy floats not).
            total = 0.0
            for item in values:
                total = total + float(item)
            out.append(np.float64(total / len(values)) if values else None)
            bucket += step
        return out


# ---------------------------------------------------------------- descriptions


def _ts(desc: Any) -> Any:
    if desc is None:
        return None
    if desc == "UNBOUND_START":
        return UNBOUND_START
    if desc == "UNBOUND_END":
        return UNBOUND_END
    return DatabaseTimestamp(desc)


def _ts_out(value: Any) -> Any:
    if value is None:
        return None
    if isinstance(value, _DatabaseTimestampUnbound):
        return repr(value)
    if type(value) is not DatabaseTimestamp:
        raise TypeError(f"not a DatabaseTimestamp: {type(value)}")
    return {"ts": str(value)}


def _duration(seconds: Any) -> Any:
    if isinstance(seconds, dict):
        return dtu_target.decode(seconds)
    return pendulum.duration(seconds=seconds)


def _window(desc: Any) -> Any:
    if desc is None:
        return None
    if desc == "unbound":
        return UNBOUND_WINDOW
    return _duration(desc)


def _value(value: Any) -> Any:
    if value is None:
        return None
    if isinstance(value, np.float64):
        return {"float64": float(value)}
    if isinstance(value, float):
        return {"float": value}
    raise TypeError(f"value of type {type(value)}")


def _value_in(desc: Any) -> Any:
    if desc is None:
        return None
    if isinstance(desc, dict) and "float64" in desc:
        return np.float64(desc["float64"])
    return float(desc)


def _record(record: Any) -> dict[str, Any]:
    return {
        "date_time": dtu_target.encode(record.date_time),
        "value": _value(record.value),
    }


def _position(seq: SampleSequence, record: Any) -> Any:
    if record is None:
        return None
    for index, item in enumerate(seq.records):
        if item is record:
            return {"at": index}
    return {"record": _record(record)}


def _stats(stats: dict[str, Any]) -> list[Any]:
    out = []
    for key, value in stats.items():
        if isinstance(value, dict):
            value = {"map": _stats(value)}
        elif isinstance(value, bool) or value is None or isinstance(value, (int, str)):
            pass
        else:
            raise TypeError(f"stat of type {type(value)}")
        out.append([key, value])
    return out


def _snapshot(seq: SampleSequence) -> dict[str, Any]:
    database = cast(MemoryDatabase, seq.database)
    state: dict[str, Any] = {
        "records": [_record(record) for record in seq.records],
        "initialized": bool(getattr(seq, "_db_initialized", False)),
    }
    if state["initialized"]:
        state.update(
            {
                "sorted": [str(ts) for ts in seq._db_sorted_timestamps],
                "index": [
                    [str(key), _position(seq, record)]
                    for key, record in sorted(seq._db_record_index.items())
                ],
                "phase": seq._db_load_phase.name,
                "loaded_range": (
                    None
                    if seq._db_loaded_range is None
                    else [_ts_out(ts) for ts in seq._db_loaded_range]
                ),
                "dirty": sorted(str(ts) for ts in seq._db_dirty_timestamps),
                "new": sorted(str(ts) for ts in seq._db_new_timestamps),
                "deleted": sorted(str(ts) for ts in seq._db_deleted_timestamps),
                "metadata": describe(seq._db_metadata),
                "storage_initialized": seq._db_storage_initialized,
                "open_attempted": seq._db_open_attempted,
            }
        )
    state["stored"] = {
        str(namespace): [[key, value] for key, value in sorted(data.items())]
        for namespace, data in sorted(database.data.items(), key=lambda item: str(item[0]))
    }
    state["stored_metadata"] = {
        str(namespace): value
        for namespace, value in sorted(database.metadata.items(), key=lambda item: str(item[0]))
    }
    state["is_open"] = database.is_open
    state["calls"] = database.log
    state["arrays"] = seq.arrays
    database.log = []
    seq.arrays = []
    return state


# ---------------------------------------------------------------- operations


def _filter(desc: Any) -> Any:
    if desc is None:
        return None
    if desc == "has_value":
        return lambda record: record.value is not None
    if desc == "raise":

        def refuse(record: Any) -> bool:
            raise ValueError("filter refused")

        return refuse
    if desc[0] == "gt":
        return lambda record: record.value is not None and record.value > desc[1]
    raise ValueError(f"unknown filter {desc}")


async def _iterate(seq: SampleSequence, start: Any, end: Any) -> list[Any]:
    return [_position(seq, record) async for record in seq.db_iterate_records(start, end)]


async def _run_op(seq: SampleSequence, op: list[Any]) -> Any:  # noqa: C901 - one branch per op
    name, args = op[0], op[1:]
    database = cast(MemoryDatabase, seq.database)
    if name == "init":
        return await seq._db_ensure_initialized()
    if name == "insert":
        dt, value, mark_dirty = args
        record = SampleRecord(dtu_target.decode(dt), _value_in(value))
        return await seq.db_insert_record(record, mark_dirty=mark_dirty)
    if name == "insert_many":
        for dt, value in args[0]:
            record = SampleRecord(dtu_target.decode(dt), _value_in(value))
            await seq.db_insert_record(record, mark_dirty=True)
        return None
    if name == "get":
        ts, window, record_filter = args
        found = await seq.db_get_record(
            _ts(ts), time_window=_window(window), record_filter=_filter(record_filter)
        )
        return _position(seq, found)
    if name == "prev":
        return _ts_out(await seq.db_previous_timestamp(_ts(args[0]), *map(_filter, args[1:])))
    if name == "next":
        return _ts_out(await seq.db_next_timestamp(_ts(args[0]), *map(_filter, args[1:])))
    if name == "delete":
        return await seq.db_delete_records(_ts(args[0]), _ts(args[1]))
    if name == "iterate":
        return await _iterate(seq, _ts(args[0]), _ts(args[1]))
    if name == "mark_dirty":
        return await seq.db_mark_dirty_record(seq.records[args[0]])
    if name == "set_value":
        seq.records[args[0]].value = _value_in(args[1])
        return None
    if name == "retime":
        seq.records[args[0]].date_time = dtu_target.decode(args[1])
        return None
    if name == "save":
        return await seq.db_save_records()
    if name == "count":
        return await seq.db_count_records()
    if name == "range":
        return [_ts_out(ts) for ts in await seq.db_timestamp_range()]
    if name == "stats":
        return _stats(await seq.db_get_stats())
    if name == "vacuum":
        return await seq.db_vacuum(keep_hours=args[0], keep_timestamp=_ts(args[1]))
    if name == "compact":
        tiers = None if args[0] is None else [(_duration(a), _duration(b)) for a, b in args[0]]
        return await seq.db_compact(tiers)
    if name == "compact_tier":
        return await seq._db_compact_tier(_duration(args[0]), _duration(args[1]))
    if name == "generate":
        interval = None if args[2] is None else _duration(args[2])
        return [_ts_out(ts) for ts in seq.db_generate_timestamps(_ts(args[0]), args[1], interval)]
    if name == "load":
        return await seq.db_load_records(_ts(args[0]), _ts(args[1]))
    if name == "load_full":
        return await seq._db_load_full()
    if name == "load_initial_window":
        return await seq._db_load_initial_window(_ts(args[0]))
    if name == "ensure_loaded":
        return await seq._db_ensure_loaded(
            _ts(args[0]), _ts(args[1]), center_timestamp=_ts(args[2])
        )
    if name == "search_window":
        return [_ts_out(ts) for ts in seq._search_window(_ts(args[0]), _window(args[1]))]
    if name == "range_covered":
        return seq._db_range_covered(_ts(args[0]), _ts(args[1]))
    if name == "extend":
        return [_ts_out(ts) for ts in await seq._extend_boundaries(_ts(args[0]), _ts(args[1]))]
    if name == "get_compact_state":
        return _ts_out(seq._db_get_compact_state(_duration(args[0])))
    if name == "set_compact_state":
        return await seq._db_set_compact_state(_duration(args[0]), _ts(args[1]))
    if name == "keep_duration":
        return dtu_target.encode(seq.db_keep_duration())
    if name == "compact_tiers":
        # ``to_duration`` of a text is an ``Interval`` from the real clock: the seconds only.
        return [[a.total_seconds(), b.total_seconds()] for a, b in seq.db_compact_tiers()]
    if name == "reset":
        return seq._db_reset_state()
    if name == "config":
        setattr(seq.config.database, args[0], args[1])
        return None
    if name == "set_open":
        database.is_open = args[0]
        return None
    if name == "fail":
        database.failures[args[0]] = [args[1], args[2]]
        return None
    if name == "store":
        dt, value = args
        record = SampleRecord(dtu_target.decode(dt), _value_in(value))
        key = DatabaseTimestamp.from_datetime(record.date_time).encode("utf-8")
        data = pickle.dumps(record.model_dump(), protocol=pickle.HIGHEST_PROTOCOL)
        database.data.setdefault(seq.db_namespace(), {})[key] = data
        return None
    if name == "store_raw":
        database.data.setdefault(args[0], {})[args[1]] = args[2]
        return None
    if name == "store_metadata":
        database.metadata[args[0]] = args[1]
        return None
    raise ValueError(f"unknown operation {name}")


def run_script(setup: dict[str, Any], ops: list[list[Any]]) -> list[Any]:
    """Run the operations of a script; each step is its outcome and the state after it."""
    import asyncio

    seq = SampleSequence(setup)
    steps: list[Any] = []
    with _frozen_clock():
        for op in ops:
            try:
                outcome: Any = {"value": asyncio.run(_run_op(seq, op))}
            except Exception as error:
                outcome = {"error": [type(error).__name__, str(error)]}
            steps.append({"outcome": outcome, "state": _snapshot(seq)})
    return steps


# ---------------------------------------------------------------- scripts


def _dt(*fields: int, tz: str = "UTC") -> dict[str, Any]:
    zone: dict[str, Any] = {"type": "Timezone", "key": tz}
    return {"kind": "datetime", "class": "pendulum", "fields": list(fields), "tz": zone}


def _setup(**changes: Any) -> dict[str, Any]:
    setup: dict[str, Any] = {
        "open": True,
        "opens": False,
        "namespace": "test",
        "keys": ["date_time", "value"],
        "config": {
            "provider": None,
            "compression_level": 0,
            "initial_load_window_h": None,
            "keep_duration_h": None,
            "autosave_interval_sec": 10,
        },
    }
    config = changes.pop("config", {})
    setup.update(changes)
    setup["config"].update(config)
    return setup


def _hour(day: int, hour: int, minute: int = 0, second: int = 0) -> dict[str, Any]:
    return _dt(2024, 3, day, hour, minute, second)


def _hand_made_scripts() -> list[tuple[str, dict[str, Any], list[list[Any]]]]:
    h = _hour
    berlin = _dt(2024, 3, 1, 13, 0, 0, tz="Europe/Berlin")
    scripts: list[tuple[str, dict[str, Any], list[list[Any]]]] = []
    scripts.append(
        (
            "insert, save, reload in a new phase",
            _setup(),
            [
                ["init"],
                ["insert", h(1, 10), 1.0, True],
                ["insert", h(1, 12), 3.0, True],
                ["insert", berlin, 2.0, True],
                ["insert", h(1, 11), 9.0, True],
                ["insert", h(1, 9), None, False],
                ["count"],
                ["range"],
                ["save"],
                ["save"],
                ["reset"],
                ["count"],
                ["iterate", None, None],
                ["get", "20240301T110000Z", None, None],
                ["stats"],
            ],
        )
    )
    scripts.append(
        (
            "records without a date-time and re-timed records",
            _setup(),
            [
                ["insert", None, 1.5, True],
                ["insert", h(1, 10), 1.0, True],
                ["retime", 0, h(1, 10, 30)],
                ["save"],
                ["retime", 0, h(1, 10)],
                ["save"],
                ["retime", 0, None],
                ["mark_dirty", 0],
                ["iterate", None, None],
            ],
        )
    )
    scripts.append(
        (
            "no namespace: NotImplementedError and the class name",
            _setup(namespace=None),
            [
                ["insert", None, 1.5, True],
                ["insert", h(1, 10), 1.0, True],
                ["set_open", False],
                ["insert", None, 1.5, True],
                ["insert", h(1, 10), 1.0, True],
                ["count"],
                ["save"],
                ["vacuum", None, None],
            ],
        )
    )
    scripts.append(
        (
            "closed database as over NoDB: memory only",
            _setup(open=False),
            [
                ["insert", h(1, 10), 1.0, True],
                ["insert", h(1, 10), 2.0, True],
                ["insert", h(1, 12), 2.0, True],
                ["get", "20240301T110000Z", 3600, None],
                ["get", "20240301T110000Z", 7200, None],
                ["get", "20240301T110000Z", "unbound", "has_value"],
                ["prev", "20240301T120000Z"],
                ["next", "20240301T100000Z"],
                ["next", "20240301T120000Z"],
                ["save"],
                ["count"],
                ["stats"],
                ["delete", None, None],
                ["range"],
                ["compact", None],
                ["vacuum", 1, None],
            ],
        )
    )
    stored = [["store", h(1, hour), float(hour)] for hour in range(0, 24, 2)]
    scripts.append(
        (
            "stored records: neighbours, lazy loading and deletions",
            _setup(),
            [
                *stored,
                ["init"],
                ["prev", "20240301T050000Z"],
                ["next", "20240301T050000Z"],
                ["get", "20240301T050000Z", 3600, None],
                ["get", "20240301T050000Z", 7200, None],
                ["get", "20240301T070000Z", 7200, ["gt", 7.0]],
                ["prev", "20240301T000000Z"],
                ["next", "20240301T220000Z"],
                ["delete", "20240301T080000Z", "20240301T120000Z"],
                ["iterate", "20240301T060000Z", "20240301T140000Z"],
                ["load", None, None],
                ["count"],
                ["save"],
                ["count"],
                ["get", "20240301T090000Z", "unbound", None],
                ["get", "20240301T090000Z", 3600, "raise"],
                ["extend", "20240301T050000Z", "20240301T150000Z"],
                ["range_covered", "20240301T000000Z", "20240302T000000Z"],
            ],
        )
    )
    scripts.append(
        (
            "the initial window around the frozen clock",
            _setup(config={"initial_load_window_h": 48}),
            [
                ["store", _dt(2024, 6, 14, 0, 0, 0), 1.0],
                ["store", _dt(2024, 6, 15, 8, 0, 0), 2.0],
                ["store", _dt(2024, 6, 15, 12, 0, 0), 3.0],
                ["store", _dt(2024, 6, 18, 0, 0, 0), 4.0],
                ["store", _dt(2024, 6, 1, 0, 0, 0), 0.5],
                ["iterate", None, None],
                ["ensure_loaded", None, None, None],
                ["iterate", None, None],
                ["search_window", None, 3600],
                ["search_window", "20240615T000000Z", 0],
                ["search_window", "20240615T000000Z", -60],
                ["search_window", "UNBOUND_END", 60],
                ["search_window", "UNBOUND_END", "unbound"],
                ["load_initial_window", None],
            ],
        )
    )
    scripts.append(
        (
            "metadata: created, loaded, corrupt and compaction cutoffs",
            _setup(),
            [
                ["store_metadata", "test", pickle.dumps({"version": 7, "created": "x"})],
                ["init"],
                ["get_compact_state", 900],
                ["set_compact_state", 900, "20240301T000000Z"],
                ["get_compact_state", 900],
                ["get_compact_state", 3600],
                ["reset"],
                ["store_metadata", "test", b"not a pickle"],
                ["init"],
                ["reset"],
                ["store_metadata", "test", pickle.dumps({})],
                ["init"],
                ["reset"],
                ["store_metadata", "test", pickle.dumps([1, 2])],
                ["init"],
                ["get_compact_state", 900],
            ],
        )
    )
    scripts.append(
        (
            "records in memory before the database opens",
            _setup(open=False),
            [
                ["insert", h(1, 10), 1.0, True],
                ["insert", h(1, 12), 2.0, True],
                ["set_open", True],
                ["store", h(1, 8), 0.5],
                ["ensure_loaded", "20240301T100000Z", "20240301T110000Z", None],
                ["ensure_loaded", "20240301T110000Z", "20240301T120000Z", None],
                ["ensure_loaded", "20240301T103000Z", "20240301T113000Z", None],
                ["count"],
                ["save"],
            ],
        )
    )
    scripts.append(
        (
            "the configured provider opens the database once",
            _setup(open=False, opens=True, config={"provider": "SQLite"}),
            [["insert", h(1, 10), 1.0, True], ["save"], ["count"]],
        )
    )
    scripts.append(
        (
            "a failing open is not retried",
            _setup(open=False, opens=True, config={"provider": "SQLite"}),
            [
                ["fail", "open", "RuntimeError", "cannot open"],
                ["insert", h(1, 10), 1.0, True],
                ["save"],
                ["reset"],
                ["count"],
            ],
        )
    )
    scripts.append(
        (
            "database errors go on",
            _setup(),
            [
                ["insert", h(1, 10), 1.0, True],
                ["fail", "save_records", "OSError", "disk full"],
                ["save"],
                ["fail", "get_key_range", "ValueError", "broken"],
                ["range"],
                ["store_raw", "test", b"20240301T120000Z", b"\x1f\x8bnot gzip"],
                ["store_raw", "test", b"20240301T130000Z", b"\x80\x05garbage"],
                ["load", None, None],
            ],
        )
    )
    scripts.append(
        (
            "vacuum",
            _setup(config={"keep_duration_h": 5}),
            [
                ["insert_many", [[h(1, hour), float(hour)] for hour in range(12)]],
                ["save"],
                ["vacuum", None, None],
                ["vacuum", 3, None],
                ["vacuum", 0, None],
                ["insert", h(1, 3), 3.0, True],
                ["vacuum", None, "20240301T030000Z"],
                ["keep_duration"],
            ],
        )
    )
    scripts.append(
        (
            "vacuum with a record of the future and with two limits",
            _setup(),
            [
                ["insert_many", [[_dt(2024, 6, 15, hour, 20, 30), 1.0] for hour in range(3, 11)]],
                ["insert", _dt(2030, 1, 1, 0, 0, 0), 2.0, True],
                ["save"],
                ["vacuum", 5, "20240615T040000Z"],
                ["vacuum", 5, "20240615T080000Z"],
                ["compact_tier", 3600, 3600],
                ["get_compact_state", 3600],
                ["vacuum", 1, None],
                ["vacuum", 0, "20240615T080000Z"],
            ],
        )
    )
    scripts.append(
        (
            "the repeated hour of a clock change, stored in local time and in UTC",
            _setup(),
            [
                ["store", _dt(2024, 10, 27, 1, 30, 0, 250000, tz="Europe/Berlin"), 1.0],
                # Pickle drops the fold: both come back as the first 02:30, the keys differ.
                ["store", {**_dt(2024, 10, 27, 2, 30, 0, 5, tz="Europe/Berlin"), "fold": 0}, 2.0],
                ["store", {**_dt(2024, 10, 27, 2, 30, 0, 7, tz="Europe/Berlin"), "fold": 1}, 3.0],
                ["insert", {**_dt(2024, 10, 27, 2, 45, tz="Europe/Berlin"), "fold": 1}, 4.0, True],
                ["iterate", None, None],
                ["save"],
                ["mark_dirty", 2],
                ["save"],
                ["reset"],
                ["iterate", None, None],
            ],
        )
    )
    scripts.append(
        (
            "neighbours that a filter accepts",
            _setup(),
            [
                *[
                    ["store", h(1, hour), hour % 3 - 1.0 if hour % 4 else None]
                    for hour in range(12)
                ],
                ["prev", "20240301T090000Z", "has_value"],
                ["prev", "20240301T090000Z", ["gt", 0.5]],
                ["next", "20240301T030000Z", "has_value"],
                ["next", "20240301T030000Z", ["gt", 5.0]],
                ["prev", "20240301T000000Z", "has_value"],
                ["prev", "20240301T090000Z", "raise"],
                ["reset"],
                ["load", "20240301T060000Z", "20240301T080000Z"],
                ["prev", "20240301T060000Z", None],
                ["next", "20240301T080000Z", None],
            ],
        )
    )
    scripts.append(
        (
            "unreadable records stay in the database",
            _setup(),
            [
                ["store", h(1, 1), 1.0],
                ["store_raw", "test", b"20240301T020000Z", b"\x80\x05garbage"],
                ["store_raw", "test", b"20240301T030000Z", pickle.dumps({"unknown": 1})],
                ["store_raw", "test", b"20240301T040000Z", pickle.dumps({"value": 1.0})],
                ["store_raw", "test", b"no time", pickle.dumps({"date_time": None})],
                ["store", h(1, 5), 5.0],
                ["load", None, None],
                ["iterate", None, None],
                ["delete", None, "20240301T050000Z"],
                ["save"],
                ["vacuum", 0, None],
                ["insert", h(1, 2), 2.0, True],
                ["save"],
                ["reset"],
                ["iterate", None, None],
            ],
        )
    )
    scripts.append(
        (
            "a failed save stays pending",
            _setup(),
            [
                ["insert", h(1, 10), 1.0, True],
                ["insert", h(1, 11), 2.0, True],
                ["save"],
                ["delete", "20240301T110000Z", None],
                ["insert", h(1, 12), 3.0, True],
                ["set_value", 0, 1.5],
                ["mark_dirty", 0],
                ["fail", "save_records", "OSError", "disk full"],
                ["save"],
                ["fail", "delete_records", "OSError", "disk full"],
                ["save"],
                ["load", None, None],
                ["save"],
                ["save"],
            ],
        )
    )
    scripts.append(
        (
            "generate timestamps",
            _setup(),
            [
                ["generate", "20240331T000000Z", 5, None],
                ["generate", "20240331T000000Z", 3, 900],
                ["generate", "20240331T000000Z", 0, 900],
                ["generate", "20240331T000000Z", -1, 900],
                ["generate", "99991231T220000Z", 2, None],
                ["generate", "99991231T220000Z", 3, None],
                [
                    "generate",
                    "20240331T000000Z",
                    2,
                    {
                        "kind": "duration",
                        "class": "pendulum",
                        "seconds": 90,
                        "microseconds": 700000,
                    },
                ],
                ["compact_tiers"],
                ["keep_duration"],
            ],
        )
    )
    dense = [[_dt(2024, 6, 1, 0, 0, 0), 0.0]] + [
        [_dt(2024, 6, 1 + q // 96, (q // 4) % 24, (q % 4) * 15, 0), float(q)]
        for q in range(1, 96 * 15, 7)
    ]
    scripts.append(
        (
            "compaction of dense data, then again",
            _setup(),
            [
                ["insert_many", dense],
                ["save"],
                ["compact", None],
                ["count"],
                ["compact", None],
                ["insert", _dt(2024, 6, 20, 0, 0, 0), 1.0, True],
                ["compact", None],
                ["iterate", None, None],
            ],
        )
    )
    quarter_hours = [
        [_dt(2024, 6, 1 + q // 96, (q // 4) % 24, (q % 4) * 15, 0), None if q % 9 == 4 else q / 4]
        for q in range(0, 96 * 3)
        if q not in range(40, 52)
    ]
    scripts.append(
        (
            "compaction resamples dense data",
            _setup(keys=["value", "date_time", "missing"]),
            [
                ["insert_many", quarter_hours],
                ["save"],
                ["compact", [[7200, 3600]]],
                ["count"],
                ["iterate", "20240601T000000Z", "20240601T060000Z"],
                ["compact", [[7200, 3600], [86400, 10800]]],
                ["count"],
                ["get_compact_state", 10800],
            ],
        )
    )
    scripts.append(
        (
            "compaction of sparse data, aligned and misaligned",
            _setup(keys=["date_time", "value", "missing"]),
            [
                ["insert", _dt(2024, 6, 1, 0, 7, 0), 1.0, True],
                ["insert", _dt(2024, 6, 1, 0, 9, 0), None, True],
                ["insert", _dt(2024, 6, 1, 0, 13, 0), 5.0, True],
                ["insert", _dt(2024, 6, 3, 0, 0, 0), 2.0, True],
                ["insert", _dt(2024, 6, 20, 0, 0, 0), 3.0, True],
                ["save"],
                ["compact_tier", 14 * 86400, 3600],
                ["compact_tier", 14 * 86400, 3600],
                ["compact_tier", 7200, 0],
                ["compact", [[7200, 900]]],
                ["compact", []],
                ["get_compact_state", 3600],
            ],
        )
    )
    return scripts


def _random_script(rng: random.Random, opened: bool) -> list[list[Any]]:
    """A random script over a small set of instants (quarter hours of one day)."""

    def instant() -> dict[str, Any]:
        quarter = rng.randrange(40)
        minute = (quarter % 4) * 15 + (7 if rng.random() < 0.1 else 0)
        if rng.random() < 0.15:
            return _dt(2024, 3, 1, quarter // 4 + 1, minute, 0, tz="Europe/Berlin")
        return _dt(2024, 3, 1, quarter // 4, minute, 0)

    def ts() -> Any:
        roll = rng.random()
        if roll < 0.08:
            return None
        if roll < 0.12:
            return rng.choice(["UNBOUND_START", "UNBOUND_END"])
        quarter = rng.randrange(-2, 42)
        hour, minute = divmod(quarter * 15, 60)
        if hour < 0:
            return "20240229T233000Z"
        return f"202403{1 + hour // 24:02d}T{hour % 24:02d}{minute:02d}00Z"

    def value() -> Any:
        return None if rng.random() < 0.15 else float(rng.randrange(-20, 20)) / 4

    ops: list[list[Any]] = []
    for _ in range(rng.randrange(4, 12)):
        ops.append(["store", instant(), value()])
    # The internal methods read attributes that the first initialization sets.
    ops.append(["init"])
    for _ in range(rng.randrange(10, 30)):
        roll = rng.random()
        if roll < 0.25:
            ops.append(["insert", instant(), value(), rng.random() < 0.8])
        elif roll < 0.35:
            window = rng.choice([None, "unbound", 0, 900, 3600, 7200, 86400])
            target = ts()
            if target in (None, "UNBOUND_START", "UNBOUND_END"):
                target = "20240301T050000Z"
            ops.append(["get", target, window, rng.choice([None, None, "has_value", ["gt", 0.0]])])
        elif roll < 0.42:
            ops.append(["delete", ts(), ts()])
        elif roll < 0.5:
            ops.append(["iterate", ts(), ts()])
        elif roll < 0.6:
            ops.append(["save"])
        elif roll < 0.65:
            target = ts()
            if target in (None, "UNBOUND_START", "UNBOUND_END"):
                target = "20240301T050000Z"
            ops.append([rng.choice(["prev", "next"]), target])
        elif roll < 0.7:
            ops.append([rng.choice(["count", "range", "load_full"])])
        elif roll < 0.75:
            ops.append(["load", ts(), ts()])
        elif roll < 0.8:
            ops.append(["reset"])
        elif roll < 0.85:
            ops.append(["set_value", rng.randrange(3), value()])
            ops.append(["mark_dirty", rng.randrange(3)])
        elif roll < 0.9:
            ops.append(["vacuum", rng.choice([None, 0, 2, 6]), None])
        elif roll < 0.95:
            ops.append(["compact", rng.choice([None, [[3600, 900]], [[1800, 3600]]])])
        else:
            ops.append(["ensure_loaded", ts(), ts(), None])
    if not opened:
        ops = [op for op in ops if op[0] != "store"]
    return ops


def nodb_calls(namespace: Optional[str], data: bytes) -> list[Any]:
    """Return every method and property of ``NoDB``, with its outcome."""
    from akkudoktoreos.core.database import NoDB

    backend = NoDB()
    steps: list[Any] = []

    def step(name: str, function: Any) -> None:
        try:
            outcome: Any = {"value": function()}
        except Exception as error:
            outcome = {"error": [type(error).__name__, str(error)]}
        steps.append([name, outcome])

    step("provider_id", backend.provider_id)
    step("is_open", lambda: backend.is_open)
    step("storage_path", lambda: str(backend.storage_path))
    step("compression_level", lambda: backend.compression_level)
    step("compression", lambda: backend.compression)
    step("open", lambda: backend.open(namespace=namespace))
    step("default_namespace", lambda: backend.default_namespace)
    step("flush", lambda: backend.flush(namespace=namespace))
    step("set_metadata", lambda: backend.set_metadata(data, namespace=namespace))
    step("get_metadata", lambda: backend.get_metadata(namespace=namespace))
    step("save_records", lambda: backend.save_records([(data, data)], namespace=namespace))
    step("delete_records", lambda: backend.delete_records([data], namespace=namespace))
    step("iterate_records", lambda: list(backend.iterate_records(data, None, namespace=namespace)))
    step("count_records", lambda: backend.count_records(None, data, namespace=namespace))
    step("get_key_range", lambda: list(backend.get_key_range(namespace=namespace)))
    step("get_backend_stats", lambda: _stats(backend.get_backend_stats(namespace=namespace)))
    step("serialize_data", lambda: backend.serialize_data(data))
    step("deserialize_data", lambda: backend.deserialize_data(data))
    step("close", backend.close)
    return steps


def record() -> list[Case]:
    """Return the golden cases of the record mixin."""
    hand = Case(
        "database/records/mixin/run_script",
        run_script,
        "Scripts of operations of DatabaseRecordProtocolMixin over a database in "
        "memory: insert, get with windows and filters, neighbours, delete, iterate, "
        "save, count, range, statistics, vacuum, timestamps, the load phases, the "
        "metadata, compaction (dense and sparse) and the errors of records, of the "
        "database and of a missing namespace.",
    )
    for label, setup, ops in _hand_made_scripts():
        hand.call(label, setup, ops)
    sweep = Case(
        "database/records/mixin/run_script_each",
        run_script,
        "Random scripts of operations over stored and inserted records at the quarter "
        "hours of a day (some in Europe/Berlin, some off the quarter), over an open and "
        "a closed database.",
    )
    rng = random.Random(1401)  # noqa: S311 - seeded inputs, not secrets
    for index in range(60):
        opened = index % 4 != 3
        setup = _setup(open=opened)
        sweep.call(f"script {index}", setup, _random_script(rng, opened))
    nodb = Case(
        "database/records/nodb/nodb_calls",
        nodb_calls,
        "Every method and property of the NoDB backend of core/database.py: it stores "
        "nothing, is never open and does not compress.",
    )
    bad_crc = bytes.fromhex("1f8b08000000000002ff4b4c0200c241243502000000")
    gzip_bytes = bytes.fromhex("1f8b08000000000000ff4b4c02006d48839e02000000")
    for label, namespace, data in (
        ("default namespace", None, b"20240301T000000Z"),
        ("a namespace, gzip data", "prices", gzip_bytes),
        ("a namespace, gzip data with a bad CRC", "prices", bad_crc),
        ("a namespace, broken gzip data", "prices", b"\x1f\x8bxx"),
    ):
        nodb.call(label, namespace, data)
    return [hand, sweep, nodb]
