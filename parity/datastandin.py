"""Stand-ins and the plain encoding for the golden cases of the data layer.

The data layer (``core/dataabc.py``, ``measurement/measurement.py``) reads the
configuration, the energy management and the database through ``get_config``,
``get_ems`` and ``get_database`` of ``core/coreabc.py``. ``stand_ins`` replaces them
for one call with plain objects built from a ``setup`` dict:

- ``timezone``: ``config.general.timezone`` (default ``None``);
- ``keep_duration_h``: ``config.database.keep_duration_h`` (default ``None``);
- ``configured``: the configured keys of ``ParityRecord`` (default ``None``);
- ``ems_start``: ``get_ems().start_datetime`` as ``[iso, zone]`` (default ``None``);
- ``measurement``: ``config.measurement`` fields (``keys``, ``channels``, ...);
- ``measurement_keys``, ``batteries``, ``heat_sources``: ``config.devices`` fields;
- ``thermal``: ``config.thermal`` (default ``None``);
- ``data_folder``: ``config.general.data_folder_path`` (a temporary folder when set).

The database is closed (``is_open`` false): the sequences keep their records in memory,
as with ``database.provider`` ``None``.

Values cross as plain JSON with ``encode``: date-times as ``{"dt": isoformat, "tz":
timezone_name}``, durations as ``{"duration": total_seconds}``, records as their
``model_dump``, series and arrays as columns (``series_columns``), dicts as lists of
pairs (their order counts), numpy scalars as the Python value they convert to.
Inputs use ``{"dt": [iso, zone]}`` for ``to_datetime(iso, in_timezone=zone)`` and
``{"duration": value}`` for ``to_duration(value)`` (``decode``).
"""

import contextlib
import datetime
import tempfile
from pathlib import Path
from types import SimpleNamespace
from typing import Any, ClassVar, Iterator, Optional

import numpy as np
import pandas as pd
from pydantic import BaseModel, Field, computed_field

from akkudoktoreos.core import coreabc, dataabc
from akkudoktoreos.core.dataabc import DataImportMixin, DataRecord, DataSequence
from akkudoktoreos.prediction.predictionabc import PredictionImportProvider
from akkudoktoreos.utils.datetimeutil import to_datetime, to_duration


class ParityRecord(DataRecord):
    """A record class with typed fields, a computed field and configured keys."""

    power_w: Optional[float] = Field(default=None, description="Power (W)")
    price_wh: Optional[float] = Field(
        default=None, json_schema_extra={"description": "Price per Wh"}
    )
    label: Optional[str] = Field(default=None, description="Label text")

    configured: ClassVar[Optional[list[str]]] = None

    @computed_field  # type: ignore[prop-decorator]
    @property
    def price_kwh(self) -> Optional[float]:
        """Price per kWh."""
        if self.price_wh is None:
            return None
        return self.price_wh * 1000.0

    @classmethod
    def configured_data_keys(cls) -> Optional[list[str]]:
        """The keys of ``setup["configured"]``."""
        return None if cls.configured is None else list(cls.configured)


class ParitySequence(DataSequence[ParityRecord]):
    """A sequence of ``ParityRecord`` in the database namespace ``Parity``."""

    records: list[ParityRecord] = Field(default_factory=list)

    def db_namespace(self) -> str:
        """The namespace."""
        return "Parity"


class ParityImport(DataImportMixin, ParitySequence):
    """A ``ParitySequence`` with the import methods of ``DataImportMixin``."""


class ParityPredictionImport(ParityImport):
    """A ``ParityImport`` whose imports remove the values they cover, as forecasts do."""

    _drop_covered_values = PredictionImportProvider._drop_covered_values


def decode(value: Any) -> Any:
    """The Python value of an input: ``{"dt": [iso, zone]}``, ``{"duration": x}``, else as is."""
    if isinstance(value, dict):
        if set(value) == {"dt"}:
            if value["dt"] is None:
                return None
            iso, zone = value["dt"]
            return to_datetime(iso, in_timezone=zone)
        if set(value) == {"duration"}:
            return to_duration(value["duration"])
        return {key: decode(item) for key, item in value.items()}
    if isinstance(value, list):
        return [decode(item) for item in value]
    return value


def series_columns(values: Any, dtype: str) -> dict[str, Any]:
    """The values of a series or array: floats with NaN, a mask of ``None``, or a list."""
    items = list(values)
    numeric = all(
        item is None or (isinstance(item, (int, float)) and not isinstance(item, bool))
        for item in items
    )
    if numeric and not dtype.startswith("int"):
        return {
            "dtype": dtype,
            "float": np.array([np.nan if item is None else item for item in items], dtype=float),
            "none": np.array([item is None for item in items], dtype=bool),
        }
    return {"dtype": dtype, "list": [encode(item) for item in items]}


def encode(value: Any) -> Any:  # noqa: PLR0911
    """The plain form of a result (see the module docstring)."""
    if isinstance(value, np.generic):
        return encode(value.item())
    if value is None or type(value) in (bool, int, float, str):
        return value
    if isinstance(value, (bool, int, float, str)):
        return str(value)
    if isinstance(value, datetime.datetime):
        tz = getattr(value, "timezone_name", None) or (
            None if value.tzinfo is None else str(value.tzinfo)
        )
        return {"dt": value.isoformat(), "tz": tz}
    if isinstance(value, datetime.timedelta):
        return {"duration": value.total_seconds()}
    if isinstance(value, BaseModel):
        return {"model": encode(value.model_dump())}
    if isinstance(value, pd.Series):
        stamps = pd.DatetimeIndex(value.index).to_numpy(dtype="datetime64[us]")
        index = stamps.astype(np.int64)
        return {
            "index": index,
            "name": value.name,
            **series_columns(value.tolist(), str(value.dtype)),
        }
    if isinstance(value, np.ndarray):
        return series_columns(value.tolist(), str(value.dtype))
    if isinstance(value, dict):
        return {"dict": [[encode(key), encode(item)] for key, item in value.items()]}
    if isinstance(value, (list, tuple)):
        return [encode(item) for item in value]
    if isinstance(value, (set, frozenset)):
        return {"set": sorted(encode(item) for item in value)}
    return {"repr": repr(value)}


def error(exception: BaseException) -> dict[str, Any]:
    """The outcome of an exception: class and ``str``."""
    return {"error": [type(exception).__name__, str(exception)]}


def _config(setup: dict[str, Any], folder: Optional[str]) -> Any:
    measurement = setup.get("measurement")
    return SimpleNamespace(
        general=SimpleNamespace(
            timezone=setup.get("timezone"),
            data_folder_path=None if folder is None else Path(folder),
        ),
        database=SimpleNamespace(
            provider=None,
            keep_duration_h=setup.get("keep_duration_h"),
            autosave_interval_sec=None,
            initial_load_window_h=None,
        ),
        measurement=measurement,
        devices=SimpleNamespace(
            measurement_keys=setup.get("measurement_keys"),
            batteries=setup.get("batteries"),
            heat_sources=setup.get("heat_sources"),
        ),
        thermal=setup.get("thermal"),
    )


class _ClosedDatabase:
    """``get_database()`` of a configuration without database provider."""

    is_open = False
    compression = False
    storage_path = None

    def __init__(self, count: int) -> None:
        self.count = count

    async def count_records(self, *args: Any, **kwargs: Any) -> int:
        """Count of persisted rows in the single queried compaction window."""
        return self.count


@contextlib.contextmanager
def stand_ins(setup: dict[str, Any], measurement: Any = None) -> Iterator[Any]:
    """Replace ``get_config``, ``get_ems`` and ``get_database`` for one call."""
    saved = (coreabc.get_config, coreabc.get_ems, coreabc.get_database)
    # The import mixin calls the function that its module imported.
    saved_import_config = dataabc.get_config
    saved_configured = ParityRecord.configured
    with contextlib.ExitStack() as stack:
        folder = None
        if setup.get("data_folder"):
            folder = stack.enter_context(tempfile.TemporaryDirectory())
        config = _config(setup, folder)
        if measurement is not None:
            config.measurement = measurement
        start = decode({"dt": setup.get("ems_start")})
        ems = SimpleNamespace(start_datetime=start)
        database = _ClosedDatabase(setup.get("compact_count", 0))
        try:
            coreabc.get_config = lambda *args, **kwargs: config
            dataabc.get_config = coreabc.get_config
            coreabc.get_ems = lambda *args, **kwargs: ems  # type: ignore[assignment]
            coreabc.get_database = lambda *args, **kwargs: database  # type: ignore[assignment]
            ParityRecord.configured = setup.get("configured")
            yield config
        finally:
            coreabc.get_config, coreabc.get_ems, coreabc.get_database = saved
            dataabc.get_config = saved_import_config
            ParityRecord.configured = saved_configured
