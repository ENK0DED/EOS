"""Golden cases of ``akkudoktoreos/prediction/elecpricecalibration.py``.

Values with dates cross in the form of ``parity/pydantictimecodec.py``. Larger inputs
cross in compact forms that the target and the replay expand in the same way:

- An **archive** is an encoded value, or the spec ``{"basis", "days", "start_us",
  "count", "base", "width", "pattern"}`` with optional ``"schema"`` (an encoded value,
  default ``1``) and ``"edits"``. Entry ``d`` has the key and ``model_day``
  ``days[d]``, ``model_month`` ``days[d][:7]``, ``issued_at``
  ``f"{days[d]}T06:00:00+00:00"``, ``origin`` ``"live"``, the hours
  ``(EPOCH + start_us[d] + i h).isoformat()`` for ``i < count[d]`` and the raw quantile of
  level ``k`` and hour ``i`` ``base[d] + pattern[i] + OFFSETS[k] * width[d]``. An edit
  ``[path, "set", value]`` sets ``archive[p0][p1]...`` to the decoded value (a new key goes
  last, an existing one keeps its place), ``[path, "del"]`` deletes it.
- **Hours** (``forecast_hours``) and the keys of **prices** are an encoded list or
  ``{"start_us", "count", "form"}``: the instants ``EPOCH + start_us + i h`` as
  ``datetime.datetime`` in ``datetime.timezone.utc`` (``"datetime"``) or as the text
  ``isoformat()`` of the instant in Europe/Berlin (``"berlin"``). Prices add
  ``"values"`` (float64, one per instant), ``"drop"`` (indices left out),
  ``"set"`` (``[index, encoded value]``) and ``"extra"`` (``[encoded key, encoded value]``
  added last; no key may equal another one).
- **Raw quantiles** are a float64 array of shape ``(rows, hours)`` or a list of float64
  arrays, given to the reference as lists of floats (``raw.tolist()`` of the engine).
- **Records** are ``{"days", "n4", "rows4", "n5", "rows5"}``: issue days (ISO text), the
  number of rows of lead day 4 and 5 per day and the rows ``(a, b, s)`` of all days in
  order, as float64 arrays of shape ``(n, 3)``.
- **Parameters** are ``None`` or ``[[lower4, upper4], [lower5, upper5]]``.
- An archive **result** is ``{"archive", "quantiles"}`` (``_archive_out``): the encoded
  archive with the ``raw_quantiles`` of each entry that holds five lists of floats of one
  length, under the levels in order, replaced by ``QUANTILES_MARK``, and those rows as
  float64 arrays of shape ``(5, hours)`` under the key of the entry.
"""

import datetime
import math
import sys
import zoneinfo
from typing import Any

import numpy as np

from akkudoktoreos.prediction import elecpricecalibration as cal
from akkudoktoreos.utils.datetimeutil import to_iso_date
from parity.case import Case
from parity.pydantictimecodec import decode, encode

UTC = datetime.timezone.utc
EPOCH = datetime.datetime(1970, 1, 1, tzinfo=UTC)
BERLIN = zoneinfo.ZoneInfo("Europe/Berlin")
US = 1_000_000
HOUR_US = 3600 * US
OFFSETS = (-1.0, -0.5, 0.0, 0.5, 1.0)
PATTERN_LENGTH = 100
QUANTILES_MARK = "<raw quantiles in the result's quantiles>"


# --------------------------------------------------------------------------------------
# The compact forms
# --------------------------------------------------------------------------------------


def _instant(us: int) -> datetime.datetime:
    return EPOCH + datetime.timedelta(microseconds=us)


def _edit(archive: Any, path: list[Any], op: str, value: Any = None) -> None:
    target = archive
    for part in path[:-1]:
        target = target[part]
    if op == "set":
        target[path[-1]] = decode(value, {})
    else:
        del target[path[-1]]


def _archive(spec: Any) -> Any:
    if not (isinstance(spec, dict) and "days" in spec):
        return decode(spec, {})
    schema = decode(spec["schema"], {}) if "schema" in spec else 1
    archive: dict[str, Any] = {
        "schema_version": schema,
        "basis_version": spec["basis"],
        "entries": {},
    }
    pattern = spec["pattern"]
    for d, day in enumerate(spec["days"]):
        start, count = int(spec["start_us"][d]), int(spec["count"][d])
        base, width = float(spec["base"][d]), float(spec["width"][d])
        archive["entries"][day] = {
            "model_day": day,
            "model_month": day[:7],
            "issued_at": f"{day}T06:00:00+00:00",
            "origin": "live",
            "hours_utc": [_instant(start + i * HOUR_US).isoformat() for i in range(count)],
            "raw_quantiles": {
                level: [base + float(pattern[i]) + OFFSETS[k] * width for i in range(count)]
                for k, level in enumerate(cal.LEVELS)
            },
        }
    for edit in spec.get("edits", []):
        _edit(archive, *edit)
    return archive


def _instants(spec: Any) -> list[Any]:
    if not (isinstance(spec, dict) and "start_us" in spec):
        return list(decode(spec, {}))
    start = int(spec["start_us"])
    instants = [_instant(start + i * HOUR_US) for i in range(int(spec["count"]))]
    if spec["form"] == "berlin":
        return [t.astimezone(BERLIN).isoformat() for t in instants]
    return list(instants)


def _hours(spec: Any) -> list[Any]:
    return _instants(spec)


def _prices(spec: Any) -> Any:
    if not (isinstance(spec, dict) and "values" in spec):
        return decode(spec, {})
    values: list[Any] = [float(v) for v in spec["values"]]
    for index, value in spec.get("set", []):
        values[index] = decode(value, {})
    dropped = set(spec.get("drop", []))
    items = [(t, v) for i, (t, v) in enumerate(zip(_instants(spec), values)) if i not in dropped]
    items += [(decode(k, {}), decode(v, {})) for k, v in spec.get("extra", [])]
    prices = dict(items)
    if len(prices) != len(items):
        raise RuntimeError("the keys of the prices must differ")
    return prices


def _raw(raw: Any) -> Any:
    if isinstance(raw, np.ndarray):
        return raw.tolist()
    return [row.tolist() if isinstance(row, np.ndarray) else decode(row, {}) for row in raw]


def _records(spec: Any) -> dict[Any, Any]:
    records: dict[Any, Any] = {}
    i4 = i5 = 0
    for d, day in enumerate(spec["days"]):
        n4, n5 = int(spec["n4"][d]), int(spec["n5"][d])
        rows4 = [tuple(float(x) for x in row) for row in spec["rows4"][i4 : i4 + n4]]
        rows5 = [tuple(float(x) for x in row) for row in spec["rows5"][i5 : i5 + n5]]
        records[to_iso_date(day)] = {4: rows4, 5: rows5}
        i4, i5 = i4 + n4, i5 + n5
    return records


def _record_columns(records: dict[Any, Any]) -> dict[str, Any]:
    days = [day.isoformat() for day in records]
    columns: dict[str, Any] = {"days": days}
    for n in cal.CALIBRATED_HORIZONS:
        rows = [row for value in records.values() for row in value[n]]
        columns[f"n{n}"] = np.array([len(value[n]) for value in records.values()], np.int64)
        columns[f"rows{n}"] = np.array(rows, dtype=float).reshape(len(rows), 3)
    return columns


def _archive_out(archive: Any) -> dict[str, Any]:
    """The archive encoded, raw quantiles of five float lists of one length as arrays.

    Such an entry's ``raw_quantiles`` is replaced by ``QUANTILES_MARK`` in ``archive`` and
    its rows are ``quantiles[key]`` (shape ``(5, hours)``); the rest is encoded as it is.
    """
    quantiles: dict[str, Any] = {}
    copy = dict(archive) if isinstance(archive, dict) else archive
    entries = copy.get("entries") if isinstance(copy, dict) else None
    if isinstance(entries, dict):
        entries = dict(entries)
        copy["entries"] = entries
        for key, entry in entries.items():
            q = entry.get("raw_quantiles") if isinstance(entry, dict) else None
            if (
                isinstance(key, str)
                and isinstance(q, dict)
                and list(q) == list(cal.LEVELS)
                and all(type(row) is list for row in q.values())
                and len({len(row) for row in q.values()}) == 1
                and all(type(v) is float for row in q.values() for v in row)
            ):
                quantiles[key] = np.array(list(q.values()), dtype=float).reshape(5, -1)
                entries[key] = {**entry, "raw_quantiles": QUANTILES_MARK}
    return {"archive": encode(copy), "quantiles": quantiles}


def _parameters(parameters: Any) -> Any:
    if parameters is None:
        return None
    return {4: tuple(parameters[0]), 5: tuple(parameters[1])}


def _parameters_out(parameters: Any) -> Any:
    if parameters is None:
        return None
    return [list(parameters[4]), list(parameters[5])]


# --------------------------------------------------------------------------------------
# Wrappers
# --------------------------------------------------------------------------------------


def sort(values: np.ndarray) -> np.ndarray:
    """``sorted`` of the floats, as ``_quantile`` sorts its sample."""
    return np.array(sorted(values.tolist()), dtype=float)


def quantile(values: np.ndarray, probability: float, upper: bool) -> Any:
    """``_quantile`` of a list of floats."""
    return cal._quantile(values.tolist(), probability, upper)


def new_archive(basis_version: str) -> Any:
    """``new_archive``, its result encoded."""
    return encode(cal.new_archive(basis_version))


def archive_raw(
    archive: Any,
    raw_q: Any,
    forecast_hours: Any,
    model_day: Any,
    basis_version: str,
    model_month: str,
    issued_at: Any,
    origin: str,
) -> Any:
    """``archive_raw``: whether it added an entry and the archive after it, encoded."""
    value = _archive(archive)
    added = cal.archive_raw(
        value,
        _raw(raw_q),
        _hours(forecast_hours),
        decode(model_day, {}),
        basis_version=basis_version,
        model_month=model_month,
        issued_at=decode(issued_at, {}),
        origin=origin,
    )
    return {"added": added, **_archive_out(value)}


def archive_raw_kept(
    archive: Any,
    raw_q: Any,
    forecast_hours: Any,
    model_day: Any,
    basis_version: str,
    model_month: str,
    issued_at: Any,
    origin: str,
) -> Any:
    """``archive_raw`` that raises: its exception and the archive after it, encoded.

    The exception as ``{"type", "message"}`` under ``raised``, ``None`` if the call returns.
    """
    value = _archive(archive)
    raised: Any = None
    try:
        cal.archive_raw(
            value,
            _raw(raw_q),
            _hours(forecast_hours),
            decode(model_day, {}),
            basis_version=basis_version,
            model_month=model_month,
            issued_at=decode(issued_at, {}),
            origin=origin,
        )
    except Exception as error:  # noqa: BLE001 - the exception is part of the result
        raised = {"type": type(error).__name__, "message": str(error)}
    return {"raised": raised, **_archive_out(value)}


def observed_entries(
    archive: Any, known_prices: Any, basis_version: str, model_day: Any, window_days: Any
) -> Any:
    """``observed_entries``, its records in columns."""
    records = cal.observed_entries(
        _archive(archive),
        _prices(known_prices),
        basis_version=basis_version,
        model_day=decode(model_day, {}),
        window_days=window_days,
    )
    return _record_columns(records)


def fit_parameters(
    records: Any, model_day: Any, window_days: Any, mode: str, outward_only: bool
) -> Any:
    """``fit_parameters`` of records in columns: the parameters and the diagnostics."""
    parameters, diagnostics = cal.fit_parameters(
        _records(records),
        decode(model_day, {}),
        window_days=window_days,
        mode=mode,
        outward_only=outward_only,
    )
    return {"parameters": _parameters_out(parameters), "diagnostics": encode(diagnostics)}


def apply_parameters(
    raw_q: Any, forecast_hours: Any, model_day: Any, parameters: Any, mode: str
) -> Any:
    """``apply_parameters``: the quantiles as a float64 array."""
    result = cal.apply_parameters(
        _raw(raw_q), _hours(forecast_hours), decode(model_day, {}), _parameters(parameters),
        mode=mode,
    )  # fmt: skip
    return np.array(result, dtype=float).reshape(len(result), -1)


def adjust_bounds(
    lower: float, upper: float, inner_lower: float, inner_upper: float, parameters: Any, mode: str
) -> Any:
    """``adjust_bounds`` of floats."""
    return list(
        cal.adjust_bounds(lower, upper, inner_lower, inner_upper, tuple(parameters), mode=mode)
    )


def apply(
    raw_q: Any,
    forecast_hours: Any,
    model_day: Any,
    archive: Any,
    known_prices: Any,
    basis_version: str,
    window_days: Any,
    mode: str,
    outward_only: bool,
) -> Any:
    """``apply``: the quantiles as a float64 array and the diagnostics, encoded."""
    result, diagnostics = cal.apply(
        _raw(raw_q),
        _hours(forecast_hours),
        decode(model_day, {}),
        _archive(archive),
        _prices(known_prices),
        basis_version=basis_version,
        window_days=window_days,
        mode=mode,
        outward_only=outward_only,
    )
    return {
        "quantiles": np.array(result, dtype=float).reshape(len(result), -1),
        "diagnostics": encode(diagnostics),
    }


# --------------------------------------------------------------------------------------
# Inputs
# --------------------------------------------------------------------------------------


def _list(items: Any) -> list[Any]:
    """An encoded list of encoded items."""
    return ["list", *items]


def _span(day: str) -> tuple[int, int]:
    hours = cal._hours(to_iso_date(day))
    # Whole UTC hours: the timestamp of the pendulum date-time is exact.
    return int(hours[0].timestamp()) * US, len(hours)


def _hours_spec(day: str, form: str = "datetime") -> dict[str, Any]:
    start, count = _span(day)
    return {"start_us": start, "count": count, "form": form}


def _days(last: str, count: int) -> list[str]:
    end = to_iso_date(last)
    return [end.subtract(days=count - 1 - i).isoformat() for i in range(count)]


def _spec(
    seed: int, days: list[str], basis: str = "b1", width: tuple[float, float] = (1.0, 8.0)
) -> dict[str, Any]:
    rng = np.random.default_rng(seed)
    spans = [_span(day) for day in days]
    return {
        "basis": basis,
        "days": days,
        "start_us": np.array([s for s, _ in spans], np.int64),
        "count": np.array([c for _, c in spans], np.int64),
        "base": rng.normal(8.0, 3.0, len(days)),
        "width": rng.uniform(*width, len(days)),
        "pattern": rng.normal(0.0, 2.0, PATTERN_LENGTH),
    }


def _price_spec(
    seed: int, first: str, last: str, form: str = "datetime", scale: float = 6.0
) -> dict[str, Any]:
    start, _ = _span(first)
    end_start, end_count = _span(last)
    count = (end_start - start) // HOUR_US + end_count
    rng = np.random.default_rng(seed)
    return {
        "start_us": start,
        "count": count,
        "form": form,
        "values": rng.normal(9.0, scale, count),
    }


def _raw_for(seed: int, day: str, width: float = 4.0) -> np.ndarray:
    _, count = _span(day)
    rng = np.random.default_rng(seed)
    centre = rng.normal(9.0, 3.0, count)
    return np.array([centre + offset * width for offset in OFFSETS])


def _record_spec(seed: int, last: str, count: int, rows: int = 6) -> dict[str, Any]:
    rng = np.random.default_rng(seed)
    total = count * rows
    return {
        "days": _days(last, count),
        "n4": np.full(count, rows, np.int64),
        "rows4": np.column_stack(
            [rng.normal(1.0, 3.0, total), rng.normal(-1.0, 3.0, total), rng.uniform(2, 9, total)]
        ),
        "n5": np.full(count, rows, np.int64),
        "rows5": np.column_stack(
            [rng.normal(0.5, 4.0, total), rng.normal(-0.5, 4.0, total), rng.uniform(2, 9, total)]
        ),
    }


def _small_archive(day: str, basis: str = "b1") -> Any:
    return _spec(7, [day], basis)


# --------------------------------------------------------------------------------------
# Cases
# --------------------------------------------------------------------------------------


def _sort_case() -> Case:
    case = Case(
        "elecprice/calibration/sort",
        sort,
        "sorted() of floats with NaN in many places and lengths across the runs and merges "
        "of CPython's sort (binary insertion, galloping, descending runs, equal keys).",
    )
    rng = np.random.default_rng(11)
    for n in (0, 1, 2, 3, 5, 31, 32, 33, 63, 64, 65, 100, 127, 128, 129, 257, 600):
        values = rng.normal(0.0, 1.0, n)
        case.call(f"{n} normal", values.copy())
        for share in (0.02, 0.2, 0.6):
            with_nan = values.copy()
            with_nan[rng.random(n) < share] = np.nan
            case.call(f"{n} normal, {share} NaN", with_nan)
        if n > 2:
            runs = np.sort(values)
            runs[n // 3 :] = runs[n // 3 :][::-1]
            runs[n // 2] = np.nan
            case.call(f"{n} two runs, NaN in the descending", runs)
            ties = rng.integers(0, 4, n).astype(float)
            ties[rng.random(n) < 0.1] = np.nan
            case.call(f"{n} ties and NaN", ties)
            down = -np.sort(values)
            down[::7] = np.nan
            case.call(f"{n} descending, NaN every 7th", down)
            gallop = np.concatenate([np.sort(rng.normal(0, 1, n)), np.sort(rng.normal(5, 1, n))])
            gallop[n // 4 :: n // 2 + 1] = np.nan
            case.call(f"{2 * n} two sorted blocks with NaN", gallop)
    for n in (50, 200, 1000):
        signed = rng.choice([0.0, -0.0, 1.0, -1.0], n)
        case.call(f"{n} signed zeros and ones, stability", signed)
        signed_nan = signed.copy()
        signed_nan[rng.random(n) < 0.05] = np.nan
        case.call(f"{n} signed zeros and ones with NaN", signed_nan)
    # Runs of seeded lengths: several runs stay pending until the final collapse.
    for seed in range(8):
        runs_rng = np.random.default_rng(200 + seed)
        parts = []
        for length in runs_rng.integers(5, 400, 14):
            part = np.sort(runs_rng.normal(0.0, 1.0, length))
            parts.append(part[::-1] if runs_rng.random() < 0.3 else part)
        joined = np.concatenate(parts)
        joined[runs_rng.random(len(joined)) < 0.03] = np.nan
        case.call(f"runs of seeded lengths {seed}", joined)
    zeros = np.array([0.0, -0.0, 0.0, -0.0, np.nan, -0.0, 0.0])
    case.call("signed zeros and NaN", zeros)
    case.call("NaN first", np.array([np.nan, 2.0, 1.0]))
    case.call("NaN middle", np.array([2.0, np.nan, 1.0]))
    case.call("infinities", np.array([np.inf, -np.inf, np.nan, 0.0, np.inf, -1.0]))
    return case


def _quantile_case() -> Case:
    case = Case(
        "elecprice/calibration/quantile",
        quantile,
        "_quantile of the lower (floor) and upper (ceil) ranks at the clamps, empty "
        "samples and samples with NaN.",
    )
    rng = np.random.default_rng(12)
    for n in (0, 1, 2, 8, 9, 10, 11, 19, 1000, 1319):
        values = rng.normal(0.0, 1.0, n)
        for probability in (0.1, 0.9, 0.0, 1.0, 0.5):
            for upper in (False, True):
                case.call(f"{n}, p={probability}, upper={upper}", values.copy(), probability, upper)
        if n > 2:
            with_nan = values.copy()
            with_nan[rng.random(n) < 0.3] = np.nan
            case.call(f"{n} with NaN, lower", with_nan, 0.1, False)
            case.call(f"{n} with NaN, upper", with_nan.copy(), 0.9, True)
    # Ranks that are no int (math.floor and math.ceil raise) or far outside the sample.
    extremes = (
        math.nan, math.inf, -math.inf, 1e308, -1e308, sys.float_info.max, 1e30, -1e30,
        5e-324, -5e-324, -0.0, 2.0**53, -(2.0**63),
    )  # fmt: skip
    for probability in extremes:
        for upper in (False, True):
            case.call(f"[1, 2], p={probability!r}, upper={upper}", np.array([1.0, 2.0]),
                      probability, upper)  # fmt: skip
    # One ulp above and below a whole rank: (3 + 1) * p is 1 and 2.
    for whole in (0.25, 0.5):
        for probability in (math.nextafter(whole, 0.0), whole, math.nextafter(whole, 1.0)):
            for upper in (False, True):
                case.call(f"[1, 2, 3], p={probability!r}, upper={upper}",
                          np.array([1.0, 2.0, 3.0]), probability, upper)  # fmt: skip
    return case


def _new_archive_case() -> Case:
    case = Case("elecprice/calibration/new_archive", new_archive, "new_archive and its refusal.")
    case.call("named basis", "residual-load-v3")
    case.call("empty basis", "")
    return case


def _archive_raw_cases() -> list[Case]:  # noqa: PLR0915
    case = Case(
        "elecprice/calibration/archive_raw",
        archive_raw,
        "archive_raw at both clock changes, every refusal in the order of the checks, an "
        "existing day, ints, floats and other keys in the archive kept as they are.",
    )
    kept = Case(
        "elecprice/calibration/archive_raw_kept",
        archive_raw_kept,
        "The calls of archive_raw that raise, again: the exception and the archive after "
        "it, which is the archive before it.",
    )
    day = "2026-03-25"
    fall = "2026-10-21"
    plain = "2026-06-10"
    empty = encode(cal.new_archive("b1"))

    def call(label: str, archive: Any = empty, raw: Any = None, hours: Any = None,
             model_day: Any = plain, basis: str = "b1", month: str = "2026-06",
             issued: Any = "2026-06-10T08:30:00+02:00", origin: str = "live") -> None:  # fmt: skip
        raw = _raw_for(1, plain) if raw is None else raw
        hours = _hours_spec(plain) if hours is None else hours
        if case.call(label, archive, raw, hours, model_day, basis, month, issued, origin) is None:
            kept.call(label, archive, raw, hours, model_day, basis, month, issued, origin)  # fmt: skip

    call("plain day")
    call("spring forward, Berlin text", model_day=day, raw=_raw_for(2, day),
         hours=_hours_spec(day, "berlin"), issued="2026-03-25T08:30:00+01:00")  # fmt: skip
    call("fall back, basic date", model_day="20261021", raw=_raw_for(3, fall),
         hours=_hours_spec(fall), issued="2026-10-21T06:00:00Z")  # fmt: skip
    call("week date", model_day="2026-W43-3", raw=_raw_for(3, fall), hours=_hours_spec(fall))
    call("a date object", model_day=encode(to_iso_date(plain)))
    call("a stdlib date", model_day=encode(datetime.date(2026, 6, 10)))
    call("replay origin", origin="replay")
    call("unknown origin", origin="test")
    call("existing day kept", archive=_small_archive(plain))
    call("existing day, bad origin", archive=_small_archive(plain), origin="x")
    call("existing day, bad issued_at", archive=_small_archive(plain), issued="no time")
    call("other day added", archive=_small_archive("2026-06-09"))
    call("issued_at naive", issued="2026-06-10T08:30:00")
    call("issued_at a date-time", issued=encode(datetime.datetime(2026, 6, 10, 7, tzinfo=BERLIN)))
    call("issued_at a naive date-time", issued=encode(datetime.datetime(2026, 6, 10, 7)))
    call("issued_at a date", issued=encode(datetime.date(2026, 6, 10)))
    call("issued_at a time", issued=encode(datetime.time(7, 0)))
    call("issued_at an int", issued=5)
    call("issued_at None", issued=None)
    call("issued_at microseconds", issued="2026-06-10T08:30:00.25+02:00")
    call("issued_at bad text", issued="2026-06-10 noon")
    # The archive.
    call("not a dict", archive=encode([1]))
    call("schema 1.0", archive=encode({**cal.new_archive("b1"), "schema_version": 1.0}))
    call("schema True", archive=encode({**cal.new_archive("b1"), "schema_version": True}))
    call("schema 2", archive=encode({**cal.new_archive("b1"), "schema_version": 2}))
    call("schema text", archive=encode({**cal.new_archive("b1"), "schema_version": "1"}))
    call("no schema", archive=encode({"basis_version": "b1", "entries": {}}))
    call("other basis", archive=empty, basis="b2")
    call("entries a list", archive=encode({**cal.new_archive("b1"), "entries": []}))
    call("no entries", archive=encode({"schema_version": 1, "basis_version": "b1"}))
    extra = {"note": 1.0, "schema_version": 1, "entries": {"x": [1, 2.0]}, "basis_version": "b1",
             "tail": {"1": 1, "1.0": 1.0}}  # fmt: skip
    call("keys before and after the entries", archive=encode(extra))
    # Every refusal leaves the archive as it was, in order and in numeric kinds.
    mixed = encode({**extra, 2: -0.0, float("nan"): 3, True: 1, "entries": {"x": [1, 2.0, -0]}})
    call("mixed keys, unknown origin", archive=mixed, origin="test")
    call("mixed keys, bad issued_at", archive=mixed, issued="noon")
    mixed_nan = _raw_for(1, plain)
    mixed_nan[2, 5] = np.nan
    call("mixed keys, a NaN", archive=mixed, raw=mixed_nan)
    call("mixed keys, other basis", archive=mixed, basis="b2")
    short = {**_hours_spec(plain), "count": _hours_spec(plain)["count"] - 1}
    call("mixed keys, hours short", archive=mixed, hours=short)
    call("mixed keys, model day text", archive=mixed, model_day="noon")
    # A NaN key equals nothing, not even itself: it keeps its place after the entries.
    nan_key = encode({**cal.new_archive("b1"), float("nan"): 3})
    call("a NaN key after the entries", archive=nan_key)
    call("a NaN key before the entries",
         archive=encode({float("nan"): 3, **cal.new_archive("b1")}))  # fmt: skip
    # The day.
    call("model day a date-time", model_day=encode(datetime.datetime(2026, 6, 10, tzinfo=UTC)))
    call("model day out of range", model_day="2026-02-29")
    call("model day an int", model_day=20260610)
    call("model day None", model_day=None)
    call("model day text", model_day="June")
    # The hours.
    start, count = _span(plain)
    call("one hour short", hours={"start_us": start, "count": count - 1, "form": "datetime"})
    call("one hour more", hours={"start_us": start, "count": count + 1, "form": "datetime"})
    call(
        "shifted by an hour",
        hours={"start_us": start + HOUR_US, "count": count, "form": "datetime"},
    )
    shifted = _list(encode(_instant(start + i * HOUR_US + 1)) for i in range(count))
    call("one microsecond late", hours=shifted)
    naive = _list(encode(_instant(start + i * HOUR_US).replace(tzinfo=None)) for i in range(count))
    call("naive hours", hours=naive)
    texts = _list(
        _instant(start + i * HOUR_US).isoformat().replace("+00:00", "Z") for i in range(count)
    )
    call("hours with Z", hours=texts)
    call("hours as dates", hours=_list(encode(datetime.date(2026, 6, 12)) for _ in range(count)))
    call("hours as ints", hours=_list(range(count)))
    call("no hours", hours=_list([]))
    # The quantiles.
    raw = _raw_for(1, plain)
    call("four rows", raw=raw[:4].copy())
    call("six rows", raw=np.vstack([raw, raw[-1:]]))
    call(
        "a short row",
        raw=[raw[0].copy(), raw[1].copy(), raw[2][:-1].copy(), raw[3].copy(), raw[4].copy()],
    )
    call("rows not ordered", raw=raw[::-1].copy())
    call("equal rows", raw=np.vstack([raw[2]] * 5))
    with_nan = raw.copy()
    with_nan[3, 5] = np.nan
    call("a NaN", raw=with_nan)
    with_inf = raw.copy()
    with_inf[4, 9] = np.inf
    call("an infinity", raw=with_inf)
    unordered_nan = with_nan.copy()
    unordered_nan[0, 0] = 1e9
    call("unordered and NaN", raw=unordered_nan)
    signed = raw.copy()
    signed[:, 0] = [-0.0, 0.0, -0.0, 0.0, -0.0]
    call("signed zeros", raw=signed)
    call("shape error before origin", raw=raw[:3].copy(), origin="bad")
    call("hours error before shape", raw=raw[:3].copy(), hours=_list([]))
    return [case, kept]


def _observed_case() -> Case:  # noqa: PLR0915
    case = Case(
        "elecprice/calibration/observed_entries",
        observed_entries,
        "observed_entries over seeded archives and prices: the window, entries left out for a "
        "missing or invalid price, malformed entries of every JSON kind, both clock changes.",
    )
    model_day = "2026-11-05"
    days = _days("2026-10-30", 12)
    spec = _spec(21, days)
    prices = _price_spec(22, days[0], days[-1])

    def call(label: str, archive: Any = spec, known: Any = prices, basis: str = "b1",
             day: Any = model_day, window: Any = 60) -> None:  # fmt: skip
        case.call(label, archive, known, basis, day, window)

    call("twelve days over the fall")
    call("no model day", day=None, window=None)
    call("no window", window=None)
    call("window of 3 days", window=3)
    call("window of 7.5 days", window=7.5)
    call("window of 8.0 days", window=8.0)
    call("model day a stdlib date", day=encode(datetime.date(2026, 11, 5)))
    call("model day one day earlier", day="2026-11-04")
    call("model day a date-time", day=encode(datetime.datetime(2026, 11, 5, tzinfo=UTC)))
    call("model day bad, no entries", archive=encode(cal.new_archive("b1")), day="bad")
    call("model day bad", day="bad")
    call("model day near year 1", archive={**spec, "days": spec["days"][:1]}, day="0001-01-03")
    call("prices in Berlin text", known={**prices, "form": "berlin"})
    call("other basis", basis="b2")
    call("no prices", known=encode({}))
    for label, index in (("first", 0), ("middle", 100), ("last", prices["count"] - 1)):
        call(f"{label} price missing", known={**prices, "drop": [index]})
    for label, value in (
        ("NaN", float("nan")), ("inf", float("inf")), ("True", True), ("None", None),
        ("int", 7), ("2**80", encode(2**80)), ("10**400", encode(10**400)), ("text", "7.0"),
    ):  # fmt: skip
        call(f"price {label}", known={**prices, "set": [[30, value]]})
    call(
        "missing price before an overflow",
        known={**prices, "drop": [29], "set": [[30, encode(10**400)]]},
    )
    call(
        "overflow before a missing price",
        known={**prices, "drop": [31], "set": [[30, encode(10**400)]]},
    )
    call("bad price key", known={**prices, "extra": [["noon", 1.0]]})
    call("bad price key, other basis", known={**prices, "extra": [["noon", 1.0]]}, basis="b2")
    call(
        "naive price key", known={**prices, "extra": [[encode(datetime.datetime(2026, 1, 1)), 1.0]]}
    )
    later = encode(_instant(prices["start_us"] + 30 * HOUR_US).astimezone(BERLIN).isoformat())
    call("a price given twice, the last NaN", known={**prices, "extra": [[later, float("nan")]]})
    fine = encode(_instant(prices["start_us"] + 30 * HOUR_US).isoformat())
    call("a missing price given as text", known={**prices, "drop": [30], "extra": [[fine, 3.5]]})

    def edited(*edits: Any, source: Any = spec) -> Any:
        return {**source, "edits": list(edits)}

    entry = days[5]
    call("entry a list", edited([["entries", entry], "set", encode([1])]))
    call("entry a text", edited([["entries", entry], "set", "x"]))
    call("entry day differs", edited([["entries", entry, "model_day"], "set", days[4]]))
    call("entry day missing", edited([["entries", entry, "model_day"], "del"]))
    call("entry day an int", edited([["entries", entry, "model_day"], "set", 5]))
    call("no hours", edited([["entries", entry, "hours_utc"], "del"]))
    for label, value in (
        ("an int", 5), ("None", None), ("a text", "ab"), ("a dict", encode({"a": 1})),
        ("a list of ints", encode([1, 2])), ("a list of lists", encode([[1]])),
        ("empty", encode([])), ("a float", 1.5), ("True", True),
    ):  # fmt: skip
        call(f"hours {label}", edited([["entries", entry, "hours_utc"], "set", value]))
    call("hour naive", edited([["entries", entry, "hours_utc", 3], "set", "2026-10-27T01:00:00"]))
    call(
        "hour shifted",
        edited([["entries", entry, "hours_utc", 3], "set", "2026-10-27T01:00:01+00:00"]),
    )
    call("an hour short", edited([["entries", entry, "hours_utc", -1], "del"]))
    call("bad key", edited([["entries", "noon"], "set", encode({"model_day": "noon"})]))
    call(
        "key a basic date",
        edited([["entries", "20261030"], "set", encode({"model_day": "20261030"})]),
    )
    q = ["entries", entry, "raw_quantiles"]
    call("no quantiles", edited([q, "del"]))
    for label, value in (
        ("a list", encode([1.0])), ("a text", "q"), ("an int", 3), ("None", None),
        ("an empty dict", encode({})),
    ):  # fmt: skip
        call(f"quantiles {label}", edited([q, "set", value]))
    call("no q10", edited([[*q, "0.1"], "del"]))
    call("no median is fine", edited([[*q, "0.5"], "del"]))
    call("median text is fine", edited([[*q, "0.5"], "set", "x"]))
    call("q90 short", edited([[*q, "0.9", -1], "del"]))
    call("q25 an int", edited([[*q, "0.25"], "set", 7]))
    for label, value in (
        ("text", "1.0"), ("NaN", float("nan")), ("True", True), ("None", None),
        ("int", 3), ("2**80", encode(2**80)), ("10**400", encode(10**400)),
        ("-0.0", -0.0), ("a list", encode([1.0])),
    ):  # fmt: skip
        call(f"q75 value {label}", edited([[*q, "0.75", 7], "set", value]))
    call("quantiles not ordered", edited([[*q, "0.1", 2], "set", 1e9]))
    call("quantiles equal", edited([[*q, "0.1", 2], "set", 0.0], [[*q, "0.25", 2], "set", 0.0],
                                   [[*q, "0.75", 2], "set", 0.0], [[*q, "0.9", 2], "set", 0.0]))  # fmt: skip
    call("bad entry outside the window is not read",
         edited([["entries", days[-1], "raw_quantiles"], "set", 3]), day="2026-11-04")  # fmt: skip
    call("bad entry inside the window",
         edited([["entries", days[-1], "raw_quantiles"], "set", 3]))  # fmt: skip
    call("bad entry without a price is not read",
         edited([["entries", entry, "raw_quantiles"], "set", 3]), {**prices, "drop": [24 * 5 + 30]})  # fmt: skip
    call("no quantiles without a price is not read",
         edited([["entries", entry, "raw_quantiles"], "del"]), {**prices, "drop": [24 * 5 + 30]})  # fmt: skip
    count = int(spec["count"][5])
    call("q10 a text of the right length",
         edited([[*q, "0.1"], "set", "1" * count]))  # fmt: skip
    call("q10 a dict of the right length",
         edited([[*q, "0.1"], "set", encode({str(i): 1.0 for i in range(count)})]))  # fmt: skip
    call("q10 a dict of int keys",
         edited([[*q, "0.1"], "set", encode({i: -100.0 for i in range(count)})]))  # fmt: skip
    twice = _spec(26, [*days, "20261030"])
    call("a day given twice, basic and extended text", twice)
    call(
        "a day given twice, the second not priced", twice, {**prices, "drop": [prices["count"] - 1]}
    )
    big = _spec(23, days, width=(1e307, 1.7e308))
    call("huge widths", big, {**prices, "values": prices["values"] * 1e300})
    spring_days = _days("2026-03-29", 10)
    call("over the spring", _spec(24, spring_days), _price_spec(25, spring_days[0], spring_days[-1]),
         day="2026-04-04", window=None)  # fmt: skip
    # Date and time objects inside the archive read as the typed arguments do.
    one = _spec(23, ["2026-03-25"])
    for label, value in (
        ("an hour a date", datetime.date(1970, 1, 1)),
        ("an hour a time", datetime.time(0, 0)),
        ("an hour an aware date-time", datetime.datetime(1970, 1, 1, tzinfo=UTC)),
        ("an hour a naive date-time", datetime.datetime(1970, 1, 1)),
    ):
        edits = [[["entries", "2026-03-25", "hours_utc", 0], "set", encode(value)]]
        call(label, {**one, "edits": edits}, encode({}), day=None, window=None)
    for label, key in (
        ("an entry key a date", datetime.date(1970, 1, 1)),
        ("an entry key a date-time", datetime.datetime(1970, 1, 1, tzinfo=UTC)),
    ):
        archive = {"schema_version": 1, "basis_version": "b1", "entries": {key: {}}}
        call(label, encode(archive), encode({}), day=None, window=None)
    return case


def _fit_case() -> Case:
    case = Case(
        "elecprice/calibration/fit_parameters",
        fit_parameters,
        "fit_parameters over seeded records: the policy checks, the closed window, the "
        "minimum of days, outward-only clamps, NaN from infinite rows, empty horizons.",
    )
    day = "2026-06-17"
    records = _record_spec(31, "2026-06-16", 70)

    def call(label: str, recs: Any = records, model_day: Any = day, window: Any = 60,
             mode: str = "additive", outward: bool = False) -> None:  # fmt: skip
        case.call(label, recs, model_day, window, mode, outward)

    for mode in ("additive", "normalized"):
        for window in (60, 120, 60.0):
            for outward in (False, True):
                call(f"{mode}, {window} days, outward {outward}", window=window, mode=mode,
                     outward=outward)  # fmt: skip
    for window in (59, 61, 0, True, 60.5, float("nan")):
        call(f"window {window}", window=window)
    call("mode other", mode="median")
    call("policy before the day", window=1, model_day="bad")
    call("model day bad", model_day="bad")
    call("model day a date-time", model_day=encode(datetime.datetime(2026, 6, 17, tzinfo=UTC)))
    call("no records", recs=_record_spec(32, day, 0))
    call("no records, bad day", recs=_record_spec(32, day, 0), model_day="bad")
    call("39 days", recs=_record_spec(33, "2026-06-11", 39))
    call("40 days", recs=_record_spec(33, "2026-06-11", 40))
    call("41 days ending a day late", recs=_record_spec(33, "2026-06-12", 41))
    call("model day near year 1", recs=_record_spec(34, "0001-02-20", 3), model_day="0001-01-03")
    call("model day near year 1, no records", recs=_record_spec(34, "0001-02-20", 0),
         model_day="0001-01-03")  # fmt: skip
    positive = _record_spec(35, "2026-06-16", 70)
    positive["rows4"][:, 0] = np.abs(positive["rows4"][:, 0]) + 1
    positive["rows5"][:, 1] = -np.abs(positive["rows5"][:, 1]) - 1
    call("outward clamps", positive, outward=True)
    call("outward clamps off", positive)
    nan = _record_spec(36, "2026-06-16", 70)
    nan["rows4"][::13] = [np.inf, -np.inf, np.inf]
    nan["rows5"][::29] = [np.inf, 1.0, np.inf]
    for mode in ("additive", "normalized"):
        for outward in (False, True):
            call(f"infinite rows, {mode}, outward {outward}", nan, mode=mode, outward=outward)
    zero = _record_spec(37, "2026-06-16", 70)
    zero["rows5"][100, 2] = 0.0  # day 16 of 70
    call("scale 0, normalized", zero, mode="normalized")
    call("scale 0, additive", zero)
    empty4 = _record_spec(38, "2026-06-16", 70)
    empty4["n4"][:] = 0
    empty4["rows4"] = np.zeros((0, 3))
    call("no rows of day 4", empty4)
    zeros = _record_spec(39, "2026-06-16", 70)
    zeros["rows4"][:, :2] = -0.0
    call("negative zeros, outward", zeros, outward=True)
    return case


def _apply_parameters_case() -> Case:
    case = Case(
        "elecprice/calibration/apply_parameters",
        apply_parameters,
        "apply_parameters at both clock changes, without parameters, for each mode and for "
        "corrections that cross the inner quantiles or overflow.",
    )
    for day, seed in (("2026-06-10", 41), ("2026-03-25", 42), ("2026-10-21", 43)):
        raw = _raw_for(seed, day)
        hours = _hours_spec(day)
        for mode in ("additive", "normalized", "other"):
            case.call(f"{day}, {mode}", raw, hours, day, [[-1.5, 2.0], [-3.0, 0.5]], mode)
        case.call(f"{day}, no parameters", raw, hours, day, None, "additive")
        case.call(f"{day}, inward", raw, hours, day, [[50.0, -50.0], [3.0, -3.0]], "normalized")
        case.call(
            f"{day}, overflow", raw * 1e306, hours, day, [[-1e300, 1.0], [0.0, 0.0]], "normalized"
        )
        case.call(f"{day}, NaN parameter", raw, hours, day, [[np.nan, 1.0], [0.0, 0.0]], "additive")
        case.call(
            f"{day}, NaN upper only", raw, hours, day, [[0.0, 0.0], [0.0, np.nan]], "additive"
        )
    narrow = _raw_for(44, "2026-06-10", 0.1)
    case.call("narrow, normalized floor", narrow, _hours_spec("2026-06-10"), "2026-06-10",
              [[-1.0, 1.0], [-1.0, 1.0]], "normalized")  # fmt: skip
    case.call("model day a date-time", narrow, _hours_spec("2026-06-10"),
              encode(datetime.datetime(2026, 6, 10, tzinfo=UTC)), None, "additive")  # fmt: skip
    case.call("model day out of range", [], _list([]), "2026-02-29", None, "additive")
    case.call("naive hour", [], _list(["2026-01-03T00:00:00"]), "2026-01-01", None, "additive")
    case.call("not ordered", narrow[::-1].copy(), _hours_spec("2026-06-10"), "2026-06-10",
              None, "additive")  # fmt: skip
    return case


def _adjust_bounds_case() -> Case:
    case = Case(
        "elecprice/calibration/adjust_bounds",
        adjust_bounds,
        "adjust_bounds per mode with corrections across the inner bounds, NaN, infinities, "
        "overflow and signed zeros.",
    )
    rng = np.random.default_rng(51)
    for i in range(40):
        lower, inner_lower, inner_upper, upper = np.sort(rng.normal(5.0, 4.0, 4)).tolist()
        parameters = rng.normal(0.0, 3.0, 2).tolist()
        for mode in ("additive", "normalized"):
            case.call(f"seeded {i}, {mode}", lower, upper, inner_lower, inner_upper,
                      parameters, mode)  # fmt: skip
    specials = [
        ("NaN lower", float("nan"), 1.0, 0.0, 0.5, [0.0, 0.0], "additive"),
        ("NaN parameter", 0.0, 1.0, 0.2, 0.5, [float("nan"), 0.0], "normalized"),
        ("infinite upper", 0.0, float("inf"), 0.2, 0.5, [0.0, 0.0], "additive"),
        ("infinite width", -1e308, 1e308, 0.0, 0.0, [-0.5, 0.5], "normalized"),
        ("overflow", -1e308, 1e308, 0.0, 0.0, [-1.0, 0.0], "additive"),
        ("signed zeros", -0.0, 0.0, 0.0, -0.0, [0.0, -0.0], "additive"),
        ("zeros normalized", 0.0, -0.0, -0.0, 0.0, [-0.0, 0.0], "normalized"),
        ("width below the floor", 1.0, 1.5, 1.1, 1.4, [-1.0, 1.0], "normalized"),
        ("NaN inner", 0.0, 1.0, float("nan"), float("nan"), [-1.0, 1.0], "additive"),
    ]
    for label, *args in specials:
        case.call(label, *args)
    return case


def _apply_case() -> Case:
    case = Case(
        "elecprice/calibration/apply",
        apply,
        "apply end to end over seeded 130-day archives and prices: ready and insufficient "
        "histories, each policy, the order of the errors, NaN corrections from infinite rows.",
    )
    day = "2026-10-21"
    days = _days("2026-10-15", 130)
    spec = _spec(61, days)
    prices = _price_spec(62, days[0], days[-1])
    raw = _raw_for(63, day)
    hours = _hours_spec(day)

    def call(label: str, archive: Any = spec, known: Any = prices, window: Any = 60,
             mode: str = "normalized", outward: bool = False, r: Any = raw, h: Any = hours,
             model_day: Any = day, basis: str = "b1") -> None:  # fmt: skip
        case.call(label, r, h, model_day, archive, known, basis, window, mode, outward)

    for mode in ("additive", "normalized"):
        for window in (60, 120):
            for outward in (False, True):
                call(f"{mode}, {window} days, outward {outward}", window=window, mode=mode,
                     outward=outward)  # fmt: skip
    call("window 60.0", window=60.0)
    call("window 90", window=90)
    call("mode other", mode="median")
    call("too few priced days", known={**prices, "drop": list(range(0, 24 * 100, 24))})
    call("other basis", basis="b2")
    call("bad raw with history", r=raw[:4].copy())
    call("bad hours, insufficient", h={**hours, "count": 3}, window=60, known=encode({}))
    call(
        "bad archive entry",
        {**spec, "edits": [[["entries", days[-20], "raw_quantiles"], "set", 3]]},
    )
    # Without a model day observed_entries reads every entry, and fit_parameters raises.
    call("model day None", model_day=None)
    call(
        "model day None, broken first entry",
        {**spec, "edits": [[["entries", days[0]], "set", {}]]},
        model_day=None,
    )
    call("spring day", model_day="2026-03-25", r=_raw_for(64, "2026-03-25"),
         h=_hours_spec("2026-03-25"), archive=_spec(65, _days("2026-03-19", 70)),
         known=_price_spec(66, _days("2026-03-19", 70)[0], "2026-03-19"))  # fmt: skip
    huge = _spec(67, days, width=(1e306, 1.7e308))
    huge_prices = {**prices, "values": prices["values"] * 1e306}
    for mode in ("additive", "normalized"):
        call(f"huge widths, {mode}", huge, huge_prices, mode=mode)
    return case


def record() -> list[Case]:
    """Record the cases of ``prediction/elecpricecalibration.py``."""
    return [
        _sort_case(),
        _quantile_case(),
        _new_archive_case(),
        *_archive_raw_cases(),
        _observed_case(),
        _fit_case(),
        _apply_parameters_case(),
        _adjust_bounds_case(),
        _apply_case(),
    ]
