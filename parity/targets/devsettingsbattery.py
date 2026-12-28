"""Golden cases of the battery settings and their resolution.

The modules are ``devices/settings/batterysettings.py``, ``batteryresolution.py`` and
``batterymeasurement.py`` (with ``devicemeasurement.py``).

``rust/crates/eos-devsettings`` declares ``BatteryProfileAdjustment``,
``BatteryCapacityEstimationSettings`` and ``BatteriesCommonSettings`` on ``eos-pydantic`` and
ports the resolution functions and the methods of the settings.

The battery profiles come from a stub store (``devsettingscodec.StubProfileStore``) of real
``BatteryProfile`` objects. Their efficiency curves are real ``PrecomputedEfficiencyCurve``
objects; their limit maps are ``StubLimitMap`` objects of 101 values, one per SoC percent,
within a temperature range. The case ``stub_profiles`` records the profiles as data, so the
Rust tests build the same store.

The measurements come from a stub of ``get_measurement()``. Logged errors and warnings are
recorded with the result; debug messages are not.
"""

import asyncio
import contextlib
import dataclasses
import datetime
import itertools
import json
import math
import random
import sys
from types import SimpleNamespace
from typing import Any, Iterator, Optional

import numpy as np
from loguru import logger

from akkudoktoreos.config.configabc import validating_with
from akkudoktoreos.core import coreabc
from akkudoktoreos.devices.profile.batteryprofileruntime import (
    BatteryProfile,
    PrecomputedEfficiencyCurve,
)
from akkudoktoreos.devices.profile.profilecurve import CurveInterpolation, OutOfRangeBehavior
from akkudoktoreos.devices.settings import batteryresolution as resolution
from akkudoktoreos.devices.settings.batteryresolution import (
    BatteryOperatingParameters,
    BatteryOperatingPoint,
)
from akkudoktoreos.devices.settings.batterysettings import (
    BatteriesCommonSettings,
    BatteryProfileAdjustment,
)
from akkudoktoreos.measurement.batterycapacity import BatteryCapacityEstimationSettings
from akkudoktoreos.utils.datetimeutil import to_duration
from parity import devsettingscodec as codec
from parity.case import Case
from parity.pydanticcodec import decode, encode

REGISTRY = codec.Registry(
    [BatteryProfileAdjustment, BatteryCapacityEstimationSettings, BatteriesCommonSettings],
)
KINDS = ("python", "strict", "json", "json_strict")

# --------------------------------------------------------------------------------------
# Stub profiles
# --------------------------------------------------------------------------------------


class StubLimitMap:
    """A limit map of one value per SoC percent within a temperature range.

    ``lookup(t, soc)`` is None outside ``[t_min, t_max]``, else the value at
    ``int(soc)`` clamped to 0 ... 100 (None inhibits). A map with ``raises``
    (``[class, message]``) raises that exception within the range instead.
    """

    def __init__(
        self,
        t_min: float,
        t_max: float,
        values: list[Optional[float]],
        raises: Optional[list[str]] = None,
    ) -> None:
        """Keep the map."""
        self.t_min, self.t_max, self.values, self.raises = t_min, t_max, values, raises

    def lookup(self, temperature_degC: float, soc_percent: float) -> Optional[float]:
        """Return the limit at the operating point."""
        if not self.t_min <= temperature_degC <= self.t_max:
            return None
        if self.raises is not None:
            raise codec.exception(self.raises)
        return self.values[min(max(int(soc_percent), 0), 100)]


def _map(t_min: float, t_max: float, value: Any) -> dict[str, Any]:
    return {"t_min": t_min, "t_max": t_max, "values": [value(soc) for soc in range(101)]}


def _taper(top: float, knee: int, bottom: float) -> Any:
    return lambda soc: top if soc < knee else top - (top - bottom) * (soc - knee) / (100 - knee)


def _curve(
    x: list[float], y: list[float], interpolation: str = "linear", oor: str = "clamp_to_nearest"
) -> dict[str, Any]:
    return {"x": x, "y": y, "interpolation": interpolation, "out_of_range": oor}


CURVE = _curve([0.0, 0.25, 0.5, 1.0], [0.97, 0.965, 0.95, 0.91])
DISCHARGE_CURVE = _curve([0.1, 0.5, 1.0, 2.0], [0.975, 0.96, 0.94, 0.9])


def _profile(model: str, **changes: Any) -> dict[str, Any]:
    profile: dict[str, Any] = {
        "battery_model": model,
        "limit_unit": "C-rate",
        "nominal_voltage_v": None,
        "nominal_capacity_wh": 10240.0,
        "max_charge_power_w": None,
        "max_discharge_power_w": None,
        "technical_min_soc_percent": 0.0,
        "technical_max_soc_percent": 100.0,
        "full_charge_interval_days": None,
        "full_charge_detect_percentage": 99,
        "charge_map": _map(0.0, 45.0, _taper(0.5, 85, 0.05)),
        "discharge_map": _map(-10.0, 50.0, lambda soc: None if soc < 3 else 1.0),
        "charge_efficiency": CURVE,
        "discharge_efficiency": DISCHARGE_CURVE,
        "efficiency_reference_capacity_wh": None,
        "scale_efficiency_curves": False,
    }
    profile.update(changes)
    return profile


PROFILES: dict[str, Any] = {
    "generic-lfp": _profile("Generic LFP", nominal_capacity_wh=None),
    "lfp-10k": _profile(
        "LFP 10k",
        max_charge_power_w=4000.0,
        technical_min_soc_percent=5.0,
        technical_max_soc_percent=95.5,
        full_charge_interval_days=21.0,
        full_charge_detect_percentage=97,
        charge_efficiency=_curve([0.05, 0.3, 0.6], [0.96, 0.95, 0.93], oor="reject"),
    ),
    "watt-model": _profile(
        "Watt model",
        limit_unit="W",
        nominal_capacity_wh=5000.0,
        technical_min_soc_percent=10.2,
        technical_max_soc_percent=90.0,
        charge_map=_map(0.0, 45.0, _taper(2500.0, 80, 500.0)),
        discharge_map=_map(-10.0, 50.0, lambda soc: 3300.5),
        max_discharge_power_w=3000.0,
    ),
    "amp-model": _profile(
        "Amp model",
        limit_unit="A",
        nominal_voltage_v=51.2,
        nominal_capacity_wh=14336.0,
        charge_map=_map(0.0, 45.0, lambda soc: 50.0 if soc < 90 else 25.0),
        discharge_map=_map(-10.0, 50.0, lambda soc: 100.0),
    ),
    "amp-novolt": _profile("Amp without voltage", limit_unit="A"),
    "bad-unit": _profile("Bad unit", limit_unit="kW"),
    "cold": _profile("Cold", charge_map=_map(30.0, 45.0, lambda soc: 0.5)),
    "nodischarge": _profile("No discharge", discharge_map=_map(-10.0, 50.0, lambda soc: None)),
    "narrow": _profile("Narrow", technical_min_soc_percent=40.0, technical_max_soc_percent=60.0),
    "nearest-curve": _profile(
        "Nearest curve",
        charge_efficiency=_curve([0.1, 0.4, 0.8], [0.97, 0.95, 0.9], "nearest"),
        discharge_efficiency=_curve([0.1, 0.4, 0.8], [0.97, 0.95, 0.9], "nearest", "reject"),
    ),
    "none-curve": _profile(
        "No interpolation",
        charge_efficiency=_curve([0.25, 0.5], [0.96, 0.94], "none"),
        discharge_efficiency=_curve([0.25, 1.0], [0.96, 0.94], "none", "reject"),
    ),
    "tiny": _profile("Tiny", nominal_capacity_wh=0.4),
    "half": _profile("Half", nominal_capacity_wh=2.5, max_charge_power_w=1.0),
    "negative-limit": _profile(
        "Negative limit",
        charge_map=_map(0.0, 45.0, lambda soc: -0.1),
        discharge_map=_map(-10.0, 50.0, lambda soc: -0.2),
    ),
    "generic-watt": _profile(
        "Generic watt",
        nominal_capacity_wh=None,
        limit_unit="W",
        charge_map=_map(0.0, 45.0, lambda soc: 9000.0),
        discharge_map=_map(-10.0, 50.0, lambda soc: 2000.0),
    ),
    "sloped": _profile(
        "Sloped",
        nominal_capacity_wh=8995.0,
        max_charge_power_w=4321.7,
        max_discharge_power_w=5123.3,
        charge_map=_map(-10.0, 60.0, lambda soc: 0.73),
        charge_efficiency=_curve([0.0, 0.1, 0.4, 0.7, 1.0], [0.71, 0.83, 0.9, 0.94, 0.97]),
        discharge_efficiency=_curve([0.0, 0.1, 0.4, 0.7, 1.0], [0.97, 0.95, 0.91, 0.86, 0.79]),
    ),
    "broken": ["ValueError", "Battery profile 'broken' is invalid: missing limit map."],
    "unreadable": ["OSError", "[Errno 13] Permission denied: 'unreadable.json'"],
    "timeout": ["TimeoutError", "timeout"],
    "blocking": ["BlockingIOError", "[Errno 11] Resource temporarily unavailable"],
    "interrupted": ["InterruptedError", "[Errno 4] Interrupted system call"],
    "connection-reset": ["ConnectionResetError", "[Errno 104] Connection reset by peer"],
    "process-lookup": ["ProcessLookupError", "[Errno 3] No such process"],
    "unicode": ["UnicodeError", "battery profile text is no UTF-8"],
    "runtime": ["RuntimeError", "Config access before init."],
    # Capacities whose rounded int does not fit 64 bits; only the case big_capacity uses them.
    "capacity-1e19": _profile(
        "Capacity 1e19",
        nominal_capacity_wh=1e19,
        max_charge_power_w=5000.0,
        max_discharge_power_w=5000.0,
    ),
    "capacity-1e300": _profile(
        "Capacity 1e300",
        nominal_capacity_wh=1e300,
        max_charge_power_w=5000.0,
        max_discharge_power_w=5000.0,
    ),
    "capacity-max": _profile(
        "Capacity max",
        nominal_capacity_wh=sys.float_info.max,
        max_charge_power_w=5000.0,
        max_discharge_power_w=5000.0,
    ),
    # A charge map whose lookup raises a subclass of ValueError; only the case lookup_failure
    # uses it.
    "decode-failure": _profile(
        "Decode failure",
        charge_map={
            **_map(0.0, 45.0, _taper(0.5, 85, 0.05)),
            "raises": ["UnicodeError", "decode failure"],
        },
    ),
    # A technical maximum SoC of NaN: math.floor of it fails the full-charge policy of the
    # reference resolution; only the case full_charge_failure uses it.
    "nan-max-soc": _profile("NaN max SoC", technical_max_soc_percent=math.nan),
    # Profiles that scale their curves to a single efficiency or refer them to a fixed
    # capacity; only the calls over SCALED_PROFILES use them. "generic-ev" is also the
    # fallback of a vehicle (case as_vehicle).
    "generic-ev": _profile(
        "Generic EV",
        nominal_capacity_wh=None,
        max_charge_power_w=11000.0,
        max_discharge_power_w=11000.0,
        charge_efficiency=_curve([0.0, 0.02, 0.05, 0.2], [0.3, 0.8, 0.88, 0.92]),
        efficiency_reference_capacity_wh=60000,
        scale_efficiency_curves=True,
    ),
    "scaled": _profile("Scaled", scale_efficiency_curves=True),
    "scaled-cold": _profile(
        "Scaled cold",
        charge_map=_map(30.0, 45.0, lambda soc: 0.5),
        discharge_map=_map(-10.0, 50.0, lambda soc: None),
        scale_efficiency_curves=True,
    ),
    "scaled-novolt": _profile(
        "Scaled without voltage",
        limit_unit="A",
        discharge_map=_map(-10.0, 10.0, lambda soc: 0.5),
        scale_efficiency_curves=True,
    ),
    "reference": _profile("Reference", efficiency_reference_capacity_wh=20000),
}
#: The profiles of the case big_capacity, left out of the other cases.
BIG_CAPACITY_PROFILES = ("capacity-1e19", "capacity-1e300", "capacity-max")
#: The profiles of the case lookup_failure, left out of the other cases.
LOOKUP_FAILURE_PROFILES = ("decode-failure",)
#: The profiles of the case full_charge_failure, left out of the other cases.
FULL_CHARGE_FAILURE_PROFILES = ("nan-max-soc",)
#: The profiles that scale their curves or refer them to a fixed capacity.
SCALED_PROFILES = ("generic-ev", "scaled", "scaled-cold", "scaled-novolt", "reference")
#: The profiles left out of the cases over all profiles.
SEPARATE_PROFILES = (
    *BIG_CAPACITY_PROFILES,
    *LOOKUP_FAILURE_PROFILES,
    *FULL_CHARGE_FAILURE_PROFILES,
    *SCALED_PROFILES,
)


def _efficiency_curve(spec: dict[str, Any]) -> PrecomputedEfficiencyCurve:
    return PrecomputedEfficiencyCurve.from_points(
        spec["x"],
        spec["y"],
        CurveInterpolation(spec["interpolation"]),
        OutOfRangeBehavior(spec["out_of_range"]),
    )


def _battery_profile(spec: dict[str, Any]) -> BatteryProfile:
    maps = {
        name: StubLimitMap(
            spec[name]["t_min"], spec[name]["t_max"], spec[name]["values"], spec[name].get("raises")
        )
        for name in ("charge_map", "discharge_map")
    }
    return BatteryProfile(
        battery_model=spec["battery_model"],
        chemistry=None,
        nominal_voltage_v=spec["nominal_voltage_v"],
        max_charge_power_w=spec["max_charge_power_w"],
        max_discharge_power_w=spec["max_discharge_power_w"],
        technical_min_soc_percent=spec["technical_min_soc_percent"],
        technical_max_soc_percent=spec["technical_max_soc_percent"],
        charge_efficiency=_efficiency_curve(spec["charge_efficiency"]),
        discharge_efficiency=_efficiency_curve(spec["discharge_efficiency"]),
        limit_unit=spec["limit_unit"],
        charge_map=maps["charge_map"],  # type: ignore[arg-type]
        discharge_map=maps["discharge_map"],  # type: ignore[arg-type]
        nominal_capacity_wh=spec["nominal_capacity_wh"],
        full_charge_interval_days=spec["full_charge_interval_days"],
        full_charge_detect_percentage=spec["full_charge_detect_percentage"],
        efficiency_reference_capacity_wh=spec["efficiency_reference_capacity_wh"],
        scale_efficiency_curves=spec["scale_efficiency_curves"],
    )


COMPILED: dict[str, Any] = {
    name: codec.exception(spec) if isinstance(spec, list) else _battery_profile(spec)
    for name, spec in PROFILES.items()
}
STORE = codec.StubProfileStore({"battery": COMPILED})


def stub_profiles() -> dict[str, Any]:
    """Return the stub profiles: the spec of each, or ``[class, message]`` of its error.

    A copy without shared objects (several profiles share a curve spec), so the case holds
    plain data.
    """
    copied: dict[str, Any] = json.loads(json.dumps(PROFILES))
    return copied


# --------------------------------------------------------------------------------------
# Outcomes
# --------------------------------------------------------------------------------------


@contextlib.contextmanager
def _logs() -> Iterator[list[list[str]]]:
    """Collect ``[level, message]`` of the warnings and errors logged while the block runs."""
    records: list[list[str]] = []
    handler = logger.add(
        lambda message: records.append([message.record["level"].name, message.record["message"]]),
        level="WARNING",
        format="{message}",
    )
    try:
        yield records
    finally:
        logger.remove(handler)


def _plain(value: Any) -> Any:
    """Return a result as JSON data: dataclasses as dicts, tuples as lists.

    An int beyond 64 bits is written as ``pydanticcodec`` writes it, ``["int", "<decimal>"]``.
    """
    if type(value) is int and not -(2**63) <= value < 2**63:
        return encode(value)
    if isinstance(value, BatteryOperatingParameters):
        fields = {f.name: getattr(value, f.name) for f in dataclasses.fields(value)}
        fields["profile"] = None if value.profile is None else value.profile.battery_model
        return {key: _plain(item) for key, item in fields.items()}
    if dataclasses.is_dataclass(value) and not isinstance(value, type):
        return {f.name: _plain(getattr(value, f.name)) for f in dataclasses.fields(value)}
    if isinstance(value, (list, tuple)):
        return [_plain(item) for item in value]
    return value


def _settings(document: dict[str, Any], update: Optional[dict[str, Any]] = None) -> Any:
    """Validate the settings; ``update`` changes fields without validation (model_copy)."""
    settings = BatteriesCommonSettings.model_validate(document)
    return settings if not update else settings.model_copy(update=update)


def _point(spec: Optional[dict[str, Any]]) -> Optional[BatteryOperatingPoint]:
    return None if spec is None else BatteryOperatingPoint(**spec)


def _given_point(spec: dict[str, Any]) -> BatteryOperatingPoint:
    return BatteryOperatingPoint(**spec)


def _profile_of(name: Optional[str]) -> Any:
    return None if name is None else STORE.get(type("Kind", (), {"profile_kind": "battery"}), name)


# --------------------------------------------------------------------------------------
# Model cases
# --------------------------------------------------------------------------------------


def validate(model: str, data: Any, kind: str) -> dict[str, Any]:
    """Validate ``data`` with the model named ``model``, see ``devsettingscodec.validate``."""
    with codec.profile_store(STORE):
        return codec.validate(REGISTRY, model, data, kind)


def assign(model: str, data: Any, field: str, value: Any) -> dict[str, Any]:
    """Validate ``data`` and assign ``value`` to ``field``, see ``devsettingscodec.assign``."""
    with codec.profile_store(STORE):
        return codec.assign(REGISTRY, model, data, field, value)


def dump(model: str, data: Any, options: dict[str, Any]) -> dict[str, Any]:
    """Return the dumps of a validated model, see ``devsettingscodec.dump``."""
    with codec.profile_store(STORE):
        return codec.dump(REGISTRY, model, data, options)


def describe(model: str) -> dict[str, Any]:
    """Return the field descriptions of a model, see ``devsettingscodec.describe``."""
    return codec.describe(REGISTRY, model)


# --------------------------------------------------------------------------------------
# Resolution functions (batteryresolution)
# --------------------------------------------------------------------------------------


def resolve_soc_range(
    document: dict[str, Any], update: Optional[dict[str, Any]], profile: Optional[str]
) -> Any:
    """``resolve_soc_range`` of the settings and a stub profile (None: without)."""
    with codec.profile_store(STORE):
        return _plain(
            resolution.resolve_soc_range(_settings(document, update), _profile_of(profile))
        )


def profile_limit_to_power_w(limit: float, profile: str, capacity_wh: int) -> float:
    """``profile_limit_to_power_w`` of a stub profile."""
    return resolution.profile_limit_to_power_w(limit, _profile_of(profile), capacity_wh)


def resolve_nominal_capacity_wh(document: dict[str, Any], profile: str) -> int:
    """``resolve_nominal_capacity_wh`` of the settings and a stub profile."""
    with codec.profile_store(STORE):
        return resolution.resolve_nominal_capacity_wh(_settings(document), _profile_of(profile))


def resolve_full_charge(document: dict[str, Any], profile: Optional[str]) -> Any:
    """``resolve_full_charge`` of the settings and a stub profile (None: without)."""
    with codec.profile_store(STORE):
        return _plain(resolution.resolve_full_charge(_settings(document), _profile_of(profile)))


def resolve_battery_parameters(
    document: dict[str, Any],
    update: Optional[dict[str, Any]],
    profile: str,
    capacity_wh: int,
    point: dict[str, Any],
) -> Any:
    """``resolve_battery_parameters`` of the settings, a stub profile and an operating point."""
    with codec.profile_store(STORE):
        return _plain(
            resolution.resolve_battery_parameters(
                _settings(document, update), _profile_of(profile), capacity_wh, _given_point(point)
            )
        )


def resolve_battery_parameters_without_profile(
    document: dict[str, Any], point: dict[str, Any]
) -> Any:
    """``resolve_battery_parameters_without_profile`` of the settings at an operating point."""
    with codec.profile_store(STORE):
        return _plain(
            resolution.resolve_battery_parameters_without_profile(
                _settings(document), _given_point(point)
            )
        )


def profile_peak_power_w(profile: str, capacity_wh: int, temperature_degC: float) -> Any:
    """``profile_peak_power_w`` of a stub profile."""
    return _plain(
        resolution.profile_peak_power_w(_profile_of(profile), capacity_wh, temperature_degC)
    )


def resolve_battery_power_curves(
    document: dict[str, Any], profile: str, capacity_wh: int, temperature_degC: float
) -> Any:
    """``resolve_battery_power_curves`` of the settings and a stub profile."""
    with codec.profile_store(STORE):
        return _plain(
            resolution.resolve_battery_power_curves(
                _settings(document), _profile_of(profile), capacity_wh, temperature_degC
            )
        )


# --------------------------------------------------------------------------------------
# Methods of BatteriesCommonSettings
# --------------------------------------------------------------------------------------


def _method(document: dict[str, Any], call: Any) -> dict[str, Any]:
    """Run ``call(settings)`` with the stub store; the result and the logged messages."""
    with codec.profile_store(STORE), _logs() as logs:
        result = _plain(call(_settings(document)))
    return {"result": result, "logs": logs}


def method_resolve_nominal_capacity_wh(document: dict[str, Any]) -> dict[str, Any]:
    """``BatteriesCommonSettings.resolve_nominal_capacity_wh``."""
    return _method(document, lambda settings: settings.resolve_nominal_capacity_wh())


def resolve_operating_parameters(
    document: dict[str, Any], point: Optional[dict[str, Any]]
) -> dict[str, Any]:
    """``BatteriesCommonSettings.resolve_operating_parameters``."""
    return _method(document, lambda settings: settings.resolve_operating_parameters(_point(point)))


def resolve_operating_parameters_or_defaults(
    document: dict[str, Any],
    point: Optional[dict[str, Any]],
    report: bool,
    technical_soc_range: bool,
) -> dict[str, Any]:
    """``BatteriesCommonSettings.resolve_operating_parameters_or_defaults``."""
    return _method(
        document,
        lambda settings: settings.resolve_operating_parameters_or_defaults(
            _point(point), report, technical_soc_range
        ),
    )


def check_profile(document: dict[str, Any]) -> dict[str, Any]:
    """``BatteriesCommonSettings.check_profile``."""
    return _method(document, lambda settings: settings.check_profile())


def method_resolve_full_charge(document: dict[str, Any]) -> dict[str, Any]:
    """``BatteriesCommonSettings.resolve_full_charge``."""
    return _method(document, lambda settings: settings.resolve_full_charge())


def resolve_power_curves(
    document: dict[str, Any], point: Optional[dict[str, Any]]
) -> dict[str, Any]:
    """``resolve_power_curves`` of the snapshot ``resolve_operating_parameters(point)``."""
    return _method(
        document,
        lambda settings: settings.resolve_power_curves(
            settings.resolve_operating_parameters(_point(point))
        ),
    )


def uses_profile(document: dict[str, Any], kind: str, name: str) -> bool:
    """``BatteriesCommonSettings.uses_profile``."""
    with codec.profile_store(STORE):
        return _settings(document).uses_profile(kind, name)


def to_storage_params(
    document: dict[str, Any],
    snapshot: str,
    point: Optional[dict[str, Any]],
    use_profile_tables: bool,
    initial_soc_percentage: float,
    is_vehicle: bool,
) -> dict[str, Any]:
    """``to_storage_params`` of a snapshot.

    The snapshot is ``none``, ``resolved`` (strict at ``point``) or ``defaults``
    (``resolve_operating_parameters_or_defaults`` at ``point``, whose ``use_profile_tables``
    then replaces the argument).
    """

    def call(settings: BatteriesCommonSettings) -> Any:
        parameters: Optional[BatteryOperatingParameters] = None
        tables = use_profile_tables
        if snapshot == "resolved":
            parameters = settings.resolve_operating_parameters(_point(point))
        elif snapshot == "defaults":
            parameters, tables = settings.resolve_operating_parameters_or_defaults(
                _point(point), report=False
            )
        return settings.to_storage_params(
            parameters,
            tables,
            initial_soc_percentage=initial_soc_percentage,
            is_vehicle=is_vehicle,
        )

    return _method(document, call)


#: The calls of the case big_capacity: each reads the nominal capacity.
BIG_CAPACITY_CALLS: dict[str, Any] = {
    "resolve_nominal_capacity_wh": lambda settings: settings.resolve_nominal_capacity_wh(),
    "resolve_operating_parameters": lambda settings: settings.resolve_operating_parameters(None),
    "resolve_operating_parameters_or_defaults": (
        lambda settings: settings.resolve_operating_parameters_or_defaults(None, True, False)
    ),
    "check_profile": lambda settings: settings.check_profile(),
    "resolve_power_curves": lambda settings: settings.resolve_power_curves(
        settings.resolve_operating_parameters(None)
    ),
    "to_storage_params": lambda settings: settings.to_storage_params(
        settings.resolve_operating_parameters(None),
        True,
        initial_soc_percentage=50.0,
        is_vehicle=False,
    ),
    "without_profile": lambda settings: resolution.resolve_battery_parameters_without_profile(
        settings, BatteryOperatingPoint()
    ),
    "dump": lambda settings: encode(
        settings.model_dump(
            mode="json",
            include={
                "effective_nominal_capacity_wh": True,
                "effective_max_charge_power_w": True,
                "effective_max_discharge_power_w": True,
                "effective_charging_efficiency": True,
                "effective_discharging_efficiency": True,
            },
        )
    ),
}


def big_capacity(document: dict[str, Any], capacity: Any, call: str) -> dict[str, Any]:
    """A call of ``BIG_CAPACITY_CALLS`` with a capacity of any size.

    ``capacity`` (written as ``pydanticcodec`` writes an int, the case codec takes only ints
    of 64 bits) replaces ``profile_adjustment.nominal_capacity_wh``; None keeps the document.
    """
    if capacity is not None:
        adjustment = {**document.get("profile_adjustment", {})}
        adjustment["nominal_capacity_wh"] = decode(capacity, {}, {})
        document = {**document, "profile_adjustment": adjustment}
    return _method(document, BIG_CAPACITY_CALLS[call])


#: The calls of the case lookup_failure: a lookup of the limit map raises.
LOOKUP_FAILURE_CALLS: dict[str, Any] = {
    "resolve_operating_parameters": BIG_CAPACITY_CALLS["resolve_operating_parameters"],
    "check_profile": BIG_CAPACITY_CALLS["check_profile"],
    "reference_resolution": lambda settings: settings._reference_resolution(),
    "dump": BIG_CAPACITY_CALLS["dump"],
}


def lookup_failure(document: dict[str, Any], call: str) -> dict[str, Any]:
    """A call of ``LOOKUP_FAILURE_CALLS``."""
    return _method(document, LOOKUP_FAILURE_CALLS[call])


def full_charge_failure(document: dict[str, Any], call: str) -> dict[str, Any]:
    """A call of ``LOOKUP_FAILURE_CALLS`` for a profile whose full-charge policy fails."""
    return _method(document, LOOKUP_FAILURE_CALLS[call])


def _vehicle_fields(vehicle: BatteriesCommonSettings, settings: BatteriesCommonSettings) -> Any:
    return {
        "battery_profile": vehicle.battery_profile,
        "fields_set": sorted(vehicle.model_fields_set),
        "original": [settings.battery_profile, sorted(settings.model_fields_set)],
        "unset": encode(vehicle.model_dump(exclude_unset=True)),
    }


#: The calls of the case as_vehicle, of the copy for a vehicle and its settings.
AS_VEHICLE_CALLS: dict[str, Any] = {
    "fields": _vehicle_fields,
    "parameters_or_defaults": lambda vehicle, settings: (
        vehicle.resolve_operating_parameters_or_defaults(None, True, True)
    ),
    "effective": lambda vehicle, settings: vehicle.effective_charging_efficiency,
}


def as_vehicle(document: dict[str, Any], call: str) -> dict[str, Any]:
    """A call of ``AS_VEHICLE_CALLS`` with ``BatteriesCommonSettings.as_vehicle``."""
    return _method(
        document, lambda settings: AS_VEHICLE_CALLS[call](settings.as_vehicle(), settings)
    )


def to_site_datetime(
    document: dict[str, Any], field: str, timezone: Optional[str], naive_object: bool
) -> Any:
    """``to_site_datetime`` in the validator of ``field``, with ``general.timezone``.

    With ``naive_object`` the text of the field is passed as a ``datetime`` without timezone.
    """
    if naive_object:
        document = {**document, field: datetime.datetime.fromisoformat(document[field])}
    with codec.profile_store(STORE), validating_with(SimpleNamespace(timezone=timezone)):
        moment = getattr(_settings(document), field)
    return None if moment is None else [moment.isoformat(), moment.timezone_name]


# --------------------------------------------------------------------------------------
# Measurements
# --------------------------------------------------------------------------------------


class StubMeasurement:
    """``latest_reading`` of fixed values; a sentinel raises (``codec.raised_measurement``)."""

    def __init__(self, values: dict[str, Any]) -> None:
        """Keep the values."""
        self.values = values

    async def latest_reading(
        self, key: str, target_datetime: Any, max_age: Any
    ) -> Optional[float]:
        """Return the reading of the key, None if there is none."""
        if max_age != to_duration("1 hour"):
            raise ValueError(f"Unexpected maximum age {max_age}.")
        value = self.values.get(key)
        error = codec.raised_measurement(value)
        if error is not None:
            raise error
        return value


@contextlib.contextmanager
def _measurement(values: dict[str, Any]) -> Iterator[None]:
    original = coreabc.get_measurement
    setattr(coreabc, "get_measurement", lambda: StubMeasurement(values))
    try:
        yield
    finally:
        setattr(coreabc, "get_measurement", original)


def measure_operating_point(document: dict[str, Any], values: dict[str, Any]) -> dict[str, Any]:
    """``BatteriesCommonSettings.measure_operating_point`` of stub measurements."""
    with _measurement(values):
        return _method(document, lambda settings: asyncio.run(settings.measure_operating_point()))


def resolve_current_operating_parameters_or_defaults(
    document: dict[str, Any], values: dict[str, Any], technical_soc_range: bool
) -> dict[str, Any]:
    """``resolve_current_operating_parameters_or_defaults`` of stub measurements."""
    with _measurement(values):
        return _method(
            document,
            lambda settings: asyncio.run(
                settings.resolve_current_operating_parameters_or_defaults(
                    technical_soc_range=technical_soc_range
                )
            ),
        )


def resolve_current_operating_parameters(
    document: dict[str, Any], values: dict[str, Any]
) -> dict[str, Any]:
    """``resolve_current_operating_parameters`` of stub measurements."""
    with _measurement(values):
        return _method(
            document,
            lambda settings: asyncio.run(settings.resolve_current_operating_parameters()),
        )


# --------------------------------------------------------------------------------------
# Inputs
# --------------------------------------------------------------------------------------

BATTERY: dict[str, Any] = {"device_id": "battery1"}
ADJUSTED: dict[str, Any] = {
    "device_id": "battery1",
    "profile_adjustment": {
        "nominal_capacity_wh": 8000,
        "max_charge_power_w": 3000.0,
        "max_discharge_power_w": 4000.5,
        "full_charge_interval_days": 7.5,
        "full_charge_detect_percentage": 95,
        "charge_efficiency": 0.96,
        "discharge_efficiency": 0.94,
    },
}
CAPACITY: dict[str, Any] = {
    "device_id": "battery1",
    "profile_adjustment": {"nominal_capacity_wh": 5000},
}
EV: dict[str, Any] = {"device_id": "ev1", "min_soc_percentage": 20, "max_soc_percentage": 80}
EV_HIGH: dict[str, Any] = {"device_id": "ev1", "min_soc_percentage": 96, "max_soc_percentage": 100}
LOW: dict[str, Any] = {"device_id": "battery2", "min_soc_percentage": 0, "max_soc_percentage": 3}
FULL: dict[str, Any] = {
    "device_id": "battery1",
    "full_charge_soc_percentage": 90,
    "profile_adjustment": {"full_charge_detect_percentage": 85},
}
POWER_CAPS: dict[str, Any] = {
    "device_id": "battery1",
    "profile_adjustment": {"max_charge_power_w": 9999.5, "max_discharge_power_w": 1500.0},
}

#: Single efficiencies a scaling profile fits its curves to, at each installed limit.
SCALING: list[tuple[str, dict[str, Any]]] = [
    ("none", {}),
    ("both", {"charge_efficiency": 0.9, "discharge_efficiency": 0.93}),
    (
        "limited",
        {
            "nominal_capacity_wh": 40000,
            "max_charge_power_w": 1800.0,
            "max_discharge_power_w": 2500.0,
            "charge_efficiency": 0.87,
            "discharge_efficiency": 1,
        },
    ),
    ("charge only", {"charge_efficiency": 0.85}),
]


def _scaling_calls() -> Iterator[tuple[str, dict[str, Any], str]]:
    """Label, document and profile of each adjustment with each profile of SCALED_PROFILES."""
    for name in SCALED_PROFILES:
        for label, adjustment in SCALING:
            document = {
                "device_id": "battery1",
                "battery_profile": name,
                "profile_adjustment": {"nominal_capacity_wh": 9000, **adjustment},
            }
            yield f"{name} {label}", document, name


POINTS: list[dict[str, Any]] = [
    {},
    {"temperature_degC": 5.0, "soc_factor": 0.973},
    {"temperature_degC": 25.0, "soc_factor": 0.0, "charge_power_w": 2000.0},
    {"temperature_degC": 40.0, "soc_factor": 1.0, "discharge_power_w": 7000.0},
    {
        "temperature_degC": -5.0,
        "soc_factor": 0.02,
        "charge_power_w": 0.0,
        "discharge_power_w": 150.0,
    },
    {"temperature_degC": 60.0, "soc_factor": 0.5},
    {"soc_factor": 0.855, "charge_power_w": 20000.0, "discharge_power_w": 1e-6},
]

#: Operating points at which a lookup of the profile raises: a NaN or infinite SoC in a limit
#: map that holds the temperature (``int()`` of the stub map raises as the rounding of the
#: profile's map does), a NaN power on the efficiency curves (a linear curve reads past its
#: segments, ``IndexError``), and the same values where no lookup reaches them.
LOOKUP_POINTS: list[tuple[str, dict[str, Any]]] = [
    ("nan soc", {"temperature_degC": 25.0, "soc_factor": math.nan}),
    ("inf soc", {"temperature_degC": 25.0, "soc_factor": math.inf}),
    ("-inf soc", {"temperature_degC": 25.0, "soc_factor": -math.inf}),
    ("nan soc cold", {"temperature_degC": -40.0, "soc_factor": math.nan}),
    ("nan temperature", {"temperature_degC": math.nan, "soc_factor": 0.5}),
    ("nan charge power", {"temperature_degC": 25.0, "soc_factor": 0.5, "charge_power_w": math.nan}),
    (
        "nan discharge power",
        {"temperature_degC": 25.0, "soc_factor": 0.5, "discharge_power_w": math.nan},
    ),
]

PROFILE_NAMES = [
    name
    for name, spec in PROFILES.items()
    if not isinstance(spec, list) and name not in SEPARATE_PROFILES
]
ALL_NAMES = [*(name for name in PROFILES if name not in SEPARATE_PROFILES), "missing"]


def _with_profile(document: dict[str, Any], name: str) -> dict[str, Any]:
    return {**document, "battery_profile": name}


def _nested(value: Any, depth: int) -> Any:
    """``value`` inside ``depth`` singleton lists."""
    for _ in range(depth):
        value = [value]
    return value


def _calls(
    case: Case, model: str, inputs: list[tuple[str, Any]], kinds: tuple[str, ...] = KINDS
) -> None:
    for label, value in inputs:
        if model == "BatteriesCommonSettings" and isinstance(value, dict):
            # The default factory of device_id draws a random id.
            value = {"device_id": "battery1", **value}
        for kind in kinds:
            data = json.dumps(value) if kind.startswith("json") else encode(value)
            case.call(f"{model} {kind} {label}", model, data, kind)


def _validate_case() -> Case:
    case = Case(
        "devsettings/battery/validate",
        validate,
        "model_validate and model_validate_json of the battery settings: defaults, a full "
        "document, each constraint and validator broken once, the rate validators with lists, "
        "texts, scalars, nested and ragged input.",
    )
    _calls(
        case,
        "BatteryProfileAdjustment",
        [
            ("defaults", {}),
            ("full", ADJUSTED["profile_adjustment"]),
            ("capacity zero", {"nominal_capacity_wh": 0}),
            ("capacity float", {"nominal_capacity_wh": 8000.0}),
            ("capacity fraction", {"nominal_capacity_wh": 8000.5}),
            ("charge power zero", {"max_charge_power_w": 0}),
            ("discharge power negative", {"max_discharge_power_w": -1.0}),
            ("interval zero", {"full_charge_interval_days": 0.0}),
            ("detect zero", {"full_charge_detect_percentage": 0}),
            ("detect 101", {"full_charge_detect_percentage": 101}),
            ("efficiency zero", {"charge_efficiency": 0.0}),
            ("efficiency above one", {"discharge_efficiency": 1.0000001}),
            ("efficiency one", {"charge_efficiency": 1}),
            ("efficiency string", {"charge_efficiency": "0.9"}),
        ],
    )
    _calls(
        case,
        "BatteryProfileAdjustment",
        [
            ("interval inf", {"full_charge_interval_days": math.inf}),
            ("efficiency nan", {"charge_efficiency": math.nan}),
            ("charge power inf", {"max_charge_power_w": math.inf}),
            ("capacity huge", {"nominal_capacity_wh": 10**30}),
        ],
        ("python", "strict"),
    )
    _calls(
        case,
        "BatteryCapacityEstimationSettings",
        [
            ("required", {"power_key": "battery1-dc-power-w", "positive_power": "charging"}),
            (
                "full",
                {
                    "power_key": "p",
                    "positive_power": "discharging",
                    "measurement_boundary": "battery_dc",
                    "min_soc_change_percentage": 30.5,
                    "max_duration_hours": 744,
                },
            ),
            ("missing", {}),
            ("empty key", {"power_key": "", "positive_power": "charging"}),
            ("bad literal", {"power_key": "p", "positive_power": "both"}),
            (
                "ac boundary",
                {
                    "power_key": "p",
                    "positive_power": "charging",
                    "measurement_boundary": "inverter_ac",
                },
            ),
            (
                "soc change zero",
                {"power_key": "p", "positive_power": "charging", "min_soc_change_percentage": 0},
            ),
            (
                "duration 745",
                {"power_key": "p", "positive_power": "charging", "max_duration_hours": 745},
            ),
        ],
    )
    without_rates: list[tuple[str, Any]] = [
        ("defaults", {}),
        ("battery", BATTERY),
        ("adjusted", ADJUSTED),
        (
            "full",
            {
                **ADJUSTED,
                "battery_profile": "lfp-10k",
                "capacity_estimation": {"power_key": "battery1-dc", "positive_power": "charging"},
                "levelized_cost_of_storage_amt_kwh": 0.12,
                "min_charge_power_w": 100,
                "charge_power_step_w": 100,
                "adapter_supports_discharge_limit": True,
                "adapter_supports_peak_shaving": True,
                "pv_charge_switchable": True,
                "min_soc_percentage": 10,
                "max_soc_percentage": 90,
                "min_soc_max_duration_h": 6,
                "soc_value_steps": [[60, 0.3], [80, 0.22]],
                "full_charge_soc_percentage": 100,
                "full_charge_allow_grid": True,
                "full_charge_completion": "measurement",
                "full_charge_completed_measurement_key": "counter",
                "full_charge_hold_hours": 4,
                "full_charge_max_hold_hours": 10.5,
                "reserve_soc_percentage": 40,
            },
        ),
        ("empty profile", {"battery_profile": ""}),
        ("min soc above max", {"min_soc_percentage": 60, "max_soc_percentage": 50}),
        ("min soc 101", {"min_soc_percentage": 101}),
        ("reserve below min", {"min_soc_percentage": 20, "reserve_soc_percentage": 10}),
        ("reserve above max", {"max_soc_percentage": 80, "reserve_soc_percentage": 81}),
        (
            "reserve at bounds",
            {"min_soc_percentage": 20, "max_soc_percentage": 80, "reserve_soc_percentage": 80},
        ),
        (
            "detect above full",
            {
                "full_charge_soc_percentage": 90,
                "profile_adjustment": {"full_charge_detect_percentage": 91},
            },
        ),
        (
            "min charge above max",
            {"min_charge_power_w": 3000.5, "profile_adjustment": {"max_charge_power_w": 3000.0}},
        ),
        (
            "min charge none",
            {"min_charge_power_w": None, "profile_adjustment": {"max_charge_power_w": 30.0}},
        ),
        ("default min charge above max", {"profile_adjustment": {"max_charge_power_w": 30.0}}),
        ("step below 10", {"charge_power_step_w": 9.99}),
        ("bad completion", {"full_charge_completion": "voltage"}),
        ("full soc zero", {"full_charge_soc_percentage": 0}),
        ("hold zero", {"full_charge_max_hold_hours": 0}),
        ("export none", {"grid_export_rates": None}),
        ("export empty", {"grid_export_rates": []}),
        ("export sorted", {"grid_export_rates": [1.0, 0.5, 0.5, 0.25]}),
        ("export zero", {"grid_export_rates": [0.0, 0.5]}),
        ("export above one", {"grid_export_rates": [1.5]}),
        ("export nested", {"grid_export_rates": [[0.5, 0.25]]}),
        ("export ragged", {"grid_export_rates": [0.5, [0.25]]}),
        ("export scalar", {"grid_export_rates": 0.5}),
        ("export text", {"grid_export_rates": "[0.75, 0.25 0.5,,]"}),
        ("export text empty", {"grid_export_rates": ""}),
        ("export text bad", {"grid_export_rates": "0.5, half"}),
        ("export strings", {"grid_export_rates": ["0.5", " 0.25 "]}),
        ("export bools", {"grid_export_rates": [True]}),
        ("export dict", {"grid_export_rates": {"a": 0.5}}),
        ("discharge none", {"discharge_rates": None}),
        ("discharge empty", {"discharge_rates": []}),
        ("discharge text empty", {"discharge_rates": "[]"}),
        ("discharge sorted", {"discharge_rates": [0.9, 0.1, 0.9]}),
        ("discharge zero", {"discharge_rates": [0.0]}),
        ("discharge nested", {"discharge_rates": [[0.5]]}),
        ("discharge nested empty", {"discharge_rates": [[]]}),
        ("discharge text", {"discharge_rates": " 0.5\t1 "}),
        ("steps none", {"soc_value_steps": None}),
        ("steps empty", {"soc_value_steps": []}),
        ("steps one", {"soc_value_steps": [[80, 0.25]]}),
        ("steps soc zero", {"soc_value_steps": [[0, 0.25]]}),
        ("steps soc 100.5", {"soc_value_steps": [[100.5, 0.25]]}),
        ("steps negative amount", {"soc_value_steps": [[50, -0.01]]}),
        ("steps not ascending", {"soc_value_steps": [[60, 0.3], [60, 0.2]]}),
        ("steps rising", {"soc_value_steps": [[60, 0.2], [80, 0.3]]}),
        ("steps triple", {"soc_value_steps": [[60, 0.2, 1]]}),
        ("extra ignored", {**BATTERY, "capacity_wh": 8000}),
        ("lcos negative", {"levelized_cost_of_storage_amt_kwh": -0.01}),
        ("reserve mode margin", {"reserve_mode": "load_margin"}),
        ("reserve mode unknown", {"reserve_mode": "margin"}),
        ("pv charge limit", {"adapter_supports_pv_charge_limit": True}),
    ]
    _calls(case, "BatteriesCommonSettings", without_rates)
    _calls(
        case,
        "BatteriesCommonSettings",
        [
            ("lcos inf", {"levelized_cost_of_storage_amt_kwh": math.inf}),
            ("min charge inf", {"min_charge_power_w": math.inf}),
            ("rates inf", {"charge_rates": [0.5, math.inf]}),
            ("export nan", {"grid_export_rates": [math.nan]}),
            ("export inf text", {"grid_export_rates": "inf"}),
            ("export huge int", {"grid_export_rates": [10**400]}),
            ("export bytes", {"grid_export_rates": [b"0.5"]}),
            ("discharge inf", {"discharge_rates": [math.inf]}),
            ("steps nan", {"soc_value_steps": [[math.nan, 0.1]]}),
            ("steps inf amount", {"soc_value_steps": [[50, math.inf]]}),
            ("export tuple", {"grid_export_rates": (0.5, 0.25)}),
            ("export set", {"grid_export_rates": {0.5}}),
        ],
        ("python", "strict"),
    )
    # The validator of charge_rates returns a numpy array: the lax modes iterate it, the
    # strict ones refuse it with the array as input.
    _calls(
        case,
        "BatteriesCommonSettings",
        [
            ("rates none", {"charge_rates": None}),
            ("rates sorted", {"charge_rates": [1.0, 0.5, 0.0, 0.5]}),
            ("rates empty", {"charge_rates": []}),
            ("rates negative", {"charge_rates": [-0.1]}),
            ("rates above one", {"charge_rates": [0.5, 1.01]}),
            ("rates text", {"charge_rates": "[0.25,0.75]"}),
            ("rates text bad", {"charge_rates": "[a]"}),
            ("rates nested", {"charge_rates": [[0.5, 0.25], [1.0, 0.0]]}),
            ("rates ragged", {"charge_rates": [[0.5], 0.25]}),
            ("rates scalar", {"charge_rates": 0.5}),
            ("rates dict", {"charge_rates": {"a": 1}}),
            ("rates many", {"charge_rates": [index / 1200 for index in range(1201)]}),
        ],
    )
    _calls(
        case,
        "BatteriesCommonSettings",
        [("rates nan", {"charge_rates": [math.nan, 0.5]})],
        ("python", "strict"),
    )
    # np.unique of both zeros: the sort decides which zero stays.
    _calls(
        case,
        "BatteriesCommonSettings",
        [
            (f"charge_rates signed zeros {values!r}", {"charge_rates": list(values)})
            for values in [
                *itertools.permutations([0.0, -0.0, 0.5]),
                *itertools.permutations([0.0, -0.0, 0.25, 1.0]),
                *sorted(set(itertools.permutations([0.0, 0.0, -0.0, -0.0, 0.5]))),
                (0.0015907543070319274, 0.0, 1.0, 0.8550050755441595, -0.0),
                (0.5, -0.0, 0.0, -0.0, 0.75, 0.0, 0.25, -0.0),
                (-0.0, 0.0) * 8 + (0.5,),
            ]
        ],
        ("python", "json"),
    )
    # numpy's limit of 64 dimensions: shape discovery reports the depth when sequences
    # remain at depth 64, and raggedness found above it first.
    _calls(
        case,
        "BatteriesCommonSettings",
        [
            (f"{field} depth {depth}", {field: _nested(0.5, depth)})
            for field in ("charge_rates", "discharge_rates", "grid_export_rates")
            for depth in (64, 65, 66)
        ]
        + [
            ("charge_rates depth 63 around mixed", {"charge_rates": _nested([0.5, [0.5]], 63)}),
            (
                "charge_rates depth 63 around ragged",
                {"charge_rates": _nested([[0.5], [0.5, 0.6]], 63)},
            ),
            (
                "charge_rates depth 62 around ragged",
                {"charge_rates": _nested([[0.5], [0.5, 0.6]], 62)},
            ),
            ("charge_rates long and pair", {"charge_rates": [_nested(0.5, 70), [0.5, 0.6]]}),
            ("charge_rates two long", {"charge_rates": [_nested(0.5, 70), _nested(0.5, 70)]}),
            ("charge_rates depth 65 around text", {"charge_rates": _nested("x", 65)}),
            ("grid_export_rates depth 64 around empty", {"grid_export_rates": _nested([], 63)}),
            ("grid_export_rates depth 65 around empty", {"grid_export_rates": _nested([], 64)}),
        ],
        ("python", "json"),
    )
    # Instances of the nested models, as an in-process caller builds them.
    _calls(
        case,
        "BatteriesCommonSettings",
        [
            (
                "instances",
                {
                    "profile_adjustment": BatteryProfileAdjustment(nominal_capacity_wh=9000),
                    "capacity_estimation": BatteryCapacityEstimationSettings(
                        power_key="battery1-power-w", positive_power="charging"
                    ),
                },
            )
        ],
        ("python", "strict"),
    )
    return case


def _assign_case() -> Case:
    case = Case(
        "devsettings/battery/assign",
        assign,
        "Assignment to the battery settings (validate_assignment): the field validators and "
        "the model validator run again.",
    )
    for model, data, field, value in (
        ("BatteryProfileAdjustment", {}, "nominal_capacity_wh", 9000),
        ("BatteryProfileAdjustment", {}, "charge_efficiency", 0),
        ("BatteriesCommonSettings", BATTERY, "min_soc_percentage", 30),
        ("BatteriesCommonSettings", BATTERY, "min_soc_percentage", 101),
        ("BatteriesCommonSettings", EV, "max_soc_percentage", 10),
        ("BatteriesCommonSettings", BATTERY, "grid_export_rates", "1.0 0.5"),
        ("BatteriesCommonSettings", BATTERY, "grid_export_rates", [2.0]),
        ("BatteriesCommonSettings", BATTERY, "discharge_rates", None),
        ("BatteriesCommonSettings", BATTERY, "charge_rates", [0.5, 0.1]),
        ("BatteriesCommonSettings", BATTERY, "soc_value_steps", [[50, 1]]),
        ("BatteriesCommonSettings", BATTERY, "reserve_soc_percentage", 50),
        ("BatteriesCommonSettings", EV, "reserve_soc_percentage", 90),
        ("BatteriesCommonSettings", BATTERY, "profile_adjustment", {"max_charge_power_w": 10.0}),
        ("BatteriesCommonSettings", BATTERY, "battery_profile", "lfp-10k"),
        ("BatteriesCommonSettings", BATTERY, "full_charge_completion", "measurement"),
    ):
        case.call(f"{model} {field}={value!r}", model, encode(data), field, encode(value))
    return case


def _dump_case() -> Case:
    case = Case(
        "devsettings/battery/dump",
        dump,
        "model_dump and model_dump_json of the battery settings with the computed fields of "
        "the reference resolution over the stub profiles.",
    )
    options: list[dict[str, Any]] = [
        {},
        {"mode": "json"},
        {"exclude_unset": True},
        {"exclude_defaults": True},
        {"exclude_none": True},
        {"indent": 2},
    ]
    for option in options:
        case.call(
            f"BatteryProfileAdjustment {option!r}",
            "BatteryProfileAdjustment",
            encode(ADJUSTED["profile_adjustment"]),
            option,
        )
        case.call(
            f"BatteryCapacityEstimationSettings {option!r}",
            "BatteryCapacityEstimationSettings",
            encode({"power_key": "p", "positive_power": "charging"}),
            option,
        )
    documents = [BATTERY, ADJUSTED, CAPACITY, EV, FULL, POWER_CAPS]
    for index, document in enumerate(documents):
        case.call(
            f"BatteriesCommonSettings doc #{index} {{}}",
            "BatteriesCommonSettings",
            encode(document),
            {},
        )
        case.call(
            f"BatteriesCommonSettings doc #{index} json",
            "BatteriesCommonSettings",
            encode(document),
            {"mode": "json"},
        )
    for name in ALL_NAMES:
        for index, document in enumerate((BATTERY, CAPACITY, EV_HIGH)):
            case.call(
                f"BatteriesCommonSettings {name} doc #{index}",
                "BatteriesCommonSettings",
                encode(_with_profile(document, name)),
                {"mode": "json"},
            )
    for option in options[2:]:
        case.call(
            f"BatteriesCommonSettings lfp-10k {option!r}",
            "BatteriesCommonSettings",
            encode(_with_profile(ADJUSTED, "lfp-10k")),
            option,
        )
        case.call(
            f"BatteriesCommonSettings defaults {option!r}",
            "BatteriesCommonSettings",
            encode(BATTERY),
            option,
        )
    # The store error that no ``except`` of the reference resolution catches fails the dump
    # where an effective field is dumped, and only there (``include`` as a dict: the codec
    # writes no sets).
    for label, option in (
        (
            "include",
            {"include": {"device_id": True, "battery_profile": True, "measurement_keys": True}},
        ),
        (
            "include effective",
            {"include": {"device_id": True, "effective_max_charge_power_w": True}},
        ),
        (
            "include json",
            {
                "mode": "json",
                "include": {"device_id": True, "battery_profile": True, "measurement_keys": True},
            },
        ),
    ):
        case.call(
            f"BatteriesCommonSettings runtime {label}",
            "BatteriesCommonSettings",
            encode(_with_profile(BATTERY, "runtime")),
            option,
        )
    return case


def _describe_case() -> Case:
    case = Case(
        "devsettings/battery/describe",
        describe,
        "model_fields and model_computed_fields of the battery settings.",
    )
    for model in REGISTRY.models:
        case.call(model, model)
    return case


def _stub_profiles_case() -> Case:
    case = Case(
        "devsettings/battery/stub_profiles",
        stub_profiles,
        "The stub battery profiles the other battery cases resolve with, as data.",
    )
    case.call("profiles")
    return case


def _resolution_cases() -> list[Case]:
    soc = Case(
        "devsettings/battery/resolve_soc_range",
        resolve_soc_range,
        "resolve_soc_range: the settings alone, within the technical bounds of each profile, "
        "both empty ranges.",
    )
    for name in [None, *PROFILE_NAMES]:
        for label, document, update in (
            ("battery", BATTERY, None),
            ("ev", EV, None),
            ("ev high", EV_HIGH, None),
            ("low", LOW, None),
            ("min above max", BATTERY, {"min_soc_percentage": 60, "max_soc_percentage": 50}),
        ):
            soc.call(f"{label} {name}", document, update, name)
    limit = Case(
        "devsettings/battery/profile_limit_to_power_w",
        profile_limit_to_power_w,
        "profile_limit_to_power_w in each unit, and the unit errors.",
    )
    for name in ("lfp-10k", "watt-model", "amp-model", "amp-novolt", "bad-unit"):
        for value, capacity in ((0.5, 10240), (1e-3, 1), (-2.0, 7), (37.25, 0)):
            limit.call(f"{name} {value} {capacity}", value, name, capacity)
    nominal = Case(
        "devsettings/battery/resolve_nominal_capacity_wh",
        resolve_nominal_capacity_wh,
        "resolve_nominal_capacity_wh: adjustment, rounded profile capacity (at least 1), the "
        "generic profile without adjustment.",
    )
    full = Case(
        "devsettings/battery/resolve_full_charge",
        resolve_full_charge,
        "resolve_full_charge: adjustment, profile, defaults, capped by the technical maximum.",
    )
    for name in PROFILE_NAMES:
        for label, document in (
            ("battery", BATTERY),
            ("capacity", CAPACITY),
            ("adjusted", ADJUSTED),
        ):
            nominal.call(f"{label} {name}", document, name)
    for name in [None, *PROFILE_NAMES]:
        for label, document in (("battery", BATTERY), ("adjusted", ADJUSTED), ("full", FULL)):
            full.call(f"{label} {name}", document, name)
    parameters = Case(
        "devsettings/battery/resolve_battery_parameters",
        resolve_battery_parameters,
        "resolve_battery_parameters of each profile at several operating points: caps of the "
        "profile and the installation, inhibited directions, measured powers, efficiencies of "
        "each curve kind, the empty SoC ranges and the unit errors.",
    )
    for name in PROFILE_NAMES:
        for label, document, update in (
            ("battery", BATTERY, None),
            ("adjusted", ADJUSTED, None),
            ("caps", POWER_CAPS, None),
            ("ev high", EV_HIGH, None),
            ("min above max", BATTERY, {"min_soc_percentage": 60, "max_soc_percentage": 50}),
        ):
            for index, point in enumerate(POINTS):
                if update is not None and index > 0:
                    continue
                parameters.call(
                    f"{label} {name} point #{index}", document, update, name, 8000, point
                )
    for capacity_wh in (1, 0):
        parameters.call(f"capacity {capacity_wh}", BATTERY, None, "lfp-10k", capacity_wh, {})
    for name in PROFILE_NAMES:
        for label, point in LOOKUP_POINTS:
            parameters.call(f"{label} {name}", BATTERY, None, name, 8000, point)
    for label, document, name in _scaling_calls():
        for index in (0, 1, 2, 4):
            parameters.call(f"{label} point #{index}", document, None, name, 9000, POINTS[index])
    without = Case(
        "devsettings/battery/resolve_battery_parameters_without_profile",
        resolve_battery_parameters_without_profile,
        "resolve_battery_parameters_without_profile: the adjustment and the former defaults.",
    )
    for label, document in (
        ("battery", BATTERY),
        ("adjusted", ADJUSTED),
        ("capacity", CAPACITY),
        ("caps", POWER_CAPS),
    ):
        for index, point in enumerate(POINTS[:3]):
            without.call(f"{label} point #{index}", document, point)
    peak = Case(
        "devsettings/battery/profile_peak_power_w",
        profile_peak_power_w,
        "profile_peak_power_w of each profile at three temperatures.",
    )
    curves = Case(
        "devsettings/battery/resolve_battery_power_curves",
        resolve_battery_power_curves,
        "resolve_battery_power_curves of each profile: tables per SoC percent and the sampled "
        "efficiency curves.",
    )
    for name in PROFILE_NAMES:
        for temperature in (25.0, 2.5, 47.0):
            peak.call(f"{name} {temperature}", name, 8000, temperature)
        for label, document in (("battery", BATTERY), ("caps", POWER_CAPS)):
            for temperature in (25.0, 48.0):
                curves.call(f"{label} {name} {temperature}", document, name, 8000, temperature)
    for label, document, name in _scaling_calls():
        for temperature in (25.0, 5.0):
            curves.call(f"{label} {temperature}", document, name, 9000, temperature)
    curves.call("capacity zero", BATTERY, "lfp-10k", 0, 25.0)
    curves.call("sloped capacity 8995", BATTERY, "sloped", 8995, 25.0)
    curves.call("sloped capacity 7313", POWER_CAPS, "sloped", 7313, 25.0)
    return [soc, limit, nominal, full, parameters, without, peak, curves]


def _method_cases() -> list[Case]:
    nominal = Case(
        "devsettings/battery/method_resolve_nominal_capacity_wh",
        method_resolve_nominal_capacity_wh,
        "BatteriesCommonSettings.resolve_nominal_capacity_wh, with the errors of loading.",
    )
    check = Case(
        "devsettings/battery/check_profile",
        check_profile,
        "BatteriesCommonSettings.check_profile: errors and warnings of each profile.",
    )
    full = Case(
        "devsettings/battery/method_resolve_full_charge",
        method_resolve_full_charge,
        "BatteriesCommonSettings.resolve_full_charge, also without a usable profile.",
    )
    strict = Case(
        "devsettings/battery/resolve_operating_parameters",
        resolve_operating_parameters,
        "BatteriesCommonSettings.resolve_operating_parameters of each profile.",
    )
    defaults = Case(
        "devsettings/battery/resolve_operating_parameters_or_defaults",
        resolve_operating_parameters_or_defaults,
        "resolve_operating_parameters_or_defaults: the generic profile and the former "
        "defaults for each kind of unusable profile, the logged message, the technical SoC "
        "range of a vehicle.",
    )
    curves = Case(
        "devsettings/battery/resolve_power_curves",
        resolve_power_curves,
        "resolve_power_curves of the resolved snapshot.",
    )
    for name in ALL_NAMES:
        for label, document in (
            ("battery", BATTERY),
            ("adjusted", ADJUSTED),
            ("caps", POWER_CAPS),
            ("ev high", EV_HIGH),
            ("low", LOW),
        ):
            settings = _with_profile(document, name)
            nominal.call(f"{label} {name}", settings)
            check.call(f"{label} {name}", settings)
            full.call(f"{label} {name}", settings)
            strict.call(f"{label} {name}", settings, None)
            if label in ("battery", "caps"):
                curves.call(f"{label} {name}", settings, POINTS[1])
            for report, technical in ((True, False), (True, True), (False, False)):
                defaults.call(
                    f"{label} {name} {report} {technical}", settings, None, report, technical
                )
    for index, point in enumerate(POINTS):
        strict.call(f"lfp-10k point #{index}", _with_profile(ADJUSTED, "lfp-10k"), point)
        defaults.call(f"cold point #{index}", _with_profile(BATTERY, "cold"), point, True, False)
    defaults.call("generic broken", {**_with_profile(BATTERY, "missing")}, None, True, False)
    for label, point in LOOKUP_POINTS:
        settings = _with_profile(BATTERY, "lfp-10k")
        strict.call(f"lfp-10k {label}", settings, point)
        defaults.call(f"lfp-10k {label}", settings, point, True, False)
        curves.call(f"lfp-10k {label}", settings, point)
    # The adjustment exactly at the peaks of lfp-10k (4000 W, 10240 W): no warning.
    for charge_w, discharge_w in ((4000.0, 10240.0), (4000.5, 10239.5)):
        check.call(
            f"lfp-10k at peak {charge_w} {discharge_w}",
            {
                "device_id": "battery1",
                "battery_profile": "lfp-10k",
                "profile_adjustment": {
                    "max_charge_power_w": charge_w,
                    "max_discharge_power_w": discharge_w,
                },
            },
        )
    # Charge levels below the minimum charge power, over the 4000 W of lfp-10k.
    for minimum, rates in (
        (4000.0, None),
        (4000.5, None),
        (4000.5, []),
        (2500.25, [0.0, 0.5]),
        (2000.0, [0.0, 0.5]),
        (100.0, [0.0]),
        (None, [0.01]),
    ):
        settings = {**_with_profile(BATTERY, "lfp-10k"), "min_charge_power_w": minimum}
        if rates != []:
            settings["charge_rates"] = rates
        check.call(f"lfp-10k minimum {minimum} rates {rates}", settings)
    uses = Case(
        "devsettings/battery/uses_profile",
        uses_profile,
        "BatteriesCommonSettings.uses_profile.",
    )
    for kind, name in (("battery", "lfp-10k"), ("battery", "generic-lfp"), ("inverter", "lfp-10k")):
        uses.call(f"{kind} {name}", _with_profile(BATTERY, "lfp-10k"), kind, name)
    storage = Case(
        "devsettings/battery/to_storage_params",
        to_storage_params,
        "to_storage_params of a resolved, a defaulted and no snapshot, with and without "
        "profile tables, for a battery and a vehicle.",
    )
    storage_names = (
        "lfp-10k",
        "generic-lfp",
        "watt-model",
        "cold",
        "nodischarge",
        "amp-novolt",
        "bad-unit",
        "missing",
        "broken",
        "runtime",
    )
    variants = (
        ("none", True, False),
        ("none", False, False),
        ("resolved", True, False),
        ("resolved", False, False),
        ("defaults", True, False),
        ("resolved", True, True),
        ("defaults", True, True),
    )
    for name in storage_names:
        for label, document in (
            ("battery", {**BATTERY, "charge_rates": [0.5, 1.0, 0.25]}),
            (
                "adjusted",
                {
                    **ADJUSTED,
                    "levelized_cost_of_storage_amt_kwh": 0.08,
                    "adapter_supports_peak_shaving": True,
                    "charge_power_step_w": 50,
                },
            ),
        ):
            settings = _with_profile(document, name)
            for snapshot, tables, vehicle in variants:
                storage.call(
                    f"{label} {name} {snapshot} {tables} vehicle={vehicle}",
                    settings,
                    snapshot,
                    POINTS[3],
                    tables,
                    42.5,
                    vehicle,
                )
    # Charge rates of both signs of zero: np.unique keeps -0.0 here, and the storage
    # parameters carry it.
    signed_zeros = {
        **BATTERY,
        "charge_rates": [0.0015907543070319274, 0.0, 1.0, 0.8550050755441595, -0.0],
    }
    for snapshot, tables, vehicle in (
        ("resolved", True, False),
        ("resolved", False, False),
        ("defaults", True, False),
    ):
        storage.call(
            f"signed zeros lfp-10k {snapshot} {tables} vehicle={vehicle}",
            _with_profile(signed_zeros, "lfp-10k"),
            snapshot,
            POINTS[3],
            tables,
            42.5,
            vehicle,
        )
    for label, document, _ in _scaling_calls():
        storage.call(label, document, "defaults", POINTS[0], True, 42.5, True)
    # Levels below the minimum charge power are no choice of the plan.
    for minimum, rates in (
        (1000.0, [0.0, 0.1, 0.25, 0.250001, 1.0]),
        (1000.0, [0.1, 0.2]),
        (4000.5, None),
        (None, [0.0, 0.001]),
    ):
        for snapshot, point in (("resolved", POINTS[0]), ("resolved", POINTS[5])):
            storage.call(
                f"minimum {minimum} rates {rates} {point}",
                {
                    **_with_profile(BATTERY, "lfp-10k"),
                    "min_charge_power_w": minimum,
                    "charge_rates": rates,
                },
                snapshot,
                point,
                True,
                42.5,
                False,
            )
    return [nominal, check, full, strict, defaults, curves, uses, storage]


def _as_vehicle_case() -> Case:
    case = Case(
        "devsettings/battery/as_vehicle",
        as_vehicle,
        "as_vehicle: the vehicle profile where none is given, which stays unset, an explicit "
        "profile, and the vehicle profile as the fallback of an unusable one.",
    )
    for label, document in (
        ("default", CAPACITY),
        ("explicit", _with_profile(CAPACITY, "lfp-10k")),
        ("explicit default", _with_profile(CAPACITY, "generic-lfp")),
        ("missing", _with_profile(CAPACITY, "missing")),
        ("no capacity", BATTERY),
    ):
        for call in AS_VEHICLE_CALLS:
            case.call(f"{label} {call}", document, call)
    return case


def _to_site_datetime_case() -> Case:
    case = Case(
        "devsettings/battery/to_site_datetime",
        to_site_datetime,
        "Date times of the battery settings without timezone, read in general.timezone (UTC "
        "for a location without one), and with an offset, which keeps its instant.",
    )
    for field in ("min_soc_deadline_datetime", "charge_start_datetime"):
        for timezone in ("America/New_York", "Asia/Kolkata", None, ""):
            for value in ("2026-07-16T07:00:00", "2026-01-15 07:00", "2026-07-16T07:00:00+02:00"):
                case.call(
                    f"{field} {timezone!r} {value}",
                    {**BATTERY, field: value},
                    field,
                    timezone,
                    False,
                )
            case.call(
                f"{field} {timezone!r} object",
                {**BATTERY, field: "2026-07-16T07:00:00"},
                field,
                timezone,
                True,
            )
    # The hour that the change to summer time skips, and the one the change back repeats.
    for value in ("2026-03-29T02:30:00", "2026-10-25T02:30:00"):
        case.call(
            f"Europe/Berlin {value}",
            {**BATTERY, "charge_start_datetime": value},
            "charge_start_datetime",
            "Europe/Berlin",
            False,
        )
    case.call("none", BATTERY, "charge_start_datetime", "Europe/Berlin", False)
    return case


MEASURED: dict[str, Any] = {
    "battery1-temperature-degc": 12.5,
    "battery1-soc-factor": 0.42,
    "battery1-charge-power-w": -1200.0,
    "battery1-discharge-power-w": 0.0,
}


def _big_capacity_case() -> Case:
    case = Case(
        "devsettings/battery/big_capacity",
        big_capacity,
        "Nominal capacities beyond 64 bits, of the profile adjustment (2**63, 10**40, 10**340) "
        "and rounded from a profile (1e19, 1e300, the largest float), through the methods and "
        "the computed fields: the int is kept, a float of it is taken where Python takes one.",
    )
    for label, capacity in (("2**63", 2**63), ("10**40", 10**40), ("10**340", 10**340)):
        for name in ("capacity-1e19", "lfp-10k", "watt-model"):
            for call in BIG_CAPACITY_CALLS:
                case.call(
                    f"{name} {call} adjusted {label}",
                    _with_profile(BATTERY, name),
                    encode(capacity),
                    call,
                )
    for name in BIG_CAPACITY_PROFILES:
        for call in BIG_CAPACITY_CALLS:
            case.call(f"{name} {call}", _with_profile(BATTERY, name), None, call)
    return case


def _lookup_failure_case() -> Case:
    case = Case(
        "devsettings/battery/lookup_failure",
        lookup_failure,
        "A limit map whose lookup raises UnicodeError, a subclass of ValueError: the direct "
        "resolution raises it, check_profile reports it, the reference resolution and the "
        "computed fields take it for an unresolvable battery.",
    )
    for name in LOOKUP_FAILURE_PROFILES:
        for call in LOOKUP_FAILURE_CALLS:
            case.call(f"{name} {call}", _with_profile(BATTERY, name), call)
    return case


def _full_charge_failure_case() -> Case:
    case = Case(
        "devsettings/battery/full_charge_failure",
        full_charge_failure,
        "A profile with a technical maximum SoC of NaN: math.floor of it raises ValueError in "
        "the full-charge policy, which fails the reference resolution and the dump of the "
        "computed fields.",
    )
    for name in FULL_CHARGE_FAILURE_PROFILES:
        for call in LOOKUP_FAILURE_CALLS:
            case.call(f"{name} {call}", _with_profile(BATTERY, name), call)
    return case


def _measurement_cases() -> list[Case]:
    point = Case(
        "devsettings/battery/measure_operating_point",
        measure_operating_point,
        "measure_operating_point of stub measurements: values, defaults for missing and "
        "non-finite values, clamping, failed queries and their warnings.",
    )
    for label, values in (
        ("none", {}),
        ("measured", MEASURED),
        (
            "clamped",
            {
                "battery1-soc-factor": 1.5,
                "battery1-temperature-degc": math.inf,
                "battery1-charge-power-w": math.nan,
                "battery1-discharge-power-w": -2500.5,
            },
        ),
        ("negative soc", {"battery1-soc-factor": -0.25, "battery1-charge-power-w": 1.0}),
        (
            "failing",
            {
                "battery1-soc-factor": ["raise", "RuntimeError", "Measurement not ready."],
                "battery1-temperature-degc": 31.0,
                "battery1-charge-power-w": ["raise", "OSError", "disk"],
                "battery1-discharge-power-w": ["raise", "ValueError", "bad key"],
            },
        ),
    ):
        point.call(label, BATTERY, values)
    current = Case(
        "devsettings/battery/resolve_current_operating_parameters",
        resolve_current_operating_parameters,
        "resolve_current_operating_parameters of stub measurements.",
    )
    current_defaults = Case(
        "devsettings/battery/resolve_current_operating_parameters_or_defaults",
        resolve_current_operating_parameters_or_defaults,
        "resolve_current_operating_parameters_or_defaults of stub measurements.",
    )
    for name in ("lfp-10k", "generic-lfp", "cold", "missing"):
        for label, values in (("none", {}), ("measured", MEASURED)):
            current.call(f"{name} {label}", _with_profile(CAPACITY, name), values)
            current_defaults.call(f"{name} {label}", _with_profile(BATTERY, name), values, False)
    return [point, current, current_defaults]


def np_sort_unique(values: list[float]) -> dict[str, list[float]]:
    """``np.sort`` and ``np.unique`` of a float64 array, as the rate validators sort."""
    array = np.array(values, dtype=float)
    return {"sort": np.sort(array).tolist(), "unique": np.unique(array).tolist()}


#: An input of 384 values that reaches the std::sort fallback of the quicksort (the pivot
#: samples of each partition hold the largest remaining value), in 128ths, "-0" for -0.0.
FALLBACK_SORT_INPUT_128THS = (
    "128 128 128 128 120 120 120 -0 35 46 0 0 116 119 119 119 118 118 118 118 0 -0 "
    "-0 41 116 0 -0 32 116 116 0 114 127 127 127 127 113 113 113 0 120 120 38 49 0 "
    "-0 124 125 124 115 115 115 123 123 123 124 124 124 122 122 -0 35 46 0 0 -0 37 "
    "48 0 -0 -0 39 50 117 117 113 120 114 114 114 121 125 125 125 -0 34 45 0 117 "
    "116 116 116 0 -0 128 128 128 128 127 -0 40 51 0 -0 -0 116 0 0 -0 33 44 126 126 "
    "126 126 120 121 121 121 37 48 0 -0 -0 39 50 0 124 124 124 124 0 123 123 123 "
    "123 0 117 34 45 0 0 -0 36 47 113 113 113 113 49 0 -0 122 122 122 122 121 121 "
    "121 121 115 115 115 115 117 117 118 118 118 117 0 -0 37 48 0 114 120 120 120 "
    "120 114 114 41 114 114 119 127 127 128 128 128 128 127 127 119 119 119 114 114 "
    "-0 -0 38 125 125 125 125 126 126 126 126 -0 42 0 0 -0 33 44 0 0 -0 35 46 124 "
    "124 124 124 48 0 123 123 123 123 115 115 115 118 118 118 118 115 43 0 0 116 "
    "116 116 117 117 122 122 122 122 121 121 121 121 117 117 -0 40 51 115 115 115 "
    "42 0 0 -0 33 44 0 0 120 120 120 120 0 -0 37 48 0 127 128 128 128 127 127 116 "
    "119 119 119 119 116 116 116 125 125 125 45 126 126 126 113 113 113 113 -0 38 "
    "49 0 -0 -0 40 124 124 126 126 126 126 122 -0 33 44 115 0 -0 113 118 118 118 "
    "118 113 113 0 -0 -0 122 123 123 123 123 41 114 114 114 114 43 0 0 127 127 127 "
    "0 125 125 125 125 119 119 119 119 49 0 -0 -0 117 122 122 122 121 121 121 117 "
    "117 117 44 0 0 -0 35 46 0 0 -0"
)


def _np_sort_inputs() -> list[tuple[str, list[float]]]:
    """Return arrays with both zeros, of fixed seeded draws, and one that reaches the fallback.

    Every length up to 70 (the sorting networks end at 64), then lengths that the vector
    partition splits, from pools of few and of many values.
    """
    rng = random.Random(20261212)  # noqa: S311 - a fixed sample, no secret
    pools: dict[str, list[float]] = {
        "zeros": [0.0, -0.0],
        "few": [0.0, -0.0, 0.5, 1.0],
        "mixed": [0.0, -0.0, 0.0, -0.0, 0.125, 0.25, 0.5, 0.75, 1.0, math.nan],
    }
    inputs: list[tuple[str, list[float]]] = []
    for length in [*range(2, 71), 80, 95, 96, 97, 100, 127, 128, 129, 200, 257, 300, 513, 1100]:
        for name, pool in pools.items():
            values = [rng.choice(pool) for _ in range(length)]
            inputs.append((f"{name} {length}", values))
        values = [
            rng.choice([0.0, -0.0]) if rng.random() < 0.3 else rng.random() for _ in range(length)
        ]
        inputs.append((f"random {length}", values))
    fallback = [
        -0.0 if part == "-0" else int(part) / 128 for part in FALLBACK_SORT_INPUT_128THS.split()
    ]
    inputs.append(("fallback 384", fallback))
    return inputs


def np_array_print(values: list[float]) -> dict[str, str]:
    """``repr`` and ``str`` of the float64 array of ``values``."""
    array = np.array(values, dtype=float)
    return {"repr": repr(array), "str": str(array)}


def _np_print_inputs() -> list[tuple[str, list[float]]]:
    """Return arrays for each branch of numpy's float format and of the line wrapping."""
    inputs: list[tuple[str, list[float]]] = [
        ("default rates", [index / 10 for index in range(11)]),
        ("one", [0.2]),
        ("integral", [0.0, 1.0]),
        ("signed zeros", [-0.0, 0.25]),
        ("negative zero alone", [-0.0]),
        ("tie at the eighth digit", [1 / 512, 3 / 512, 1.0]),
        ("rounded at the eighth digit", [0.123456785, 1 / 3, 2 / 3]),
        ("rounding carries", [0.999999999, 0.5]),
        ("short and long", [0.000123, 0.1]),
        ("exp small", [0.00005, 0.5]),
        ("exp zero", [0.0, 0.00001]),
        ("exp ratio", [0.0005, 1.0]),
        ("exp long mantissa", [0.0001234567891, 0.75]),
        ("exp carry", [0.00009999999999, 1.0]),
        ("exp three digits", [1e-100, 0.5, -0.0]),
        ("exp negative", [-0.00005, 0.5]),
        ("exp large", [1e8, 1.0]),
        ("large positional", [12345678.0, 1.0]),
        ("nan alone", [math.nan]),
        ("nan and value", [0.5, math.nan]),
        ("nan exp", [0.00005, math.nan]),
        ("inf", [-math.inf, math.inf, 0.5]),
        ("negative", [-0.5, 0.25]),
    ]
    for length in (6, 7, 8, 9, 13, 14, 15, 16, 30, 31):
        inputs.append((f"thirds {length}", [index / (length - 1) for index in range(length)]))
    for length in (999, 1000, 1001, 1002):
        inputs.append((f"summary {length}", [index / (length - 1) for index in range(length)]))
    inputs.append(("summary long items", [index / 997 + 1e-5 for index in range(1001)]))
    inputs.append(("summary exp", [0.00001 * index for index in range(1001)]))
    return inputs


def _np_print_case() -> Case:
    case = Case(
        "devsettings/battery/np_array_print",
        np_array_print,
        "repr and str of one-dimensional float64 arrays with numpy's default print options.",
    )
    for label, values in _np_print_inputs():
        case.call(label, values)
    return case


def _np_sort_case() -> Case:
    case = Case(
        "devsettings/battery/np_sort_unique",
        np_sort_unique,
        "np.sort and np.unique of float64 arrays with 0.0 and -0.0, recorded on an X86_V3 CPU.",
    )
    for label, values in _np_sort_inputs():
        case.call(label, values)
    return case


def record() -> list[Case]:
    """Record the cases of the battery settings."""
    return [
        _stub_profiles_case(),
        _validate_case(),
        _assign_case(),
        _dump_case(),
        _describe_case(),
        *_resolution_cases(),
        *_method_cases(),
        _as_vehicle_case(),
        _to_site_datetime_case(),
        *_measurement_cases(),
        _big_capacity_case(),
        _lookup_failure_case(),
        _full_charge_failure_case(),
        _np_sort_case(),
        _np_print_case(),
    ]
