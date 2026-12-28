"""Golden cases of the curves and the runtime evaluation of device profiles.

``akkudoktoreos.devices.profile.profilecurve``, ``batteryprofileruntime`` and the runtime
parts of ``batteryprofile`` and ``inverterprofile``: curve checks and lookups, the
reference interpolation of the battery limit maps, their precomputation onto dense grids,
the lookups of the compiled profiles and the compilation of both profile types.

Documents are passed as JSON text and validated with ``model_validate_json`` of their
model, as the profile store loads them; a model cannot be an argument of a case. The
documents and queries use random values with full mantissas from a seeded generator, next
to the bundled profiles of the package and hand-made edge cases (NaN axes, infinite
cutoffs, exact breakpoints, midpoints, half steps). Compiled objects are recorded as
plain dicts: a dataclass as its fields in order, an enum as its value, a tuple as a list;
``None`` of a lookup as NaN next to a ``none`` mark in sweeps.
"""

import dataclasses
import enum
import json
from pathlib import Path
from typing import Any, Mapping, Optional

import numpy as np

import akkudoktoreos
from akkudoktoreos.devices.profile import batteryprofileruntime as rt
from akkudoktoreos.devices.profile import inverterprofile as inv
from akkudoktoreos.devices.profile import profilecurve as pc
from akkudoktoreos.devices.profile.batteryprofile import BatteryProfileSettings, EfficiencyCurve
from parity.case import Case

SEED = 20261212
SWEEP = 64

PACKAGE_PROFILES = Path(akkudoktoreos.__file__).parent / "data" / "profile"


# ---------------------------------------------------------------------------------------
# Forms of the results
# ---------------------------------------------------------------------------------------


def form(value: Any) -> Any:
    """Return a compiled object as plain values: dataclass fields, enum values, lists."""
    if dataclasses.is_dataclass(value) and not isinstance(value, type):
        return {field.name: form(getattr(value, field.name)) for field in dataclasses.fields(value)}
    if isinstance(value, enum.Enum):
        return value.value
    if isinstance(value, tuple):
        return [form(item) for item in value]
    if isinstance(value, Mapping):
        return [[form(key), form(item)] for key, item in value.items()]
    return value


def _sweep_result(values: list[Optional[float]]) -> dict[str, np.ndarray]:
    """Return lookups as ``value`` (NaN for None) and ``none`` (True for None)."""
    return {
        "value": np.array([np.nan if v is None else v for v in values], dtype=float),
        "none": np.array([v is None for v in values], dtype=bool),
    }


# ---------------------------------------------------------------------------------------
# The wrappers of the cases
# ---------------------------------------------------------------------------------------


def reference_curve_lookup_each(
    x: list[float], y: list[float], interpolation: str, out_of_range: str, queries: np.ndarray
) -> dict[str, np.ndarray]:
    """``reference_curve_lookup`` once per query."""
    mode = pc.CurveInterpolation(interpolation)
    behavior = pc.OutOfRangeBehavior(out_of_range)
    return _sweep_result(
        [pc.reference_curve_lookup(x, y, mode, behavior, float(q)) for q in queries]
    )


def from_points(x: list[float], y: list[float], interpolation: str, out_of_range: str) -> Any:
    """``PrecomputedCurve.from_points`` of the named interpolation and behavior."""
    return form(
        pc.PrecomputedCurve.from_points(
            x, y, pc.CurveInterpolation(interpolation), pc.OutOfRangeBehavior(out_of_range)
        )
    )


def lookup_each(
    x: list[float], y: list[float], interpolation: str, out_of_range: str, queries: np.ndarray
) -> dict[str, np.ndarray]:
    """``PrecomputedCurve.lookup`` of a curve from ``from_points``, once per query."""
    curve = pc.PrecomputedCurve.from_points(
        x, y, pc.CurveInterpolation(interpolation), pc.OutOfRangeBehavior(out_of_range)
    )
    return _sweep_result([curve.lookup(float(q)) for q in queries])


def lookup(
    x: list[float], y: list[float], interpolation: str, out_of_range: str, query: float
) -> Optional[float]:
    """``PrecomputedCurve.lookup`` of one query."""
    curve = pc.PrecomputedCurve.from_points(
        x, y, pc.CurveInterpolation(interpolation), pc.OutOfRangeBehavior(out_of_range)
    )
    return curve.lookup(query)


def from_curve(curve: str) -> Any:
    """``PrecomputedEfficiencyCurve.from_curve`` of an ``EfficiencyCurve`` document."""
    compiled = rt.PrecomputedEfficiencyCurve.from_curve(EfficiencyCurve.model_validate_json(curve))
    return {
        "curve": form(compiled),
        "c_rate": list(compiled.c_rate),
        "efficiency": list(compiled.efficiency),
    }


def reference_efficiency_lookup_each(curve: str, c_rates: np.ndarray) -> dict[str, np.ndarray]:
    """``reference_efficiency_lookup`` once per C-rate."""
    document = EfficiencyCurve.model_validate_json(curve)
    return _sweep_result([rt.reference_efficiency_lookup(document, float(c)) for c in c_rates])


def lookup_efficiency_each(curve: str, c_rates: np.ndarray) -> dict[str, np.ndarray]:
    """``EfficiencyCurve.lookup`` once per C-rate."""
    document = EfficiencyCurve.model_validate_json(curve)
    return _sweep_result([document.lookup(float(c)) for c in c_rates])


def bracket_each(axis: list[float], xs: np.ndarray) -> dict[str, np.ndarray]:
    """``_bracket`` once per value."""
    results = [rt._bracket(axis, float(x)) for x in xs]
    return {
        "low": np.array([r[0] for r in results], dtype=np.int64),
        "high": np.array([r[1] for r in results], dtype=np.int64),
        "fraction": np.array([r[2] for r in results], dtype=float),
    }


def reference_limit_lookup_each(
    document: str, grid: str, temperatures: np.ndarray, socs: np.ndarray
) -> dict[str, np.ndarray]:
    """``reference_limit_lookup`` of the named limit map once per operating point."""
    doc = BatteryProfileSettings.model_validate_json(document)
    values = getattr(doc, grid).values
    return _sweep_result(
        [
            rt.reference_limit_lookup(doc, values, float(t), float(s))
            for t, s in zip(temperatures, socs)
        ]
    )


def reference_limit_lookup_axes(
    document: str,
    temperature_axis: list[float],
    soc_axis: list[float],
    temperature: float,
    soc: float,
) -> Optional[float]:
    """``reference_limit_lookup`` of the charge grid with the axes of the document replaced.

    ``Axes`` requires two points per axis, so a validated document never has an empty
    axis; the axes are replaced in the instance dict of the validated document to reach
    the branches of the lookup that touch an empty axis.
    """
    doc = BatteryProfileSettings.model_validate_json(document)
    doc.axes.__dict__["temperature_degC"] = temperature_axis
    doc.axes.__dict__["soc_percent"] = soc_axis
    return rt.reference_limit_lookup(doc, doc.charge_limit_crate.values, temperature, soc)


def reference_max_charge_crate_each(
    document: str, temperatures: np.ndarray, socs: np.ndarray
) -> dict[str, np.ndarray]:
    """``reference_max_charge_crate`` once per operating point."""
    doc = BatteryProfileSettings.model_validate_json(document)
    return _sweep_result(
        [rt.reference_max_charge_crate(doc, float(t), float(s)) for t, s in zip(temperatures, socs)]
    )


def reference_max_discharge_crate_each(
    document: str, temperatures: np.ndarray, socs: np.ndarray
) -> dict[str, np.ndarray]:
    """``reference_max_discharge_crate`` once per operating point."""
    doc = BatteryProfileSettings.model_validate_json(document)
    return _sweep_result(
        [
            rt.reference_max_discharge_crate(doc, float(t), float(s))
            for t, s in zip(temperatures, socs)
        ]
    )


def max_charge_crate_document_each(
    document: str, temperatures: np.ndarray, socs: np.ndarray
) -> dict[str, np.ndarray]:
    """``BatteryProfileSettings.max_charge_crate`` (the delegate) once per point."""
    doc = BatteryProfileSettings.model_validate_json(document)
    return _sweep_result(
        [doc.max_charge_crate(float(t), float(s)) for t, s in zip(temperatures, socs)]
    )


def max_discharge_crate_document_each(
    document: str, temperatures: np.ndarray, socs: np.ndarray
) -> dict[str, np.ndarray]:
    """``BatteryProfileSettings.max_discharge_crate`` (the delegate) once per point."""
    doc = BatteryProfileSettings.model_validate_json(document)
    return _sweep_result(
        [doc.max_discharge_crate(float(t), float(s)) for t, s in zip(temperatures, socs)]
    )


def precompute_limit_maps(document: str, t_step: float, s_step: float, apply_cutoffs: bool) -> Any:
    """``precompute_limit_maps`` of a document."""
    doc = BatteryProfileSettings.model_validate_json(document)
    return form(
        rt.precompute_limit_maps(doc, t_step=t_step, s_step=s_step, apply_cutoffs=apply_cutoffs)
    )


def precompute_limit_maps_grid_write(document: str, row: int, column: int, value: float) -> Any:
    """``grid[row, column] = value`` on the charge grid of ``precompute_limit_maps``.

    The grids are read-only (``setflags(write=False)``), so the assignment raises.
    """
    charge, _ = rt.precompute_limit_maps(BatteryProfileSettings.model_validate_json(document))
    charge.grid[row, column] = value
    return form(charge)


def precompute_charge_discharge_limit_map(
    document: str, t_step: float, s_step: float, apply_cutoffs: bool
) -> Any:
    """``BatteryProfileSettings.precompute_charge_discharge_limit_map`` (the delegate)."""
    doc = BatteryProfileSettings.model_validate_json(document)
    return form(doc.precompute_charge_discharge_limit_map(t_step, s_step, apply_cutoffs))


def compile_battery_profile(document: str, t_step: float, s_step: float) -> Any:
    """``compile_battery_profile`` of a document."""
    doc = BatteryProfileSettings.model_validate_json(document)
    return form(rt.compile_battery_profile(doc, t_step=t_step, s_step=s_step))


def to_limits(document: str, t_step: float, s_step: float) -> Any:
    """``BatteryProfileSettings.to_limits`` (the delegate)."""
    return form(BatteryProfileSettings.model_validate_json(document).to_limits(t_step, s_step))


def compile_profile_battery(document: str, options: dict[str, Any]) -> Any:
    """``BatteryProfileSettings.compile_profile`` with keyword options."""
    return form(BatteryProfileSettings.model_validate_json(document).compile_profile(**options))


def compile_profile_inverter(document: str, options: dict[str, Any]) -> Any:
    """``InverterProfileSettings.compile_profile`` with keyword options."""
    return form(
        inv.InverterProfileSettings.model_validate_json(document).compile_profile(**options)
    )


def compile_inverter_profile(document: str) -> Any:
    """``compile_inverter_profile`` of a document."""
    return form(
        inv.compile_inverter_profile(inv.InverterProfileSettings.model_validate_json(document))
    )


def to_curve(model: str, curve: str) -> Any:
    """``to_curve`` of an ``InverterEfficiencyCurve`` or a ``PowerDeratingCurve`` document."""
    cls = (
        inv.InverterEfficiencyCurve
        if model == "InverterEfficiencyCurve"
        else inv.PowerDeratingCurve
    )
    return form(cls.model_validate_json(curve).to_curve())


def _limit_map(
    grid: np.ndarray,
    t_min: float,
    t_step: float,
    s_min: float,
    s_step: float,
    n_temp: int,
    n_soc: int,
    fill: Optional[float],
    allowed_min_degC: Optional[float],
    allowed_max_degC: Optional[float],
    clamp: bool,
    points: Optional[list[list[Any]]],
) -> rt.PrecomputedChargeDischargeLimitMap:
    return rt.PrecomputedChargeDischargeLimitMap(
        grid=grid,
        t_min=t_min,
        t_step=t_step,
        s_min=s_min,
        s_step=s_step,
        n_temp=n_temp,
        n_soc=n_soc,
        fill=fill,
        allowed_min_degC=allowed_min_degC,
        allowed_max_degC=allowed_max_degC,
        clamp=clamp,
        points=None if points is None else {(t, s): limit for (t, s), limit in points},
    )


def lookup_limit(map_fields: dict[str, Any], temperature: float, soc: float) -> Optional[float]:
    """``PrecomputedChargeDischargeLimitMap.lookup`` of a map built from its fields."""
    return _limit_map(**map_fields).lookup(temperature, soc)


def lookup_limit_grid_write(
    map_fields: dict[str, Any], row: int, column: int, value: float, temperature: float, soc: float
) -> Optional[float]:
    """``grid[row, column] = value`` on a map built from its fields, then ``lookup``.

    The grid of such a map is the writeable array the caller passed.
    """
    limit_map = _limit_map(**{**map_fields, "grid": map_fields["grid"].copy()})
    limit_map.grid[row, column] = value
    return limit_map.lookup(temperature, soc)


def lookup_limit_each(
    map_fields: dict[str, Any], temperatures: np.ndarray, socs: np.ndarray
) -> dict[str, np.ndarray]:
    """``PrecomputedChargeDischargeLimitMap.lookup`` once per operating point."""
    limit_map = _limit_map(**map_fields)
    return _sweep_result([limit_map.lookup(float(t), float(s)) for t, s in zip(temperatures, socs)])


def lookup_many(map_fields: dict[str, Any], temperatures: np.ndarray, socs: np.ndarray) -> Any:
    """``PrecomputedChargeDischargeLimitMap.lookup_many`` of a map built from its fields."""
    return _limit_map(**map_fields).lookup_many(temperatures, socs)


def battery_profile_each(
    document: str,
    t_step: float,
    s_step: float,
    temperatures: np.ndarray,
    socs: np.ndarray,
    c_rates: np.ndarray,
) -> dict[str, np.ndarray]:
    """The four lookups of a compiled ``BatteryProfile`` once per point and C-rate."""
    profile = BatteryProfileSettings.model_validate_json(document).to_limits(t_step, s_step)
    points = list(zip(temperatures, socs))
    parts = {
        "max_charge_crate": [profile.max_charge_crate(float(t), float(s)) for t, s in points],
        "max_discharge_crate": [profile.max_discharge_crate(float(t), float(s)) for t, s in points],
        "charge_efficiency_at": [profile.charge_efficiency_at(float(c)) for c in c_rates],
        "discharge_efficiency_at": [profile.discharge_efficiency_at(float(c)) for c in c_rates],
    }
    result: dict[str, np.ndarray] = {}
    for name, values in parts.items():
        for key, array in _sweep_result(values).items():
            result[f"{name}_{key}"] = array
    return result


def inverter_profile_each(
    document: str, load_fractions: np.ndarray, temperatures: np.ndarray
) -> dict[str, np.ndarray]:
    """The three lookups of a compiled ``InverterProfile`` once per value."""
    profile = inv.compile_inverter_profile(
        inv.InverterProfileSettings.model_validate_json(document)
    )
    return {
        "dc_to_ac_efficiency_at": np.array(
            [profile.dc_to_ac_efficiency_at(float(f)) for f in load_fractions], dtype=float
        ),
        "ac_to_dc_efficiency_at": np.array(
            [profile.ac_to_dc_efficiency_at(float(f)) for f in load_fractions], dtype=float
        ),
        "power_fraction_at": np.array(
            [profile.power_fraction_at(float(t)) for t in temperatures], dtype=float
        ),
    }


def with_efficiency_at(
    x: list[float],
    y: list[float],
    interpolation: str,
    out_of_range: str,
    reference: float,
    efficiency: float,
) -> Any:
    """``PrecomputedCurve.with_efficiency_at`` of a curve from ``from_points``."""
    curve = pc.PrecomputedCurve.from_points(
        x, y, pc.CurveInterpolation(interpolation), pc.OutOfRangeBehavior(out_of_range)
    )
    return form(curve.with_efficiency_at(reference, efficiency))


def curve_value(
    x: list[float], y: list[float], interpolation: str, out_of_range: str, query: float
) -> float:
    """``_curve_value`` of a curve from ``from_points``."""
    curve = pc.PrecomputedCurve.from_points(
        x, y, pc.CurveInterpolation(interpolation), pc.OutOfRangeBehavior(out_of_range)
    )
    return inv._curve_value(curve, query)


# ---------------------------------------------------------------------------------------
# Inputs
# ---------------------------------------------------------------------------------------


def _rng(offset: int) -> np.random.Generator:
    return np.random.default_rng(SEED + offset)


def _increasing(
    rng: np.random.Generator, start: float, count: int, low: float, high: float
) -> list[float]:
    values = [start]
    for _ in range(count - 1):
        values.append(values[-1] + float(rng.uniform(low, high)))
    return values


def _random_battery(
    rng: np.random.Generator, interpolation: str, out_of_range: str, limit: str = "C-rate"
) -> dict[str, Any]:
    """A battery document with full-mantissa axes, grids and cutoffs."""
    n_temp = int(rng.integers(3, 7))
    n_soc = int(rng.integers(3, 6))
    temps = _increasing(rng, float(rng.uniform(-15.0, -5.0)), n_temp, 2.0, 12.0)
    socs = sorted(float(v) for v in rng.uniform(1.0, 99.0, n_soc - 2))
    socs = [float(rng.uniform(0.0, 0.9))] + socs + [float(rng.uniform(99.1, 100.0))]

    def grid() -> list[list[float]]:
        values = rng.uniform(0.0, 1.5, (n_temp, n_soc))
        values[rng.uniform(size=(n_temp, n_soc)) < 0.15] = 0.0
        return values.tolist()

    def curve() -> dict[str, Any]:
        c = _increasing(rng, float(rng.uniform(0.0, 0.1)), int(rng.integers(2, 6)), 0.05, 0.6)
        return {
            "c_rate": c,
            "efficiency": [float(v) for v in rng.uniform(0.8, 1.0, len(c))],
            "interpolation": str(rng.choice(["linear", "nearest", "none"])),
            "out_of_range_behavior": str(rng.choice(["clamp_to_nearest", "reject"])),
        }

    return {
        "battery_model": "random",
        "nominal_voltage_v": float(rng.uniform(40.0, 500.0)),
        "nominal_capacity_wh": float(rng.uniform(1000.0, 20000.0)),
        "technical_min_soc_percent": float(rng.uniform(0.0, 10.0)),
        "technical_max_soc_percent": float(rng.uniform(90.0, 100.0)),
        "units": {"limit": limit},
        "interpolation": interpolation,
        "out_of_range_behavior": out_of_range,
        "axes": {"temperature_degC": temps, "soc_percent": socs},
        "charge_limit_crate": {"values": grid()},
        "discharge_limit_crate": {"values": grid()},
        "charge_efficiency": curve(),
        "discharge_efficiency": curve(),
        "hard_cutoffs": {
            "charge_allowed_below_degC": temps[0] + float(rng.uniform(-6.0, 3.0)),
            "charge_allowed_above_degC": temps[-1] + float(rng.uniform(-3.0, 6.0)),
            "discharge_allowed_below_degC": temps[0] + float(rng.uniform(-6.0, 3.0)),
            "discharge_allowed_above_degC": temps[-1] + float(rng.uniform(-3.0, 6.0)),
        },
    }


def _small_battery(**changes: Any) -> dict[str, Any]:
    """A hand-made battery document of 3 x 3 points."""
    document: dict[str, Any] = {
        "battery_model": "small",
        "technical_min_soc_percent": 5.0,
        "technical_max_soc_percent": 95.0,
        "units": {"limit": "C-rate"},
        "axes": {"temperature_degC": [0.0, 10.0, 25.0], "soc_percent": [0.0, 50.0, 100.0]},
        "charge_limit_crate": {"values": [[0.1, 0.2, 0.3], [0.4, 0.5, 0.6], [0.7, 0.8, 0.9]]},
        "discharge_limit_crate": {"values": [[1.0, 0.9, 0.8], [0.7, 0.6, 0.5], [0.4, 0.3, 0.2]]},
        "charge_efficiency": {"c_rate": [0.1, 1.0], "efficiency": [0.95, 0.9]},
        "discharge_efficiency": {"c_rate": [0.1, 1.0], "efficiency": [0.96, 0.91]},
        "hard_cutoffs": {
            "charge_allowed_below_degC": -2.0,
            "charge_allowed_above_degC": 27.5,
            "discharge_allowed_below_degC": -4.5,
            "discharge_allowed_above_degC": 30.0,
        },
    }
    document.update(changes)
    return document


def _dumps(document: dict[str, Any]) -> str:
    return json.dumps(document)


def _documents() -> list[tuple[str, str]]:
    """Labelled battery documents: bundled, hand-made and random ones."""
    documents = [
        (f"package {path.stem}", path.read_text(encoding="utf-8"))
        for path in sorted((PACKAGE_PROFILES / "battery").glob("*.json"))
    ]
    documents += [
        ("small", _dumps(_small_battery())),
        ("small nearest", _dumps(_small_battery(interpolation="nearest"))),
        ("small none", _dumps(_small_battery(interpolation="none"))),
        ("small reject", _dumps(_small_battery(out_of_range_behavior="reject"))),
        (
            "small nearest reject",
            _dumps(_small_battery(interpolation="nearest", out_of_range_behavior="reject")),
        ),
    ]
    rng = _rng(1)
    for index, (interpolation, out_of_range) in enumerate(
        [
            ("bilinear", "clamp_to_nearest"),
            ("bilinear", "reject"),
            ("nearest", "clamp_to_nearest"),
            ("nearest", "reject"),
            ("none", "clamp_to_nearest"),
            ("none", "reject"),
            ("bilinear", "clamp_to_nearest"),
        ]
    ):
        documents.append(
            (
                f"random {index} {interpolation} {out_of_range}",
                _dumps(_random_battery(rng, interpolation, out_of_range)),
            )
        )
    return documents


def _points(rng: np.random.Generator, document: str, count: int) -> tuple[np.ndarray, np.ndarray]:
    """Operating points around and on the axes of a document, NaN-free."""
    data = json.loads(document)
    temps = [float(t) for t in data["axes"]["temperature_degC"]]
    socs = [float(s) for s in data["axes"]["soc_percent"]]
    cut = data["hard_cutoffs"]
    edges = [float(cut[k]) for k in sorted(cut) if k.endswith("degC")]
    t_values = list(rng.uniform(min(temps + edges) - 4.0, max(temps + edges) + 4.0, count))
    s_values = list(rng.uniform(socs[0] - 6.0, socs[-1] + 6.0, count))
    exact_t = temps + edges
    for i, t in enumerate(exact_t):
        t_values[(3 * i) % count] = t
    for i, s in enumerate(socs):
        s_values[(5 * i + 1) % count] = s
    # On a grid point exactly, for the NONE interpolation.
    for i in range(min(len(temps), len(socs))):
        t_values[(7 * i + 2) % count] = temps[i]
        s_values[(7 * i + 2) % count] = socs[-1 - i]
    # Exact midpoints between breakpoints, for the NEAREST tie-break.
    t_values[count - 1] = (temps[0] + temps[1]) / 2.0
    s_values[count - 1] = (socs[0] + socs[1]) / 2.0
    return np.array(t_values, dtype=float), np.array(s_values, dtype=float)


# ---------------------------------------------------------------------------------------
# The cases
# ---------------------------------------------------------------------------------------

_CURVES: list[tuple[str, list[float], list[float]]] = [
    ("two points", [0.0, 1.0], [0.5, 1.0]),
    ("five points", [0.05, 0.1, 0.25, 0.5, 1.0], [0.90, 0.94, 0.96, 0.95, 0.91]),
    ("descending values", [-10.0, 0.0, 15.0, 40.0], [1.0, 0.8, 0.8, 0.1]),
    ("subnormal step", [0.0, 5e-324], [1.0, 2.0]),
    ("huge span", [-1e308, 1e308], [0.0, 1.0]),
]


def _rough_curves() -> list[tuple[str, list[float], list[float]]]:
    rng = _rng(2)
    curves = []
    for index in range(6):
        x = _increasing(rng, float(rng.uniform(-5.0, 5.0)), int(rng.integers(2, 9)), 0.01, 3.0)
        y = [float(v) for v in rng.uniform(-2.0, 2.0, len(x))]
        curves.append((f"rough {index}", x, y))
    return curves


def _curve_queries(rng: np.random.Generator, x: list[float]) -> np.ndarray:
    span = x[-1] - x[0]
    low, high = (x[0] - 0.2 * span, x[-1] + 0.2 * span) if np.isfinite(span) else (-1e307, 1e307)
    queries = list(rng.uniform(low, high, SWEEP))
    for i, value in enumerate(x):
        queries[(2 * i) % SWEEP] = value
    for i in range(len(x) - 1):
        queries[(2 * i + 1) % SWEEP] = (x[i] + x[i + 1]) / 2.0
    queries[SWEEP - 1] = float("nan")
    queries[SWEEP - 2] = float("inf")
    queries[SWEEP - 3] = float("-inf")
    queries[SWEEP - 4] = -0.0
    return np.array(queries, dtype=float)


_MODES = [
    (interpolation, out_of_range)
    for interpolation in ("linear", "nearest", "none")
    for out_of_range in ("clamp_to_nearest", "reject")
]


def _curve_cases() -> list[Case]:
    validate = Case(
        "profile/runtime/validate_curve_points",
        pc.validate_curve_points,
        "Breakpoints increasing or not (equal, falling, NaN), lengths equal or not, empty and "
        "single-point curves; the first failing check names its field.",
    )
    for label, x, y in [
        ("valid", [0.0, 1.0, 2.0], [1.0, 2.0, 3.0]),
        ("equal breakpoints", [0.0, 1.0, 1.0], [1.0, 2.0, 3.0]),
        ("falling", [0.0, 2.0, 1.0], [1.0, 2.0, 3.0]),
        ("falling and lengths", [1.0, 0.0], [1.0]),
        ("lengths", [0.0, 1.0], [1.0]),
        ("NaN breakpoint", [0.0, float("nan"), 1.0], [1.0, 2.0, 3.0]),
        ("empty", [], []),
        ("one point", [1.0], [2.0]),
        ("empty values", [1.0], []),
        ("negative zero after zero", [0.0, -0.0], [1.0, 2.0]),
    ]:
        validate.call(label, x, y, "load_fraction", "efficiency")

    reference = Case(
        "profile/runtime/reference_curve_lookup_each",
        reference_curve_lookup_each,
        "reference_curve_lookup of hand-made and rough curves in every interpolation and "
        "out-of-range behavior: random queries, every breakpoint, every midpoint (the lower "
        "point of NEAREST), NaN, infinities and -0.0.",
    )
    precomputed = Case(
        "profile/runtime/lookup_each",
        lookup_each,
        "PrecomputedCurve.lookup of the same curves and queries as reference_curve_lookup_each.",
    )
    built = Case(
        "profile/runtime/from_points",
        from_points,
        "PrecomputedCurve.from_points: slopes, intercepts and midpoints of the curves, and the "
        "errors of too few points, falling points and different lengths.",
    )
    rng = _rng(3)
    for label, x, y in _CURVES + _rough_curves():
        queries = _curve_queries(rng, x)
        for interpolation, out_of_range in _MODES:
            tag = f"{label} {interpolation} {out_of_range}"
            reference.sweep(tag, ("queries",), x, y, interpolation, out_of_range, queries)
            # A NaN query raises IndexError in the linear lookup: see the case lookup.
            finite = np.where(np.isnan(queries), x[0], queries)
            precomputed.sweep(tag, ("queries",), x, y, interpolation, out_of_range, finite)
        built.call(label, x, y, "linear", "clamp_to_nearest")
    built.call("nearest reject", [0.0, 1.0], [1.0, 2.0], "nearest", "reject")
    built.call("one point", [1.0], [2.0], "linear", "clamp_to_nearest")
    built.call("no points", [], [], "linear", "clamp_to_nearest")
    built.call("equal points", [1.0, 1.0], [2.0, 3.0], "linear", "clamp_to_nearest")
    built.call("lengths", [1.0, 2.0], [2.0, 3.0, 4.0], "linear", "clamp_to_nearest")
    built.call("NaN point", [1.0, float("nan")], [2.0, 3.0], "linear", "clamp_to_nearest")
    built.call(
        "infinite points",
        [float("-inf"), 0.0, float("inf")],
        [1.0, 2.0, 3.0],
        "linear",
        "clamp_to_nearest",
    )

    single = Case(
        "profile/runtime/lookup",
        lookup,
        "PrecomputedCurve.lookup of a NaN query in every mode: the linear lookup runs off "
        "the end of its slopes (IndexError), NEAREST takes the first value, NONE none.",
    )
    for interpolation, out_of_range in _MODES:
        for label, x, y in _CURVES[:2]:
            single.call(
                f"{label} {interpolation} {out_of_range} NaN",
                x,
                y,
                interpolation,
                out_of_range,
                float("nan"),
            )
    value = Case(
        "profile/runtime/curve_value",
        curve_value,
        "_curve_value of inverterprofile: a value, and the ValueError of a curve without a "
        "value (REJECT outside, NONE between breakpoints).",
    )
    value.call("inside", [0.0, 1.0], [0.5, 1.0], "linear", "clamp_to_nearest", 0.25)
    value.call("reject below", [0.0, 1.0], [0.5, 1.0], "linear", "reject", -0.5)
    value.call("none between", [0.0, 1.0], [0.5, 1.0], "none", "reject", 0.1)
    value.call(
        "none rough", [0.0, 1.0], [0.5, 1.0], "none", "clamp_to_nearest", 0.30000000000000004
    )
    value.call("NaN query", [0.0, 1.0], [0.5, 1.0], "none", "clamp_to_nearest", float("nan"))
    fitted = Case(
        "profile/runtime/with_efficiency_at",
        with_efficiency_at,
        "PrecomputedCurve.with_efficiency_at: scaled losses at a breakpoint, between and beyond "
        "breakpoints, the constant for a reference of 0, without losses or without a value and "
        "for a fit below 0, and the errors of an efficiency outside (0, 1] and a NaN reference.",
    )
    typical = ([0.05, 0.1, 0.25, 0.5, 1.0], [0.90, 0.94, 0.96, 0.95, 0.91])
    linear = ("linear", "clamp_to_nearest")
    for label, points, modes, load, efficiency in (
        ("at a breakpoint", typical, linear, 1.0, 0.93),
        ("between breakpoints", typical, linear, 0.37, 0.971),
        ("above the axis", typical, linear, 1.5, 0.85),
        ("below the axis", typical, linear, 0.01, 0.88),
        ("the same efficiency", typical, linear, 0.25, 0.96),
        ("lossless", typical, linear, 0.25, 1.0),
        ("a fit below 0", typical, linear, 0.25, 0.3),
        ("a fit of exactly 0", ([0.0, 1.0], [0.5, 0.75]), linear, 1.0, 0.5),
        ("reference 0", ([0.0, 1.0], [0.5, 0.75]), linear, 0.0, 0.6),
        ("negative reference", typical, linear, -1.0, 0.6),
        ("a lossless reference", ([0.0, 1.0], [0.5, 1.0]), linear, 1.0, 0.6),
        ("a reference of efficiency 0", ([0.0, 1.0], [0.5, 0.0]), linear, 1.0, 0.6),
        ("nearest", typical, ("nearest", "reject"), 0.6, 0.93),
        ("no value outside", typical, ("linear", "reject"), 2.0, 0.93),
        ("no value between breakpoints", typical, ("none", "clamp_to_nearest"), 0.6, 0.93),
        ("efficiency 0", typical, linear, 1.0, 0.0),
        ("efficiency above 1", typical, linear, 1.0, 1.0000000000000002),
        ("NaN efficiency", typical, linear, 1.0, float("nan")),
        ("NaN reference", typical, linear, float("nan"), 0.9),
        ("NaN reference, nearest", typical, ("nearest", "reject"), float("nan"), 0.9),
    ):
        fitted.call(label, *points, *modes, load, efficiency)
    return [validate, reference, precomputed, built, single, value, fitted]


def _efficiency_cases() -> list[Case]:
    rng = _rng(4)
    curves = [
        ("defaults", json.dumps({"c_rate": [0.1, 0.5, 1.0], "efficiency": [0.9, 0.95, 0.92]})),
    ]
    for interpolation, out_of_range in _MODES:
        c = _increasing(rng, float(rng.uniform(0.0, 0.2)), int(rng.integers(2, 7)), 0.05, 0.7)
        curves.append(
            (
                f"rough {interpolation} {out_of_range}",
                json.dumps(
                    {
                        "description": "rough",
                        "c_rate": c,
                        "efficiency": [float(v) for v in rng.uniform(0.7, 1.0, len(c))],
                        "interpolation": interpolation,
                        "out_of_range_behavior": out_of_range,
                    }
                ),
            )
        )
    built = Case(
        "profile/runtime/from_curve",
        from_curve,
        "PrecomputedEfficiencyCurve.from_curve of EfficiencyCurve documents in every mode, with "
        "the properties c_rate and efficiency.",
    )
    reference = Case(
        "profile/runtime/reference_efficiency_lookup_each",
        reference_efficiency_lookup_each,
        "reference_efficiency_lookup of the same curves at random C-rates, breakpoints, midpoints "
        "and special values.",
    )
    method = Case(
        "profile/runtime/lookup_efficiency_each",
        lookup_efficiency_each,
        "EfficiencyCurve.lookup (the delegate) at the same C-rates.",
    )
    for label, curve in curves:
        built.call(label, curve)
        queries = _curve_queries(rng, json.loads(curve)["c_rate"])
        reference.sweep(label, ("c_rates",), curve, queries)
        method.sweep(label, ("c_rates",), curve, queries)
    return [built, reference, method]


def _limit_cases() -> list[Case]:
    rng = _rng(5)
    documents = _documents()
    bracket = Case(
        "profile/runtime/bracket_each",
        bracket_each,
        "_bracket along axes of two and more points: below, above, on and between breakpoints, "
        "NaN (the last point) and the infinities.",
    )
    for label, axis in [
        ("two points", [0.0, 10.0]),
        ("rough", _increasing(rng, -7.3, 6, 0.4, 9.0)),
        ("NaN in axis", [0.0, float("nan"), 10.0]),
    ]:
        queries = _curve_queries(rng, [axis[0], axis[-1]] if np.isnan(axis[1]) else axis)
        bracket.sweep(label, ("xs",), axis, queries)

    limit = Case(
        "profile/runtime/reference_limit_lookup_each",
        reference_limit_lookup_each,
        "reference_limit_lookup of both maps of every document at random operating points, "
        "on breakpoints, grid points, midpoints and cutoffs.",
    )
    charge = Case(
        "profile/runtime/reference_max_charge_crate_each",
        reference_max_charge_crate_each,
        "reference_max_charge_crate at the operating points of the documents.",
    )
    discharge = Case(
        "profile/runtime/reference_max_discharge_crate_each",
        reference_max_discharge_crate_each,
        "reference_max_discharge_crate at the operating points of the documents.",
    )
    charge_method = Case(
        "profile/runtime/max_charge_crate_document_each",
        max_charge_crate_document_each,
        "BatteryProfileSettings.max_charge_crate (the delegate) at the same points.",
    )
    discharge_method = Case(
        "profile/runtime/max_discharge_crate_document_each",
        max_discharge_crate_document_each,
        "BatteryProfileSettings.max_discharge_crate (the delegate) at the same points.",
    )
    for label, document in documents:
        temperatures, socs = _points(rng, document, SWEEP)
        for grid in ("charge_limit_crate", "discharge_limit_crate"):
            limit.sweep(
                f"{label} {grid}", ("temperatures", "socs"), document, grid, temperatures, socs
            )
        charge.sweep(label, ("temperatures", "socs"), document, temperatures, socs)
        discharge.sweep(label, ("temperatures", "socs"), document, temperatures, socs)
        charge_method.sweep(label, ("temperatures", "socs"), document, temperatures, socs)
        discharge_method.sweep(label, ("temperatures", "socs"), document, temperatures, socs)
    nan_axis = _dumps(
        _small_battery(
            axes={
                "temperature_degC": [float("nan"), 10.0, 25.0],
                "soc_percent": [0.0, float("nan"), 100.0],
            }
        )
    )
    points = (
        np.array([5.0, 10.0, float("nan"), 30.0]),
        np.array([50.0, float("nan"), 25.0, 100.0]),
    )
    limit.sweep(
        "NaN axes charge_limit_crate",
        ("temperatures", "socs"),
        nan_axis,
        "charge_limit_crate",
        *points,
    )
    for interpolation in ("nearest", "none"):
        document = _dumps(
            _small_battery(
                interpolation=interpolation,
                axes={
                    "temperature_degC": [float("nan"), 10.0, 25.0],
                    "soc_percent": [0.0, float("nan"), 100.0],
                },
            )
        )
        limit.sweep(
            f"NaN axes {interpolation}",
            ("temperatures", "socs"),
            document,
            "charge_limit_crate",
            *points,
        )
    axes = Case(
        "profile/runtime/reference_limit_lookup_axes",
        reference_limit_lookup_axes,
        "reference_limit_lookup with an empty temperature or SOC axis, per interpolation and "
        "out-of-range behavior: the order in which the branches touch the axes (min() of "
        "nothing, list index, membership), and queries outside the cutoffs and the axes.",
    )
    full = [0.0, 10.0, 25.0]
    socs_full = [0.0, 50.0, 100.0]
    for interpolation in ("bilinear", "nearest", "none"):
        for behavior in ("clamp_to_nearest", "reject"):
            document = _dumps(
                _small_battery(interpolation=interpolation, out_of_range_behavior=behavior)
            )
            for axes_label, axis_temps, axis_socs in [
                ("no temperatures", [], socs_full),
                ("no SOCs", full, []),
                ("no axes", [], []),
            ]:
                for point_label, temperature, soc in [
                    ("inside", 5.0, 50.0),
                    ("on a point", 10.0, 50.0),
                    ("beyond the axis", 26.0, 50.0),
                    ("outside the cutoffs", 40.0, 50.0),
                ]:
                    axes.call(
                        f"{interpolation} {behavior} {axes_label} {point_label}",
                        document,
                        axis_temps,
                        axis_socs,
                        temperature,
                        soc,
                    )
    return [bracket, limit, axes, charge, discharge, charge_method, discharge_method]


def _compile_cases() -> list[Case]:
    documents = _documents()
    rng = _rng(6)
    maps = Case(
        "profile/runtime/precompute_limit_maps",
        precompute_limit_maps,
        "precompute_limit_maps of every document with and without cutoffs, unit and rough "
        "steps, and the errors of steps that are not positive, NaN and infinite axes and "
        "cutoffs.",
    )
    delegate = Case(
        "profile/runtime/precompute_charge_discharge_limit_map",
        precompute_charge_discharge_limit_map,
        "BatteryProfileSettings.precompute_charge_discharge_limit_map (the delegate).",
    )
    compiled = Case(
        "profile/runtime/compile_battery_profile",
        compile_battery_profile,
        "compile_battery_profile of every document with unit and rough steps.",
    )
    limits = Case(
        "profile/runtime/to_limits",
        to_limits,
        "BatteryProfileSettings.to_limits (the delegate).",
    )
    for label, document in documents:
        steps = [(1.0, 1.0), (float(rng.uniform(0.3, 2.7)), float(rng.uniform(0.5, 9.0)))]
        for t_step, s_step in steps:
            for apply_cutoffs in (True, False):
                maps.call(
                    f"{label} {t_step!r} {s_step!r} {apply_cutoffs}",
                    document,
                    t_step,
                    s_step,
                    apply_cutoffs,
                )
            compiled.call(f"{label} {t_step!r} {s_step!r}", document, t_step, s_step)
    small = _dumps(_small_battery())
    for label, t_step, s_step in [
        ("zero t_step", 0.0, 1.0),
        ("negative s_step", 1.0, -1.0),
        ("NaN t_step", float("nan"), 1.0),
        ("infinite t_step", float("inf"), 1.0),
        ("huge steps", 1e300, 1e300),
        ("half steps", 2.5, 25.0),
        ("tiny step", 1e-300, 1.0),
    ]:
        maps.call(label, small, t_step, s_step, True)
    variants: list[tuple[str, dict[str, Any]]] = [
        (
            "NaN first temperature",
            {
                "axes": {
                    "temperature_degC": [float("nan"), 10.0, 25.0],
                    "soc_percent": [0.0, 50.0, 100.0],
                }
            },
        ),
        (
            "NaN last SOC",
            {
                "axes": {
                    "temperature_degC": [0.0, 10.0, 25.0],
                    "soc_percent": [0.0, 50.0, float("nan")],
                }
            },
        ),
        (
            "infinite cutoff",
            {
                "hard_cutoffs": {
                    "charge_allowed_below_degC": float("-inf"),
                    "charge_allowed_above_degC": 27.5,
                    "discharge_allowed_below_degC": -4.5,
                    "discharge_allowed_above_degC": 30.0,
                }
            },
        ),
        (
            "NaN cutoffs",
            {
                "hard_cutoffs": {
                    "charge_allowed_below_degC": float("nan"),
                    "charge_allowed_above_degC": float("nan"),
                    "discharge_allowed_below_degC": -4.5,
                    "discharge_allowed_above_degC": float("nan"),
                }
            },
        ),
        (
            "cutoffs inside the axes",
            {
                "hard_cutoffs": {
                    "charge_allowed_below_degC": 2.25,
                    "charge_allowed_above_degC": 20.75,
                    "discharge_allowed_below_degC": 3.5,
                    "discharge_allowed_above_degC": 12.0,
                }
            },
        ),
    ]
    for label, changes in variants:
        document = _dumps(_small_battery(**changes))
        for apply_cutoffs in (True, False):
            maps.call(f"{label} {apply_cutoffs}", document, 1.0, 1.0, apply_cutoffs)
    # Without cutoffs the temperature grid is arange(-5e-324, -5e307 + 1e308 * 0.5, 1e308) =
    # arange(-5e-324, 0.0, 1e308): span / step = 5e-324 / 1e308 underflows to 0.0, and
    # numpy's correction of an underflowed length gives one row, not none.
    underflow = _dumps(
        _small_battery(
            axes={
                "temperature_degC": [-5e-324, float("nan"), -5e307],
                "soc_percent": [0.0, 50.0, 100.0],
            }
        )
    )
    for apply_cutoffs in (True, False):
        maps.call(f"arange underflow {apply_cutoffs}", underflow, 1e308, 50.0, apply_cutoffs)
    grid_write = Case(
        "profile/runtime/precompute_limit_maps_grid_write",
        precompute_limit_maps_grid_write,
        "An assignment to a grid of precompute_limit_maps: read-only, checked before the index.",
    )
    grid_write.call("first cell", small, 0, 0, 1.0)
    grid_write.call("beyond the grid", small, 999, 999, 1.0)
    delegate.call("small", small, 2.0, 5.0, True)
    delegate.call("small without cutoffs", small, 1.0, 1.0, False)
    delegate.call("zero step", small, 1.0, 0.0, True)
    limits.call("small", small, 1.0, 1.0)
    limits.call("rough", small, 0.7310585786300049, 3.141592653589793)
    limits.call("negative", small, -1.0, 1.0)
    compiled.call("zero step", small, 1.0, 0.0)

    options = Case(
        "profile/runtime/compile_profile_battery",
        compile_profile_battery,
        "BatteryProfileSettings.compile_profile with its options, defaults, unknown ones and an "
        "option named self.",
    )
    options.call("defaults", small, {})
    options.call("steps", small, {"t_step": 2.0, "s_step": 10.0})
    options.call("unknown", small, {"t_step": 2.0, "zeta": 1.0, "alpha": 2.0})
    options.call("bad step", small, {"s_step": -1.0})
    # The bound method has its self: Python's TypeError of the call, before the body.
    options.call("self", small, {"self": 1.0})
    options.call("self, a bad step and unknown", small, {"zeta": 1.0, "s_step": -1.0, "self": 1.0})
    return [maps, grid_write, delegate, compiled, limits, options]


def _map_cases() -> list[Case]:
    rng = _rng(7)
    grid = rng.uniform(0.0, 2.0, (6, 9))
    grid[2, 3] = np.nan
    base: dict[str, Any] = {
        "grid": grid,
        "t_min": -5.3,
        "t_step": 1.7,
        "s_min": 2.25,
        "s_step": 11.5,
        "n_temp": 6,
        "n_soc": 9,
        "fill": None,
        "allowed_min_degC": None,
        "allowed_max_degC": None,
        "clamp": False,
        "points": None,
    }
    breakpoints = [
        [[-5.3, 2.25], 0.5],
        [[-5.3, 13.75], 0.25],
        [[0.0, 2.25], float("nan")],
        [[1.5, 94.25], 1.75],
    ]
    variants: list[tuple[str, dict[str, Any]]] = [
        ("plain", {}),
        ("fill", {"fill": 0.125}),
        ("cutoffs", {"allowed_min_degC": -3.0, "allowed_max_degC": 1.9}),
        ("fill and cutoffs", {"fill": 7.5, "allowed_min_degC": -5.3, "allowed_max_degC": 3.2}),
        (
            "rough",
            {
                "t_min": float(rng.uniform(-9, -2)),
                "t_step": float(rng.uniform(0.3, 2.0)),
                "s_min": float(rng.uniform(0, 3)),
                "s_step": float(rng.uniform(5, 13)),
            },
        ),
        ("clamp", {"clamp": True}),
        (
            "clamp, fill and cutoffs",
            {"clamp": True, "fill": 7.5, "allowed_min_degC": -6.1, "allowed_max_degC": 3.2},
        ),
        ("breakpoints", {"points": breakpoints}),
        (
            "breakpoints, clamp, fill and cutoffs",
            {
                "points": breakpoints,
                "clamp": True,
                "fill": 0.125,
                "allowed_min_degC": -5.0,
                "allowed_max_degC": 3.2,
            },
        ),
        ("no breakpoints", {"points": []}),
    ]

    def points(fields: dict[str, Any], count: int) -> tuple[np.ndarray, np.ndarray]:
        t_max = fields["t_min"] + (fields["n_temp"] - 1) * fields["t_step"]
        s_max = fields["s_min"] + (fields["n_soc"] - 1) * fields["s_step"]
        t = list(rng.uniform(fields["t_min"] - 2.0, t_max + 2.0, count))
        s = list(rng.uniform(fields["s_min"] - 5.0, s_max + 5.0, count))
        # Half steps (rounding to even), the edges and the NaN cell.
        for i in range(fields["n_temp"]):
            t[i] = fields["t_min"] + (i + 0.5) * fields["t_step"]
        for i in range(fields["n_soc"]):
            s[i + 7] = fields["s_min"] + (i + 0.5) * fields["s_step"]
        t[20], s[20] = t_max, s_max
        t[21], s[21] = fields["t_min"], fields["s_min"]
        t[22], s[22] = (
            fields["t_min"] + 2 * fields["t_step"],
            fields["s_min"] + 3 * fields["s_step"],
        )
        t[23] = np.nextafter(fields["t_min"], -np.inf)
        for i, ((t_point, s_point), _) in enumerate(fields["points"] or []):
            t[24 + i], s[24 + i] = t_point, s_point
        return np.array(t, dtype=float), np.array(s, dtype=float)

    each = Case(
        "profile/runtime/lookup_limit_each",
        lookup_limit_each,
        "PrecomputedChargeDischargeLimitMap.lookup of maps built from their fields (fill, "
        "cutoffs, a NaN cell, rough origins and steps) at random points, half steps, edges.",
    )
    many = Case(
        "profile/runtime/lookup_many",
        lookup_many,
        "PrecomputedChargeDischargeLimitMap.lookup_many of the same maps and points, with NaN "
        "and infinite queries, and the errors of a grid smaller than its counts.",
    )
    single = Case(
        "profile/runtime/lookup_limit",
        lookup_limit,
        "PrecomputedChargeDischargeLimitMap.lookup of single points: NaN queries (round raises), "
        "a step of zero, a grid smaller than its counts, negative counts.",
    )
    for label, changes in variants:
        fields = {**base, **changes}
        temperatures, socs = points(fields, SWEEP)
        each.sweep(label, ("temperatures", "socs"), fields, temperatures, socs)
        with_specials_t = temperatures.copy()
        with_specials_s = socs.copy()
        with_specials_t[30:34] = [np.nan, np.inf, -np.inf, 0.0]
        with_specials_s[34:38] = [np.nan, np.inf, -np.inf, 0.0]
        many.call(label, fields, with_specials_t, with_specials_s)
    many.call("empty", base, np.zeros(0), np.zeros(0))
    small_grid = {**base, "grid": grid[:3, :4]}
    many.call("grid smaller than counts", small_grid, np.array([-5.3, 2.0]), np.array([2.25, 2.25]))
    many.call("SOC beyond the grid", small_grid, np.array([-5.3, -5.3]), np.array([2.25, 60.0]))
    many.call(
        "zero counts",
        {**base, "n_temp": 0, "n_soc": 0},
        np.array([-5.3, -6.0]),
        np.array([2.25, 60.0]),
    )
    single.call("inside", base, 0.0, 30.0)
    single.call("NaN temperature", base, float("nan"), 30.0)
    single.call("NaN SOC", base, 0.0, float("nan"))
    single.call(
        "NaN temperature below cutoff", {**base, "allowed_min_degC": 1.0}, float("nan"), 30.0
    )
    single.call(
        "NaN cell with fill", {**base, "fill": 3.0}, base["t_min"] + 2 * 1.7, 2.25 + 3 * 11.5
    )
    single.call("zero step", {**base, "t_step": 0.0}, -5.3, 30.0)
    single.call("zero step outside", {**base, "t_step": 0.0}, -5.0, 30.0)
    single.call("grid smaller than counts", small_grid, 4.0, 30.0)
    single.call("SOC beyond the grid", small_grid, -5.3, 60.0)
    single.call("zero counts", {**base, "n_temp": 0, "n_soc": 0}, -5.3, 2.25)
    clamped = {**base, "clamp": True}
    for label, temperature, soc in (
        ("infinite temperature", float("inf"), 30.0),
        ("infinite SOC", 0.0, float("-inf")),
        ("NaN temperature", float("nan"), 30.0),
        ("a temperature of 1e300", 1e300, 30.0),
    ):
        single.call(f"clamp, {label}", clamped, temperature, soc)
    # Beyond 64 bits the rounded index wraps, so a very hot cell gets the coldest row.
    many.call("clamp, 1e300", clamped, np.array([1e300, -1e300]), np.array([1e300, 30.0]))
    hit = {**base, "points": [[[0.0, 50.0], 0.5]], "fill": 2.0}
    single.call("breakpoint", hit, 0.0, 50.0)
    single.call("breakpoint at -0.0", hit, -0.0, 50.0)
    single.call("beside a breakpoint", hit, 0.0, 50.00000000000001)
    single.call("negative step", {**base, "t_step": -1.7}, -6.0, 30.0)
    written = Case(
        "profile/runtime/lookup_limit_grid_write",
        lookup_limit_grid_write,
        "An assignment to the writeable grid of a map built from its fields, then lookup: "
        "the new value, a negative index, and numpy's IndexError of an index beyond the grid.",
    )
    written.call("first cell", base, 0, 0, 42.0, -5.3, 2.25)
    written.call("negative indexes", base, -1, -1, 43.0, -5.3 + 5 * 1.7, 2.25 + 8 * 11.5)
    written.call("row beyond the grid", base, 6, 0, 1.0, -5.3, 2.25)
    written.call("column beyond the grid", base, 0, -10, 1.0, -5.3, 2.25)
    # Rounded indexes beyond 64 bits: numpy converts every index of the tuple before it
    # checks a bound; 2**63 <= i < 2**64 raises OverflowError.
    huge: dict[str, Any] = {
        **base,
        "grid": np.zeros((4, 4)),
        "t_min": 0.0,
        "t_step": 1.0,
        "s_min": 0.0,
        "s_step": 1.0,
        "n_temp": 2**63 - 1,
        "n_soc": 1,
    }
    single.call("temperature index of 2**63", huge, float(2**63), 0.0)
    single.call("temperature index of 2**63 - 1024", huge, float(2**63 - 1024), 0.0)
    single.call(
        "SOC index of 2**63 after a temperature beyond the grid",
        {**huge, "n_temp": 6, "n_soc": 2**63 - 1},
        5.0,
        float(2**63),
    )
    single.call(
        "SOC index of 2**63 after a temperature index of 2**63",
        {**huge, "n_soc": 2**63 - 1},
        float(2**63),
        float(2**63),
    )
    # The upper clip bound n - 1 of a count of -2**63 is no int64.
    lowest = {**huge, "n_temp": -(2**63), "n_soc": 1}
    many.call("temperature count of -2**63", lowest, np.array([0.0]), np.array([0.0]))
    many.call("temperature count of -2**63 empty", lowest, np.zeros(0), np.zeros(0))
    many.call(
        "SOC count of -2**63",
        {**huge, "n_temp": 4, "n_soc": -(2**63)},
        np.array([0.0]),
        np.array([0.0]),
    )
    many.call(
        "both counts of -2**63",
        {**huge, "n_temp": -(2**63), "n_soc": -(2**63)},
        np.array([0.0]),
        np.array([0.0]),
    )
    return [each, many, single, written]


def _profile_cases() -> list[Case]:
    rng = _rng(8)
    battery = Case(
        "profile/runtime/battery_profile_each",
        battery_profile_each,
        "max_charge_crate, max_discharge_crate, charge_efficiency_at and "
        "discharge_efficiency_at of compiled BatteryProfiles at random points and C-rates "
        "(negative ones too), with unit and rough steps.",
    )
    for label, document in _documents():
        temperatures, socs = _points(rng, document, SWEEP)
        data = json.loads(document)
        c_rates = _curve_queries(rng, data["charge_efficiency"]["c_rate"])
        c_rates[: SWEEP // 4] *= -1.0
        c_rates[np.isnan(c_rates)] = 0.0  # NaN raises in a linear curve, case lookup
        battery.sweep(
            f"{label} unit",
            ("temperatures", "socs", "c_rates"),
            document,
            1.0,
            1.0,
            temperatures,
            socs,
            c_rates,
        )
        battery.sweep(
            f"{label} rough",
            ("temperatures", "socs", "c_rates"),
            document,
            float(rng.uniform(0.3, 2.0)),
            float(rng.uniform(0.6, 7.0)),
            temperatures,
            socs,
            c_rates,
        )

    inverters = [
        (f"package {path.stem}", path.read_text(encoding="utf-8"))
        for path in sorted((PACKAGE_PROFILES / "inverter").glob("*.json"))
    ]
    for index in range(4):
        lf = _increasing(rng, float(rng.uniform(0.0, 0.1)), int(rng.integers(2, 8)), 0.03, 0.4)
        lf2 = _increasing(rng, float(rng.uniform(0.0, 0.1)), int(rng.integers(2, 8)), 0.03, 0.4)
        inverter: dict[str, Any] = {
            "inverter_model": f"random {index}",
            "nominal_power_w": float(rng.uniform(1000, 15000)),
            "max_ac_charge_power_w": float(rng.uniform(500, 8000)) if index % 2 else None,
            "ac_charge_limits_total_charge": bool(index % 2),
            "dc_to_ac_efficiency": {
                "load_fraction": lf,
                "efficiency": [float(v) for v in rng.uniform(0.8, 1.0, len(lf))],
            },
            "ac_to_dc_efficiency": {
                "load_fraction": lf2,
                "efficiency": [float(v) for v in rng.uniform(0.8, 1.0, len(lf2))],
            },
        }
        if index != 3:
            t = _increasing(rng, float(rng.uniform(-30, 40)), int(rng.integers(2, 6)), 1.0, 15.0)
            inverter["power_derating"] = {
                "temperature_degC": t,
                "power_fraction": [float(v) for v in rng.uniform(0.0, 1.0, len(t))],
            }
        if index > 1:
            inverter["standby_power_w"] = float(rng.uniform(0.0, 40.0))
            inverter["scale_efficiency_curves"] = True
        inverters.append((f"random {index}", json.dumps(inverter)))

    compiled = Case(
        "profile/runtime/compile_inverter_profile",
        compile_inverter_profile,
        "compile_inverter_profile of the bundled and random inverter documents.",
    )
    lookups = Case(
        "profile/runtime/inverter_profile_each",
        inverter_profile_each,
        "dc_to_ac_efficiency_at, ac_to_dc_efficiency_at and power_fraction_at of compiled "
        "InverterProfiles at random load fractions and temperatures, breakpoints and specials.",
    )
    options = Case(
        "profile/runtime/compile_profile_inverter",
        compile_profile_inverter,
        "InverterProfileSettings.compile_profile without options, with unknown ones and with an "
        "option named self.",
    )
    for label, document in inverters:
        compiled.call(label, document)
        data = json.loads(document)
        fractions = _curve_queries(
            rng,
            data["dc_to_ac_efficiency"]["load_fraction"]
            + data["ac_to_dc_efficiency"]["load_fraction"],
        )
        derating = data.get("power_derating")
        temperatures = _curve_queries(
            rng, derating["temperature_degC"] if derating else [-20.0, 60.0]
        )
        fractions[np.isnan(fractions)] = 0.5  # NaN raises in a linear curve, case lookup
        temperatures[np.isnan(temperatures)] = 20.0
        lookups.sweep(label, ("load_fractions", "temperatures"), document, fractions, temperatures)
    options.call("none", inverters[0][1], {})
    options.call("unknown", inverters[0][1], {"t_step": 1.0, "beta": 2.0})
    options.call("self", inverters[0][1], {"self": 1.0})
    options.call("self and unknown", inverters[0][1], {"beta": 2.0, "self": 1.0})

    curves = Case(
        "profile/runtime/to_curve",
        to_curve,
        "InverterEfficiencyCurve.to_curve and PowerDeratingCurve.to_curve.",
    )
    curves.call(
        "efficiency",
        "InverterEfficiencyCurve",
        json.dumps({"load_fraction": [0.0, 0.3, 1.0], "efficiency": [0.5, 0.97, 0.95]}),
    )
    curves.call(
        "derating",
        "PowerDeratingCurve",
        json.dumps({"temperature_degC": [40.0, 50.0, 70.0], "power_fraction": [1.0, 0.7, 0.0]}),
    )
    return [battery, compiled, lookups, options, curves]


def record() -> list[Case]:
    """Record the cases of the curves and the runtime evaluation."""
    return [
        *_curve_cases(),
        *_efficiency_cases(),
        *_limit_cases(),
        *_compile_cases(),
        *_map_cases(),
        *_profile_cases(),
    ]
